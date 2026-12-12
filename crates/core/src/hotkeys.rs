//! Hotkeys: the actions a key can do, the key each has, the rules a key must
//! pass, and how a press is heard while a game is in front.
//!
//! Rules it enforces:
//! - Every action has one key or none. The defaults avoid NVIDIA's and OBS's.
//! - A key a game uses by itself (a letter, a digit, an arrow, Space and the
//!   like, without Ctrl, Alt or Win) is refused. Function keys, the keys
//!   above the arrows, the number pad and the middle and side mouse buttons
//!   are accepted alone. The left and right mouse buttons are not keys here
//!   at all.
//! - A key another action has is refused, naming that action.
//! - A press is heard two ways: by watching which keys are down, 40 times a
//!   second, and through a hotkey registered with Windows. The first works
//!   when a game keeps hotkeys from other programs; the second is the only
//!   one that works over a game run as administrator. A press heard both
//!   ways within 250 ms counts once.
//! - A key held down counts once, however long it is held.
//! - A key without Ctrl, Alt or Win is never registered with Windows, which
//!   would take the key away from every other program.
//! - While listening is suspended (a hotkey box has focus) nothing is heard,
//!   and the keys registered with Windows are given back so the box can see
//!   them.
//!
//! [`Listener`] holds the hearing rules over a [`Keyboard`], which is the
//! real one in `platform` and a fake in tests. [`run`] is the loop a thread
//! of the app runs for as long as the app does.
//!
//! An action can also have a combination of controller buttons; those rules
//! are in `controller`, and [`run`] hears both.
//!
//! To add an action: add it to [`Action`], `Action::ALL`, `name`, `id` and
//! `default_key`. It then has a row on the Hotkeys page and is heard; what
//! it does is up to whoever receives it (`Engine::act`).

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::controller::{self, Combination, Combinations, Pads};

/// How often the keys are looked at.
pub const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// A press heard again within this long, by either way, is the same press.
const SAME_PRESS_WITHIN: Duration = Duration::from_millis(250);

/// Something a key can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    SaveClip,
    PauseInstantReplay,
    /// Start a recording by hand, or stop the one that runs.
    Record,
    PauseRecording,
    Screenshot,
    QuickClip,
    /// Mark the moment in the recording in progress.
    Mark,

    // Look back (#89).
    /// Open the look-back window over the game, or close it.
    LookBack,
}

impl Action {
    /// Every action, in the order the Hotkeys page lists them.
    pub const ALL: [Action; 8] = [
        Action::SaveClip,
        Action::PauseInstantReplay,
        Action::Record,
        Action::PauseRecording,
        Action::Screenshot,
        Action::QuickClip,
        Action::Mark,
        // Look back (#89).
        Action::LookBack,
    ];

    /// The action in words, for the Hotkeys page, the tray and the activity.
    pub fn name(self) -> &'static str {
        match self {
            Action::SaveClip => "Save clip",
            Action::PauseInstantReplay => "Pause or resume instant replay",
            Action::Record => "Start or stop recording",
            Action::PauseRecording => "Pause or resume recording",
            Action::Screenshot => "Take a screenshot",
            Action::QuickClip => "Quick clip",
            Action::Mark => "Mark the moment",
            Action::LookBack => "Look back",
        }
    }

    /// The action's name in the settings file and in element ids. Never
    /// changes once released.
    pub fn id(self) -> &'static str {
        match self {
            Action::SaveClip => "saveClip",
            Action::PauseInstantReplay => "pauseInstantReplay",
            Action::Record => "record",
            Action::PauseRecording => "pauseRecording",
            Action::Screenshot => "screenshot",
            Action::QuickClip => "quickClip",
            Action::Mark => "mark",
            Action::LookBack => "lookBack",
        }
    }

    /// The key the action has until the user changes it.
    pub fn default_key(self) -> Option<Key> {
        let alt = |code| Key {
            alt: true,
            ..Key::alone(code)
        };
        match self {
            Action::SaveClip => Some(alt(Code::F(8))),
            Action::PauseInstantReplay => Some(alt(Code::F(6))),
            Action::Record => Some(alt(Code::F(7))),
            // The record key plus Shift.
            Action::PauseRecording => Some(Key {
                shift: true,
                ..alt(Code::F(7))
            }),
            Action::Screenshot => Some(alt(Code::F(12))),
            Action::QuickClip | Action::Mark => None,
            Action::LookBack => Some(alt(Code::F(9))),
        }
    }
}

/// A key of the keyboard or a button of the mouse, without what is held
/// with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Code {
    /// `A` to `Z`, upper case.
    Letter(char),
    /// `0` to `9` in the row above the letters.
    Digit(u8),
    /// F1 to F24.
    F(u8),
    /// `0` to `9` on the number pad.
    Numpad(u8),
    NumpadAdd,
    NumpadSubtract,
    NumpadMultiply,
    NumpadDivide,
    NumpadDecimal,
    Space,
    Enter,
    Tab,
    Escape,
    Backspace,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    Pause,
    ScrollLock,
    PrintScreen,
    Minus,
    Equals,
    LeftBracket,
    RightBracket,
    Backslash,
    Semicolon,
    Quote,
    Comma,
    Period,
    Slash,
    Backquote,
    MouseMiddle,
    /// The side button that goes back in a browser.
    MouseBack,
    /// The side button that goes forward.
    MouseForward,
}

/// The codes that have one name each, with that name and the Windows
/// virtual-key code.
const NAMED: [(Code, &str, u16); 37] = [
    (Code::NumpadAdd, "Num +", 0x6B),
    (Code::NumpadSubtract, "Num -", 0x6D),
    (Code::NumpadMultiply, "Num *", 0x6A),
    (Code::NumpadDivide, "Num /", 0x6F),
    (Code::NumpadDecimal, "Num .", 0x6E),
    (Code::Space, "Space", 0x20),
    (Code::Enter, "Enter", 0x0D),
    (Code::Tab, "Tab", 0x09),
    (Code::Escape, "Escape", 0x1B),
    (Code::Backspace, "Backspace", 0x08),
    (Code::Insert, "Insert", 0x2D),
    (Code::Delete, "Delete", 0x2E),
    (Code::Home, "Home", 0x24),
    (Code::End, "End", 0x23),
    (Code::PageUp, "Page Up", 0x21),
    (Code::PageDown, "Page Down", 0x22),
    (Code::Up, "Up", 0x26),
    (Code::Down, "Down", 0x28),
    (Code::Left, "Left", 0x25),
    (Code::Right, "Right", 0x27),
    (Code::Pause, "Pause", 0x13),
    (Code::ScrollLock, "Scroll Lock", 0x91),
    (Code::PrintScreen, "Print Screen", 0x2C),
    (Code::Minus, "-", 0xBD),
    (Code::Equals, "=", 0xBB),
    (Code::LeftBracket, "[", 0xDB),
    (Code::RightBracket, "]", 0xDD),
    (Code::Backslash, "\\", 0xDC),
    (Code::Semicolon, ";", 0xBA),
    (Code::Quote, "'", 0xDE),
    (Code::Comma, ",", 0xBC),
    (Code::Period, ".", 0xBE),
    (Code::Slash, "/", 0xBF),
    (Code::Backquote, "`", 0xC0),
    (Code::MouseMiddle, "Mouse middle", 0x04),
    (Code::MouseBack, "Mouse back", 0x05),
    (Code::MouseForward, "Mouse forward", 0x06),
];

/// Windows's virtual-key codes for what is held with a key.
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_ALT: u16 = 0x12;
const VK_LEFT_WIN: u16 = 0x5B;
const VK_RIGHT_WIN: u16 = 0x5C;

impl Code {
    /// The code a name stands for. Takes the names this module shows
    /// (`Page Up`, `Num 5`, `Mouse back`) and the lower-case, spaceless ones
    /// a window toolkit reports (`pageup`, `f8`, `a`).
    pub fn from_name(name: &str) -> Option<Self> {
        let squeezed: String = name
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        let known = NAMED.iter().find(|(_, shown, _)| {
            shown
                .chars()
                .filter(|c| !c.is_whitespace())
                .flat_map(char::to_lowercase)
                .eq(squeezed.chars())
        });
        if let Some((code, _, _)) = known {
            return Some(*code);
        }
        let number = |text: &str, most: u8| text.parse::<u8>().ok().filter(|n| *n <= most);
        let mut chars = squeezed.chars();
        match (chars.next()?, chars.as_str()) {
            (letter @ 'a'..='z', "") => Some(Code::Letter(letter.to_ascii_uppercase())),
            (digit @ '0'..='9', "") => Some(Code::Digit(digit as u8 - b'0')),
            ('f', rest) => number(rest, 24).filter(|n| *n >= 1).map(Code::F),
            ('n', rest) => number(rest.strip_prefix("um")?, 9).map(Code::Numpad),
            ('e', "sc") => Some(Code::Escape),
            _ => None,
        }
    }

    /// Windows's virtual-key code for the key or button.
    pub fn virtual_key(self) -> u16 {
        match self {
            Code::Letter(letter) => letter as u16,
            Code::Digit(digit) => 0x30 + u16::from(digit),
            Code::F(number) => 0x70 + u16::from(number) - 1,
            Code::Numpad(digit) => 0x60 + u16::from(digit),
            named => NAMED
                .iter()
                .find(|(code, _, _)| *code == named)
                .map_or(0, |(_, _, key)| *key),
        }
    }

    fn is_mouse(self) -> bool {
        matches!(
            self,
            Code::MouseMiddle | Code::MouseBack | Code::MouseForward
        )
    }

    /// A key games use by itself: to move, to type, to pick a weapon.
    fn is_played_with(self) -> bool {
        matches!(
            self,
            Code::Letter(_)
                | Code::Digit(_)
                | Code::Space
                | Code::Enter
                | Code::Tab
                | Code::Escape
                | Code::Backspace
                | Code::Up
                | Code::Down
                | Code::Left
                | Code::Right
                | Code::Minus
                | Code::Equals
                | Code::LeftBracket
                | Code::RightBracket
                | Code::Backslash
                | Code::Semicolon
                | Code::Quote
                | Code::Comma
                | Code::Period
                | Code::Slash
                | Code::Backquote
        )
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Code::Letter(letter) => write!(f, "{letter}"),
            Code::Digit(digit) => write!(f, "{digit}"),
            Code::F(number) => write!(f, "F{number}"),
            Code::Numpad(digit) => write!(f, "Num {digit}"),
            named => f.write_str(
                NAMED
                    .iter()
                    .find(|(code, _, _)| code == named)
                    .map_or("?", |(_, name, _)| name),
            ),
        }
    }
}

/// A key with what is held with it, such as `Alt+F8`. Shown and stored as
/// that text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub code: Code,
}

impl Key {
    /// The key with nothing held.
    pub fn alone(code: Code) -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            code,
        }
    }

    /// True for a key a game uses by itself. Shift does not change that: a
    /// game that uses `W` uses `Shift+W`.
    pub fn is_played_with(&self) -> bool {
        !(self.ctrl || self.alt || self.win) && self.code.is_played_with()
    }

    /// Whether Windows is asked to report the key as a hotkey. Never one
    /// with no Ctrl, Alt or Win, which Windows would take away from every
    /// other program, and never a mouse button, which Windows cannot
    /// register.
    pub fn is_registered(&self) -> bool {
        (self.ctrl || self.alt || self.win) && !self.code.is_mouse()
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
            (self.win, "Win+"),
        ];
        for (_, name) in held.iter().filter(|(held, _)| *held) {
            f.write_str(name)?;
        }
        write!(f, "{}", self.code)
    }
}

impl FromStr for Key {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut key = Key::alone(Code::Space);
        let mut rest = text.trim();
        loop {
            let lower = rest.to_ascii_lowercase();
            let held = [
                ("ctrl+", &mut key.ctrl),
                ("alt+", &mut key.alt),
                ("shift+", &mut key.shift),
                ("win+", &mut key.win),
            ]
            .into_iter()
            .find(|(name, _)| lower.starts_with(name));
            match held {
                Some((name, held)) => {
                    *held = true;
                    rest = rest[name.len()..].trim_start();
                }
                None => break,
            }
        }
        key.code = Code::from_name(rest).ok_or(())?;
        Ok(key)
    }
}

/// Why a key was not given to an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A game uses the key by itself.
    PlayedWith(Key),
    /// Another action has the key.
    Taken(Action),
}

impl Refusal {
    /// A sentence for the Hotkeys page.
    pub fn message(&self) -> String {
        match self {
            Refusal::PlayedWith(key) => {
                format!("Games use {key} by itself. Add Alt or Ctrl.")
            }
            Refusal::Taken(action) => format!("Already used for \"{}\".", action.name()),
        }
    }
}

/// The key of every action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkeys {
    /// An action that is not here has no key.
    keys: BTreeMap<Action, Key>,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            keys: Action::ALL
                .into_iter()
                .filter_map(|action| Some((action, action.default_key()?)))
                .collect(),
        }
    }
}

impl Hotkeys {
    /// No action has a key.
    pub fn none() -> Self {
        Self {
            keys: BTreeMap::new(),
        }
    }

    pub fn key(&self, action: Action) -> Option<Key> {
        self.keys.get(&action).copied()
    }

    /// The actions that have a key, in the page's order.
    pub fn bound(&self) -> impl Iterator<Item = (Action, Key)> + '_ {
        self.keys.iter().map(|(action, key)| (*action, *key))
    }

    /// Why `action` cannot have `key`, if it cannot.
    pub fn refusal(&self, action: Action, key: Key) -> Option<Refusal> {
        if key.is_played_with() {
            return Some(Refusal::PlayedWith(key));
        }
        self.bound()
            .find(|(other, taken)| *other != action && *taken == key)
            .map(|(other, _)| Refusal::Taken(other))
    }

    /// Gives `action` the key, or none. A refused key changes nothing.
    pub fn set(&mut self, action: Action, key: Option<Key>) -> Result<(), Refusal> {
        match key {
            Some(key) => {
                if let Some(refusal) = self.refusal(action, key) {
                    return Err(refusal);
                }
                self.keys.insert(action, key);
            }
            None => {
                self.keys.remove(&action);
            }
        }
        Ok(())
    }
}

/// Stored as one entry an action, by the action's id: the key as text, or
/// null for none.
impl Serialize for Hotkeys {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            Action::ALL
                .into_iter()
                .map(|action| (action.id(), self.key(action).map(|key| key.to_string()))),
        )
    }
}

/// Read leniently, as a file edited by hand deserves: an action the file
/// does not name keeps its default, a key that cannot be read or is refused
/// leaves its action without one, and an action this version does not know
/// is skipped.
impl<'de> Deserialize<'de> for Hotkeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = BTreeMap::<String, Option<String>>::deserialize(deserializer)?;
        let mut hotkeys = Hotkeys::none();
        for action in Action::ALL {
            let Some(Some(text)) = stored.get(action.id()) else {
                continue;
            };
            let Ok(key) = text.parse::<Key>() else {
                log::warn!(
                    "the settings file's key for \"{}\" cannot be read",
                    action.name()
                );
                continue;
            };
            if let Err(refusal) = hotkeys.set(action, Some(key)) {
                log::warn!(
                    "the settings file's key for \"{}\" is not used: {}",
                    action.name(),
                    refusal.message()
                );
            }
        }
        for action in Action::ALL {
            if !stored.contains_key(action.id())
                && let Some(key) = action.default_key()
            {
                // A default the user gave to another action stays there.
                let _ = hotkeys.set(action, Some(key));
            }
        }
        Ok(hotkeys)
    }
}

/// The keyboard and mouse, as far as hearing hotkeys needs them. Windows
/// ties a registered hotkey to the thread that registered it, so one thread
/// makes every call.
pub trait Keyboard {
    /// Whether the key or button with this virtual-key code is down now.
    fn is_down(&self, virtual_key: u16) -> bool;
    /// Asks Windows to report `key` as the hotkey `id`. False if Windows
    /// refuses, as it does when another program has the key.
    fn register(&mut self, id: i32, key: Key) -> bool;
    fn unregister(&mut self, id: i32);
    /// The ids of the registered hotkeys pressed since the last call.
    fn pressed(&mut self) -> Vec<i32>;
}

/// Hears the hotkeys: turns what the keyboard says into presses of actions,
/// each press once.
pub struct Listener<K: Keyboard> {
    keyboard: K,
    bound: Vec<(Action, Key)>,
    /// The actions registered with Windows. An action's id is its place in
    /// `Action::ALL`.
    registered: Vec<Action>,
    /// The actions whose key was down at the last look.
    down: Vec<Action>,
    /// When each action was last heard.
    heard_at: BTreeMap<Action, Duration>,
    suspended: bool,
}

fn id_of(action: Action) -> i32 {
    Action::ALL
        .iter()
        .position(|other| *other == action)
        .map_or(0, |place| place as i32 + 1)
}

impl<K: Keyboard> Listener<K> {
    pub fn new(keyboard: K, hotkeys: &Hotkeys) -> Self {
        let mut listener = Self {
            keyboard,
            bound: Vec::new(),
            registered: Vec::new(),
            down: Vec::new(),
            heard_at: BTreeMap::new(),
            suspended: false,
        };
        listener.bind(hotkeys);
        listener
    }

    /// Takes changed keys into use.
    pub fn bind(&mut self, hotkeys: &Hotkeys) {
        self.unregister();
        self.bound = hotkeys.bound().collect();
        if !self.suspended {
            self.register();
        }
    }

    /// Stops hearing, or hears again. While suspended the keys are given
    /// back to Windows, so the window can see them being pressed.
    pub fn suspend(&mut self, suspended: bool) {
        if suspended == self.suspended {
            return;
        }
        self.suspended = suspended;
        if suspended {
            self.unregister();
        } else {
            // Whatever Windows queued before the keys were given back.
            self.keyboard.pressed();
            self.register();
        }
    }

    fn register(&mut self) {
        for (action, key) in self.bound.iter().filter(|(_, key)| key.is_registered()) {
            if self.keyboard.register(id_of(*action), *key) {
                self.registered.push(*action);
            } else {
                log::warn!(
                    "Windows would not give the app {key} for \"{}\"; another program may hold \
                     it. It is still heard, except over a game run as administrator",
                    action.name()
                );
            }
        }
    }

    fn unregister(&mut self) {
        for action in std::mem::take(&mut self.registered) {
            self.keyboard.unregister(id_of(action));
        }
    }

    /// The actions pressed since the last call, at the monotonic time `now`.
    pub fn listen(&mut self, now: Duration) -> Vec<Action> {
        let mut pressed = Vec::new();
        for id in self.keyboard.pressed() {
            let action = self.registered.iter().find(|action| id_of(**action) == id);
            if let Some(action) = action.copied() {
                pressed.push(action);
            }
        }
        let keyboard = &self.keyboard;
        let held = (
            keyboard.is_down(VK_CONTROL),
            keyboard.is_down(VK_ALT),
            keyboard.is_down(VK_SHIFT),
            keyboard.is_down(VK_LEFT_WIN) || keyboard.is_down(VK_RIGHT_WIN),
        );
        // Exactly what is held must match, so that Alt+F7 is not also heard
        // in Alt+Shift+F7.
        let down: Vec<Action> = self
            .bound
            .iter()
            .filter(|(_, key)| {
                (key.ctrl, key.alt, key.shift, key.win) == held
                    && keyboard.is_down(key.code.virtual_key())
            })
            .map(|(action, _)| *action)
            .collect();
        pressed.extend(down.iter().filter(|action| !self.down.contains(action)));
        self.down = down;
        if self.suspended {
            return Vec::new();
        }
        pressed.retain(|action| {
            let again = self
                .heard_at
                .get(action)
                .is_some_and(|at| now.saturating_sub(*at) < SAME_PRESS_WITHIN);
            if !again {
                self.heard_at.insert(*action, now);
            }
            !again
        });
        pressed
    }
}

impl<K: Keyboard> Drop for Listener<K> {
    fn drop(&mut self) {
        self.unregister();
    }
}

/// What the app tells the thread that hears the hotkeys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// Take these keys into use.
    Bind(Hotkeys),
    /// Stop hearing while a hotkey box has focus, or hear again.
    Suspend(bool),

    // Controller buttons (#87).
    /// Take these controller combinations into use.
    BindButtons(Combinations),
}

/// Hears the hotkeys and the controller combinations until every sender of
/// `control` is gone, handing each press of an action to `heard`. While
/// hearing is suspended, a combination pressed on a controller goes to
/// `pressed`, for the box that waits for one. Blocks; the app runs it on a
/// thread of its own, which is also the thread `keyboard` and `pads` are
/// made on.
pub fn run<K: Keyboard, P: Pads>(
    keyboard: impl FnOnce() -> K,
    pads: impl FnOnce() -> P,
    (hotkeys, combinations): (&Hotkeys, &Combinations),
    control: &Receiver<Control>,
    mut heard: impl FnMut(Action),
    mut pressed: impl FnMut(Combination),
) {
    let mut listener = Listener::new(keyboard(), hotkeys);
    let mut controllers = controller::Listener::new(pads(), combinations);
    let started = Instant::now();
    loop {
        match control.recv_timeout(POLL_INTERVAL) {
            Ok(Control::Bind(hotkeys)) => listener.bind(&hotkeys),
            Ok(Control::Suspend(suspended)) => {
                listener.suspend(suspended);
                controllers.suspend(suspended);
            }
            Ok(Control::BindButtons(combinations)) => controllers.bind(&combinations),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        for action in listener.listen(started.elapsed()) {
            heard(action);
        }
        let on_controllers = controllers.listen();
        for action in on_controllers.actions {
            heard(action);
        }
        if let Some(combination) = on_controllers.pressed {
            pressed(combination);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    fn key(text: &str) -> Key {
        text.parse()
            .unwrap_or_else(|()| panic!("{text} is not a key"))
    }

    #[test]
    fn every_action_starts_with_the_reference_s_key() {
        let hotkeys = Hotkeys::default();
        let shown: Vec<(&str, String)> = Action::ALL
            .into_iter()
            .map(|action| {
                let key = hotkeys.key(action).map(|key| key.to_string());
                (action.name(), key.unwrap_or_else(|| "none".into()))
            })
            .collect();

        assert_eq!(
            shown,
            [
                ("Save clip", "Alt+F8".to_string()),
                ("Pause or resume instant replay", "Alt+F6".to_string()),
                ("Start or stop recording", "Alt+F7".to_string()),
                ("Pause or resume recording", "Alt+Shift+F7".to_string()),
                ("Take a screenshot", "Alt+F12".to_string()),
                ("Quick clip", "none".to_string()),
                ("Mark the moment", "none".to_string()),
                // Look back (#89): the reference has no such key.
                ("Look back", "Alt+F9".to_string()),
            ]
        );
    }

    #[test]
    fn a_key_reads_back_from_the_text_it_shows_as() {
        for text in [
            "Alt+F8",
            "Ctrl+Alt+Shift+Win+A",
            "Ctrl+Num 5",
            "Ctrl+Num +",
            "Alt+=",
            "Shift+Page Up",
            "Mouse back",
            "Ctrl+Mouse middle",
            "F24",
            "Alt+0",
            "Ctrl+\\",
        ] {
            assert_eq!(key(text).to_string(), text);
        }
    }

    #[test]
    fn a_key_is_read_from_the_names_a_window_reports() {
        assert_eq!(Code::from_name("f8"), Some(Code::F(8)));
        assert_eq!(Code::from_name("a"), Some(Code::Letter('A')));
        assert_eq!(Code::from_name("pageup"), Some(Code::PageUp));
        assert_eq!(Code::from_name("escape"), Some(Code::Escape));
        assert_eq!(Code::from_name("-"), Some(Code::Minus));
        assert_eq!(key("ctrl+alt+k"), key("Ctrl+Alt+K"));
        for unknown in ["", "f0", "f25", "num12", "shift", "Alt+", "é"] {
            assert_eq!(unknown.parse::<Key>(), Err(()), "{unknown:?}");
        }
    }

    #[test]
    fn keys_map_to_windows_s_virtual_key_codes() {
        // From Microsoft's "Virtual-Key Codes" table.
        for (text, code) in [
            ("A", 0x41),
            ("Z", 0x5A),
            ("0", 0x30),
            ("9", 0x39),
            ("F1", 0x70),
            ("F8", 0x77),
            ("F12", 0x7B),
            ("F24", 0x87),
            ("Num 0", 0x60),
            ("Num 9", 0x69),
            ("Space", 0x20),
            ("Page Down", 0x22),
            ("Print Screen", 0x2C),
            ("Mouse middle", 0x04),
            ("Mouse back", 0x05),
            ("Mouse forward", 0x06),
        ] {
            assert_eq!(key(text).code.virtual_key(), code, "{text}");
        }
    }

    #[test]
    fn a_key_a_game_uses_by_itself_is_refused_with_advice() {
        let mut hotkeys = Hotkeys::default();
        for text in ["W", "Shift+W", "1", "Space", "Tab", "Up", "Shift+/"] {
            let refused = hotkeys.set(Action::Mark, Some(key(text))).unwrap_err();
            assert_eq!(refused, Refusal::PlayedWith(key(text)), "{text}");
        }
        assert_eq!(hotkeys.key(Action::Mark), None, "nothing changed");
        assert_eq!(
            Refusal::PlayedWith(key("Shift+W")).message(),
            "Games use Shift+W by itself. Add Alt or Ctrl."
        );

        for text in ["Ctrl+W", "Alt+1", "Win+Space", "Ctrl+Shift+Up"] {
            assert_eq!(hotkeys.set(Action::Mark, Some(key(text))), Ok(()), "{text}");
        }
    }

    #[test]
    fn function_keys_the_number_pad_and_spare_mouse_buttons_are_accepted_alone() {
        let mut hotkeys = Hotkeys::none();
        for text in [
            "F9",
            "Insert",
            "Pause",
            "Num 5",
            "Mouse middle",
            "Mouse back",
            "Mouse forward",
        ] {
            assert_eq!(hotkeys.set(Action::Mark, Some(key(text))), Ok(()), "{text}");
        }
    }

    #[test]
    fn a_key_another_action_has_is_refused_naming_that_action() {
        let mut hotkeys = Hotkeys::default();

        let refused = hotkeys.set(Action::Mark, Some(key("Alt+F8")));

        assert_eq!(refused, Err(Refusal::Taken(Action::SaveClip)));
        assert_eq!(
            refused.unwrap_err().message(),
            "Already used for \"Save clip\"."
        );
        assert_eq!(hotkeys.key(Action::Mark), None);
        assert_eq!(hotkeys.key(Action::SaveClip), Some(key("Alt+F8")));
    }

    #[test]
    fn an_action_may_be_given_its_own_key_again_or_none() {
        let mut hotkeys = Hotkeys::default();

        assert_eq!(hotkeys.set(Action::SaveClip, Some(key("Alt+F8"))), Ok(()));
        assert_eq!(hotkeys.set(Action::SaveClip, None), Ok(()));

        assert_eq!(hotkeys.key(Action::SaveClip), None);
        // The key is free for another action now.
        assert_eq!(hotkeys.set(Action::Mark, Some(key("Alt+F8"))), Ok(()));
    }

    #[test]
    fn hotkeys_are_stored_by_action_as_text() {
        let mut hotkeys = Hotkeys::default();
        hotkeys.set(Action::Mark, Some(key("Mouse back"))).unwrap();
        hotkeys.set(Action::Screenshot, None).unwrap();

        let stored = serde_json::to_value(&hotkeys).unwrap();

        assert_eq!(
            stored,
            serde_json::json!({
                "saveClip": "Alt+F8",
                "pauseInstantReplay": "Alt+F6",
                "record": "Alt+F7",
                "pauseRecording": "Alt+Shift+F7",
                "screenshot": null,
                "quickClip": null,
                "mark": "Mouse back",
                "lookBack": "Alt+F9",
            })
        );
        assert_eq!(serde_json::from_value::<Hotkeys>(stored).unwrap(), hotkeys);
    }

    #[test]
    fn a_hand_edited_file_cannot_get_a_refused_key_in() {
        let stored = serde_json::json!({
            "saveClip": "W",
            "record": "Ctrl+R",
            "screenshot": "Ctrl+R",
            "quickClip": "not a key",
            "fromALaterVersion": "Alt+F1",
        });

        let hotkeys: Hotkeys = serde_json::from_value(stored).unwrap();

        assert_eq!(hotkeys.key(Action::SaveClip), None, "a game's key");
        assert_eq!(hotkeys.key(Action::Record), Some(key("Ctrl+R")));
        assert_eq!(hotkeys.key(Action::Screenshot), None, "already used");
        assert_eq!(hotkeys.key(Action::QuickClip), None);
        // Not in the file: the default.
        assert_eq!(
            hotkeys.key(Action::PauseRecording),
            Some(key("Alt+Shift+F7"))
        );
    }

    #[test]
    fn a_default_the_user_gave_to_another_action_stays_there() {
        let stored = serde_json::json!({ "mark": "Alt+F8" });

        let hotkeys: Hotkeys = serde_json::from_value(stored).unwrap();

        assert_eq!(hotkeys.key(Action::Mark), Some(key("Alt+F8")));
        assert_eq!(hotkeys.key(Action::SaveClip), None);
    }

    /// A keyboard a test presses keys on.
    #[derive(Default)]
    struct Keys {
        down: Vec<u16>,
        /// The hotkeys Windows holds for the app, by id.
        registered: Vec<(i32, Key)>,
        /// Keys another program holds: registering them fails.
        held_elsewhere: Vec<Key>,
        /// Presses Windows has reported and the app has not read.
        reported: Vec<i32>,
    }

    #[derive(Clone, Default)]
    struct FakeKeyboard(Rc<RefCell<Keys>>);

    impl Keyboard for FakeKeyboard {
        fn is_down(&self, virtual_key: u16) -> bool {
            self.0.borrow().down.contains(&virtual_key)
        }

        fn register(&mut self, id: i32, key: Key) -> bool {
            let mut keys = self.0.borrow_mut();
            if keys.held_elsewhere.contains(&key) {
                return false;
            }
            keys.registered.push((id, key));
            true
        }

        fn unregister(&mut self, id: i32) {
            self.0
                .borrow_mut()
                .registered
                .retain(|(other, _)| *other != id);
        }

        fn pressed(&mut self) -> Vec<i32> {
            std::mem::take(&mut self.0.borrow_mut().reported)
        }
    }

    /// How a press reaches the app.
    #[derive(Clone, Copy, PartialEq)]
    enum Way {
        /// The game lets the keys be seen and Windows reports the hotkey.
        Both,
        /// The game keeps hotkeys from other programs: only the keys' state
        /// is seen.
        StateOnly,
        /// The game runs as administrator: only Windows's report arrives.
        ReportOnly,
    }

    struct Fixture {
        keys: Rc<RefCell<Keys>>,
        listener: Listener<FakeKeyboard>,
        now: Duration,
    }

    impl Fixture {
        fn new(hotkeys: &Hotkeys) -> Self {
            let keyboard = FakeKeyboard::default();
            Self {
                keys: keyboard.0.clone(),
                listener: Listener::new(keyboard, hotkeys),
                now: Duration::from_secs(10),
            }
        }

        fn virtual_keys(key: Key) -> Vec<u16> {
            let held = [
                (key.ctrl, VK_CONTROL),
                (key.alt, VK_ALT),
                (key.shift, VK_SHIFT),
                (key.win, VK_LEFT_WIN),
            ];
            let mut keys: Vec<u16> = held.iter().filter(|(h, _)| *h).map(|(_, k)| *k).collect();
            keys.push(key.code.virtual_key());
            keys
        }

        fn hold(&mut self, text: &str, way: Way) {
            let key = key(text);
            let mut keys = self.keys.borrow_mut();
            if way != Way::ReportOnly {
                keys.down = Self::virtual_keys(key);
            }
            if way != Way::StateOnly {
                let id = keys.registered.iter().find(|(_, held)| *held == key);
                if let Some((id, _)) = id.copied() {
                    keys.reported.push(id);
                }
            }
        }

        fn release(&mut self) {
            self.keys.borrow_mut().down.clear();
        }

        /// Lets `millis` pass, looking at the keys as the thread does, and
        /// returns what was heard.
        fn pass(&mut self, millis: u64) -> Vec<Action> {
            let mut heard = Vec::new();
            for _ in 0..millis / 25 {
                self.now += POLL_INTERVAL;
                heard.extend(self.listener.listen(self.now));
            }
            heard
        }

        /// Presses and lets go of a key, as a person does, and returns what
        /// was heard.
        fn press(&mut self, text: &str, way: Way) -> Vec<Action> {
            self.hold(text, way);
            let mut heard = self.pass(100);
            self.release();
            heard.extend(self.pass(400));
            heard
        }

        fn registered(&self) -> Vec<String> {
            let keys = self.keys.borrow();
            keys.registered
                .iter()
                .map(|(_, key)| key.to_string())
                .collect()
        }
    }

    #[test]
    fn a_press_is_heard_once_however_it_reaches_the_app() {
        let mut f = Fixture::new(&Hotkeys::default());

        assert_eq!(f.press("Alt+F7", Way::Both), [Action::Record]);
        assert_eq!(f.press("Alt+F7", Way::StateOnly), [Action::Record]);
        assert_eq!(f.press("Alt+F7", Way::ReportOnly), [Action::Record]);
    }

    #[test]
    fn a_key_held_down_counts_once() {
        let mut f = Fixture::new(&Hotkeys::default());

        f.hold("Alt+F8", Way::Both);

        assert_eq!(f.pass(3000), [Action::SaveClip]);
    }

    #[test]
    fn a_report_that_comes_late_is_still_the_same_press() {
        let mut f = Fixture::new(&Hotkeys::default());
        f.hold("Alt+F8", Way::StateOnly);
        assert_eq!(f.pass(25), [Action::SaveClip]);
        f.release();
        f.pass(100);

        // Windows's report of the same press, 200 ms after the keys.
        f.hold("Alt+F8", Way::ReportOnly);
        assert_eq!(f.pass(75), []);

        // A real second press, later.
        f.pass(300);
        assert_eq!(f.press("Alt+F8", Way::Both), [Action::SaveClip]);
    }

    #[test]
    fn a_key_is_heard_only_with_exactly_what_it_is_held_with() {
        let mut f = Fixture::new(&Hotkeys::default());

        assert_eq!(f.press("Alt+Shift+F7", Way::Both), [Action::PauseRecording]);
        assert_eq!(f.press("F7", Way::StateOnly), []);
        assert_eq!(f.press("Ctrl+Alt+F7", Way::StateOnly), []);
    }

    #[test]
    fn a_key_with_nothing_held_and_a_mouse_button_are_never_registered_with_windows() {
        let mut hotkeys = Hotkeys::none();
        hotkeys.set(Action::Mark, Some(key("F9"))).unwrap();
        hotkeys
            .set(Action::QuickClip, Some(key("Ctrl+Mouse back")))
            .unwrap();
        hotkeys.set(Action::SaveClip, Some(key("Ctrl+F9"))).unwrap();
        let mut f = Fixture::new(&hotkeys);

        assert_eq!(f.registered(), ["Ctrl+F9"]);
        // Both are still heard by the keys' state.
        assert_eq!(f.press("F9", Way::StateOnly), [Action::Mark]);
        assert_eq!(
            f.press("Ctrl+Mouse back", Way::StateOnly),
            [Action::QuickClip]
        );
    }

    #[test]
    fn a_key_another_program_holds_is_still_heard_by_its_state() {
        let keyboard = FakeKeyboard::default();
        keyboard.0.borrow_mut().held_elsewhere.push(key("Alt+F8"));
        let mut f = Fixture {
            keys: keyboard.0.clone(),
            listener: Listener::new(keyboard, &Hotkeys::default()),
            now: Duration::ZERO,
        };

        assert!(!f.registered().contains(&"Alt+F8".to_string()));
        assert_eq!(f.press("Alt+F8", Way::Both), [Action::SaveClip]);
    }

    #[test]
    fn nothing_is_heard_while_listening_is_suspended() {
        let mut f = Fixture::new(&Hotkeys::default());
        assert_eq!(f.registered().len(), 6);

        f.listener.suspend(true);

        assert_eq!(
            f.registered(),
            [] as [&str; 0],
            "the window must see the keys"
        );
        assert_eq!(f.press("Alt+F7", Way::Both), []);

        // Still held when the box loses focus: not a press.
        f.hold("Alt+F7", Way::StateOnly);
        f.pass(100);
        f.listener.suspend(false);
        assert_eq!(f.pass(500), []);
        f.release();
        f.pass(100);

        assert_eq!(f.registered().len(), 6);
        assert_eq!(f.press("Alt+F7", Way::Both), [Action::Record]);
    }

    #[test]
    fn changed_keys_are_heard_and_the_old_ones_are_not() {
        let mut f = Fixture::new(&Hotkeys::default());
        let mut hotkeys = Hotkeys::default();
        hotkeys.set(Action::Record, Some(key("Ctrl+F10"))).unwrap();

        f.listener.bind(&hotkeys);

        assert!(f.registered().contains(&"Ctrl+F10".to_string()));
        assert!(!f.registered().contains(&"Alt+F7".to_string()));
        assert_eq!(f.press("Alt+F7", Way::StateOnly), []);
        assert_eq!(f.press("Ctrl+F10", Way::Both), [Action::Record]);
    }
}
