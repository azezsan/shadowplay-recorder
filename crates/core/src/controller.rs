//! Controller buttons: the combination of buttons that does an action, the
//! rules a combination must pass, and how one is heard while a game is in
//! front.
//!
//! Rules it enforces:
//! - Every action has one controller combination or none, beside its hotkey.
//!   No action starts with one.
//! - A combination fires when all its buttons are down on one controller.
//!   Other buttons may be down too; buttons spread over two controllers do
//!   not count.
//! - A combination held down counts once, however long it is held.
//! - A single button by itself is taken and warned against: a game uses it.
//! - A combination another action has is refused, naming that action.
//! - While listening is suspended (a box on the Hotkeys page has focus) no
//!   action is heard. What is pressed then is taken down for the page: every
//!   button that was down on one controller, from the first one pressed to
//!   the last one let go, is one combination.
//! - The controllers are not looked at while no action has a combination,
//!   and a place without a controller is asked again only every two seconds.
//!
//! [`Listener`] holds the hearing rules over [`Pads`], which are the real
//! controllers in `platform` and fakes in tests. `hotkeys::run` looks at
//! them on the hotkeys thread, as often as at the keys.
//!
//! What Windows is relied on for is in `docs/apis/windows-controllers.md`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::hotkeys::{Action, Refusal};

/// How many controllers Windows reports at once.
pub const SLOTS: usize = 4;
/// A trigger pulled further than this, of 255, is down. Microsoft's
/// `XINPUT_GAMEPAD_TRIGGER_THRESHOLD`.
pub const TRIGGER_DOWN_ABOVE: u8 = 30;
/// How many looks pass before a place without a controller is asked again:
/// two seconds of them. Asking an empty place is slow.
const EMPTY_SLOT_LOOKS: u32 = 80;

/// A button of a controller, by its name on an Xbox controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    LeftBumper,
    RightBumper,
    LeftTrigger,
    RightTrigger,
    /// The left of the two small middle buttons; Back on older controllers.
    View,
    /// The right of the two small middle buttons; Start on older ones.
    Menu,
    /// The left stick pressed in.
    LeftStick,
    RightStick,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    A,
    B,
    X,
    Y,
}

/// Every button, in the order a combination names them, with its name and
/// its bit in XInput's `wButtons` (none for the triggers, which XInput
/// reports as how far they are pulled).
const BUTTONS: [(Button, &str, u16); 16] = [
    (Button::LeftBumper, "LB", 0x0100),
    (Button::RightBumper, "RB", 0x0200),
    (Button::LeftTrigger, "LT", 0),
    (Button::RightTrigger, "RT", 0),
    (Button::View, "View", 0x0020),
    (Button::Menu, "Menu", 0x0010),
    (Button::LeftStick, "Left stick", 0x0040),
    (Button::RightStick, "Right stick", 0x0080),
    (Button::DpadUp, "D-pad up", 0x0001),
    (Button::DpadDown, "D-pad down", 0x0002),
    (Button::DpadLeft, "D-pad left", 0x0004),
    (Button::DpadRight, "D-pad right", 0x0008),
    (Button::A, "A", 0x1000),
    (Button::B, "B", 0x2000),
    (Button::X, "X", 0x4000),
    (Button::Y, "Y", 0x8000),
];

fn squeezed(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Button {
    fn bit(self) -> u16 {
        let place = BUTTONS.iter().position(|(button, _, _)| *button == self);
        1 << place.unwrap_or(0)
    }

    /// The button a name stands for, whatever its case and spaces. Takes
    /// the older controllers' `Back` and `Start` too.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = squeezed(name);
        match name.as_str() {
            "back" => return Some(Button::View),
            "start" => return Some(Button::Menu),
            _ => {}
        }
        BUTTONS
            .iter()
            .find(|(_, shown, _)| squeezed(shown) == name)
            .map(|(button, _, _)| *button)
    }
}

impl fmt::Display for Button {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = BUTTONS.iter().find(|(button, _, _)| button == self);
        f.write_str(name.map_or("?", |(_, name, _)| name))
    }
}

/// Some buttons of one controller: the ones that are down, or the ones a
/// combination asks for. May be none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Buttons(u16);

impl Buttons {
    pub const NONE: Buttons = Buttons(0);

    pub fn of(buttons: impl IntoIterator<Item = Button>) -> Self {
        Buttons(buttons.into_iter().fold(0, |bits, b| bits | b.bit()))
    }

    /// The buttons XInput says are down: its `wButtons` and how far each
    /// trigger is pulled.
    pub fn from_xinput(buttons: u16, left_trigger: u8, right_trigger: u8) -> Self {
        let pressed = BUTTONS
            .iter()
            .filter(|(_, _, mask)| buttons & mask != 0)
            .map(|(button, _, _)| *button);
        let triggers = [
            (left_trigger, Button::LeftTrigger),
            (right_trigger, Button::RightTrigger),
        ];
        let pulled = triggers
            .into_iter()
            .filter(|(pull, _)| *pull > TRIGGER_DOWN_ABOVE)
            .map(|(_, button)| button);
        Buttons::of(pressed.chain(pulled))
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// True when every one of `other` is among these.
    pub fn has_all(self, other: Buttons) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub fn with(self, other: Buttons) -> Buttons {
        Buttons(self.0 | other.0)
    }

    /// The buttons, in the order a combination names them.
    pub fn iter(self) -> impl Iterator<Item = Button> {
        BUTTONS
            .iter()
            .map(|(button, _, _)| *button)
            .filter(move |button| self.0 & button.bit() != 0)
    }
}

/// The controller buttons that do an action when all are down on one
/// controller, such as `LB+RB+A`. At least one. Shown and stored as that
/// text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Combination(Buttons);

impl Combination {
    /// The combination of these buttons, if there is at least one.
    pub fn of(buttons: Buttons) -> Option<Self> {
        (!buttons.is_empty()).then_some(Combination(buttons))
    }

    pub fn buttons(&self) -> Buttons {
        self.0
    }

    /// Whether the combination is down on a controller with these buttons
    /// down. Other buttons may be down too.
    pub fn is_down_in(&self, down: Buttons) -> bool {
        down.has_all(self.0)
    }

    /// True for a single button, which a game uses by itself.
    pub fn is_lone(&self) -> bool {
        self.0.len() == 1
    }

    /// What the Hotkeys page says against the combination, if anything. It
    /// is still taken.
    pub fn warning(&self) -> Option<String> {
        self.is_lone()
            .then(|| format!("Games use {self} by itself. Add another button."))
    }
}

impl fmt::Display for Combination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (place, button) in self.0.iter().enumerate() {
            if place > 0 {
                f.write_str("+")?;
            }
            write!(f, "{button}")?;
        }
        Ok(())
    }
}

impl FromStr for Combination {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut buttons = Buttons::NONE;
        for name in text.split('+') {
            let button = Button::from_name(name).ok_or(())?;
            buttons = buttons.with(Buttons::of([button]));
        }
        Combination::of(buttons).ok_or(())
    }
}

/// The controller combination of every action.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Combinations {
    /// An action that is not here has no combination.
    of: BTreeMap<Action, Combination>,
}

impl Combinations {
    /// No action has a combination: how the app starts.
    pub fn none() -> Self {
        Self::default()
    }

    pub fn combination(&self, action: Action) -> Option<Combination> {
        self.of.get(&action).copied()
    }

    /// The actions that have a combination, in the page's order.
    pub fn bound(&self) -> impl Iterator<Item = (Action, Combination)> + '_ {
        self.of.iter().map(|(action, c)| (*action, *c))
    }

    /// Why `action` cannot have `combination`, if it cannot.
    pub fn refusal(&self, action: Action, combination: Combination) -> Option<Refusal> {
        self.bound()
            .find(|(other, taken)| *other != action && *taken == combination)
            .map(|(other, _)| Refusal::Taken(other))
    }

    /// Gives `action` the combination, or none. A refused one changes
    /// nothing.
    pub fn set(&mut self, action: Action, combination: Option<Combination>) -> Result<(), Refusal> {
        match combination {
            Some(combination) => {
                if let Some(refusal) = self.refusal(action, combination) {
                    return Err(refusal);
                }
                self.of.insert(action, combination);
            }
            None => {
                self.of.remove(&action);
            }
        }
        Ok(())
    }
}

/// Stored as one entry an action, by the action's id: the combination as
/// text, or null for none.
impl Serialize for Combinations {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(Action::ALL.into_iter().map(|action| {
            let combination = self.combination(action).map(|c| c.to_string());
            (action.id(), combination)
        }))
    }
}

/// Read leniently, as a file edited by hand deserves: a combination that
/// cannot be read or is refused leaves its action without one, and an action
/// this version does not know is skipped.
impl<'de> Deserialize<'de> for Combinations {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = BTreeMap::<String, Option<String>>::deserialize(deserializer)?;
        let mut combinations = Combinations::none();
        for action in Action::ALL {
            let Some(Some(text)) = stored.get(action.id()) else {
                continue;
            };
            let Ok(combination) = text.parse::<Combination>() else {
                log::warn!(
                    "the settings file's controller buttons for \"{}\" cannot be read",
                    action.name()
                );
                continue;
            };
            if let Err(refusal) = combinations.set(action, Some(combination)) {
                log::warn!(
                    "the settings file's controller buttons for \"{}\" are not used: {}",
                    action.name(),
                    refusal.message()
                );
            }
        }
        Ok(combinations)
    }
}

/// The controllers, as far as hearing combinations needs them.
pub trait Pads {
    /// The buttons down on the controller in place `slot`, of [`SLOTS`].
    /// `None` when no controller is there.
    fn buttons(&mut self, slot: usize) -> Option<Buttons>;
}

/// What one look at the controllers heard.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Heard {
    /// The actions whose combination went down.
    pub actions: Vec<Action>,
    /// The combination pressed and let go while listening was suspended,
    /// for the box on the Hotkeys page that waits for one.
    pub pressed: Option<Combination>,
}

/// Hears the combinations: turns what the controllers say into presses of
/// actions, each press once.
pub struct Listener<P: Pads> {
    pads: P,
    bound: Vec<(Action, Combination)>,
    /// The actions whose combination was down at the last look.
    down: Vec<Action>,
    suspended: bool,
    /// While suspended: the controller a combination is being pressed on,
    /// and every button that has been down on it since the first.
    pressing: Option<(usize, Buttons)>,
    /// How many looks each place is left alone for, having had no
    /// controller.
    skip: [u32; SLOTS],
}

impl<P: Pads> Listener<P> {
    pub fn new(pads: P, combinations: &Combinations) -> Self {
        Self {
            pads,
            bound: combinations.bound().collect(),
            down: Vec::new(),
            suspended: false,
            pressing: None,
            skip: [0; SLOTS],
        }
    }

    /// Takes changed combinations into use.
    pub fn bind(&mut self, combinations: &Combinations) {
        self.bound = combinations.bound().collect();
    }

    /// Stops hearing actions and takes down what is pressed, or hears
    /// actions again.
    pub fn suspend(&mut self, suspended: bool) {
        self.suspended = suspended;
        self.pressing = None;
    }

    /// The buttons down on each controller now.
    fn look(&mut self) -> [Buttons; SLOTS] {
        let mut down = [Buttons::NONE; SLOTS];
        for (slot, down) in down.iter_mut().enumerate() {
            if self.skip[slot] > 0 {
                self.skip[slot] -= 1;
                continue;
            }
            match self.pads.buttons(slot) {
                Some(buttons) => *down = buttons,
                None => self.skip[slot] = EMPTY_SLOT_LOOKS,
            }
        }
        down
    }

    /// What happened since the last look.
    pub fn listen(&mut self) -> Heard {
        if self.bound.is_empty() && !self.suspended {
            self.down.clear();
            return Heard::default();
        }
        let pads = self.look();
        let down: Vec<Action> = self
            .bound
            .iter()
            .filter(|(_, combination)| pads.iter().any(|pad| combination.is_down_in(*pad)))
            .map(|(action, _)| *action)
            .collect();
        let actions: Vec<Action> = down
            .iter()
            .filter(|action| !self.down.contains(action))
            .copied()
            .collect();
        self.down = down;
        if !self.suspended {
            return Heard {
                actions,
                pressed: None,
            };
        }
        let pressed = match self.pressing {
            None => {
                let first = pads.iter().position(|pad| !pad.is_empty());
                self.pressing = first.map(|slot| (slot, pads[slot]));
                None
            }
            Some((slot, held)) if pads[slot].is_empty() => {
                self.pressing = None;
                Combination::of(held)
            }
            Some((slot, held)) => {
                self.pressing = Some((slot, held.with(pads[slot])));
                None
            }
        };
        Heard {
            actions: Vec::new(),
            pressed,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    fn combination(text: &str) -> Combination {
        text.parse()
            .unwrap_or_else(|()| panic!("{text} is not a combination"))
    }

    fn buttons(text: &str) -> Buttons {
        if text.is_empty() {
            Buttons::NONE
        } else {
            combination(text).buttons()
        }
    }

    #[test]
    fn a_combination_is_down_when_all_its_buttons_are_down_on_the_controller() {
        // (the combination, the buttons down on one controller, down?)
        for (asked, down, expected) in [
            ("LB+RB", "LB+RB", true),
            ("LB+RB", "LB+RB+A", true),
            ("LB+RB", "RB+LT+D-pad up+LB", true),
            ("LB+RB", "LB", false),
            ("LB+RB", "RB", false),
            ("LB+RB", "LT+RT", false),
            ("LB+RB", "", false),
            ("LB+RB+A", "LB+RB", false),
            ("View+Menu", "View+Menu", true),
            ("View+Menu", "Menu", false),
            ("Y", "Y", true),
            ("Y", "X+Y", true),
            ("Y", "X", false),
            (
                "LT+RT+Left stick+Right stick",
                "LT+RT+Left stick+Right stick",
                true,
            ),
            ("LT+RT+Left stick+Right stick", "LT+RT+Left stick", false),
        ] {
            assert_eq!(
                combination(asked).is_down_in(buttons(down)),
                expected,
                "{asked} with {down:?} down"
            );
        }
    }

    #[test]
    fn a_combination_reads_back_from_the_text_it_shows_as() {
        for text in [
            "LB+RB",
            "LB+RB+LT+RT",
            "View+Menu",
            "Left stick+Right stick",
            "D-pad up+D-pad down+D-pad left+D-pad right",
            "A+B+X+Y",
            "Y",
        ] {
            assert_eq!(combination(text).to_string(), text);
        }
    }

    #[test]
    fn a_combination_is_read_whatever_its_order_case_and_spaces() {
        assert_eq!(combination("a + rb+lb").to_string(), "LB+RB+A");
        assert_eq!(
            combination("LEFTSTICK+d-padup").to_string(),
            "Left stick+D-pad up"
        );
        assert_eq!(combination("Back+Start").to_string(), "View+Menu");
        assert_eq!(combination("A+A").to_string(), "A");
        for unknown in ["", "+", "LB+", "LB+Q", "Alt+F8", "Guide"] {
            assert_eq!(unknown.parse::<Combination>(), Err(()), "{unknown:?}");
        }
    }

    #[test]
    fn buttons_are_read_from_what_xinput_reports() {
        // From Microsoft's XINPUT_GAMEPAD: the bits of `wButtons`.
        for (bits, expected) in [
            (0x0000, ""),
            (0x0001, "D-pad up"),
            (0x0002, "D-pad down"),
            (0x0004, "D-pad left"),
            (0x0008, "D-pad right"),
            (0x0010, "Menu"),
            (0x0020, "View"),
            (0x0040, "Left stick"),
            (0x0080, "Right stick"),
            (0x0100, "LB"),
            (0x0200, "RB"),
            (0x1000, "A"),
            (0x2000, "B"),
            (0x4000, "X"),
            (0x8000, "Y"),
            (0x1300, "LB+RB+A"),
            // The two bits XInput keeps to itself.
            (0x0C00, ""),
        ] {
            assert_eq!(
                Buttons::from_xinput(bits, 0, 0),
                buttons(expected),
                "{bits:#06x}"
            );
        }
        // A trigger is down past Microsoft's threshold of 30, of 255.
        assert_eq!(Buttons::from_xinput(0, 30, 30), Buttons::NONE);
        assert_eq!(Buttons::from_xinput(0, 31, 0), buttons("LT"));
        assert_eq!(Buttons::from_xinput(0, 0, 255), buttons("RT"));
        assert_eq!(Buttons::from_xinput(0x0100, 200, 200), buttons("LB+LT+RT"));
    }

    #[test]
    fn a_single_button_is_taken_and_warned_against() {
        let mut combinations = Combinations::none();

        assert_eq!(
            combinations.set(Action::Mark, Some(combination("Y"))),
            Ok(())
        );

        assert_eq!(
            combinations.combination(Action::Mark),
            Some(combination("Y"))
        );
        assert_eq!(
            combination("Y").warning().as_deref(),
            Some("Games use Y by itself. Add another button.")
        );
        assert_eq!(
            combination("Left stick").warning().as_deref(),
            Some("Games use Left stick by itself. Add another button.")
        );
        for several in ["LB+RB", "View+Menu", "LT+RT+A"] {
            assert_eq!(combination(several).warning(), None, "{several}");
        }
    }

    #[test]
    fn a_combination_another_action_has_is_refused_naming_that_action() {
        let mut combinations = Combinations::none();
        combinations
            .set(Action::SaveClip, Some(combination("LB+RB")))
            .unwrap();

        let refused = combinations.set(Action::Mark, Some(combination("RB+LB")));

        assert_eq!(refused, Err(Refusal::Taken(Action::SaveClip)));
        assert_eq!(combinations.combination(Action::Mark), None);
        // Its own again, another one, or none are all fine.
        assert_eq!(
            combinations.set(Action::SaveClip, Some(combination("LB+RB"))),
            Ok(())
        );
        assert_eq!(
            combinations.set(Action::Mark, Some(combination("LB+RB+A"))),
            Ok(())
        );
        assert_eq!(combinations.set(Action::SaveClip, None), Ok(()));
        assert_eq!(
            combinations.set(Action::Mark, Some(combination("LB+RB"))),
            Ok(())
        );
    }

    #[test]
    fn no_action_starts_with_a_combination() {
        let combinations = Combinations::default();

        for action in Action::ALL {
            assert_eq!(combinations.combination(action), None);
        }
    }

    #[test]
    fn combinations_are_stored_by_action_as_text() {
        let mut combinations = Combinations::none();
        combinations
            .set(Action::Record, Some(combination("LB+RB+A")))
            .unwrap();
        combinations
            .set(Action::Mark, Some(combination("Y")))
            .unwrap();

        let stored = serde_json::to_value(&combinations).unwrap();

        assert_eq!(stored["record"], "LB+RB+A");
        assert_eq!(stored["mark"], "Y");
        assert_eq!(stored["saveClip"], serde_json::Value::Null);
        assert_eq!(
            serde_json::from_value::<Combinations>(stored).unwrap(),
            combinations
        );
    }

    #[test]
    fn a_hand_edited_file_cannot_get_a_refused_combination_in() {
        let stored = serde_json::json!({
            "saveClip": "lb + rb",
            "record": "RB+LB",
            "screenshot": "not buttons",
            "mark": null,
            "fromALaterVersion": "A+B",
        });

        let combinations: Combinations = serde_json::from_value(stored).unwrap();

        assert_eq!(
            combinations.combination(Action::SaveClip),
            Some(combination("LB+RB"))
        );
        assert_eq!(
            combinations.combination(Action::Record),
            None,
            "already used"
        );
        assert_eq!(combinations.combination(Action::Screenshot), None);
        assert_eq!(combinations.combination(Action::Mark), None);
    }

    /// Controllers a test presses buttons on.
    #[derive(Default)]
    struct Controllers {
        /// The buttons down in each place; `None` where no controller is.
        pads: [Option<Buttons>; SLOTS],
        /// How often each place was asked.
        asked: [u32; SLOTS],
    }

    #[derive(Clone, Default)]
    struct FakePads(Rc<RefCell<Controllers>>);

    impl Pads for FakePads {
        fn buttons(&mut self, slot: usize) -> Option<Buttons> {
            let mut controllers = self.0.borrow_mut();
            controllers.asked[slot] += 1;
            controllers.pads[slot]
        }
    }

    struct Fixture {
        controllers: Rc<RefCell<Controllers>>,
        listener: Listener<FakePads>,
    }

    impl Fixture {
        /// Two controllers, in the first two places.
        fn new(bound: &[(Action, &str)]) -> Self {
            let mut combinations = Combinations::none();
            for (action, text) in bound {
                combinations.set(*action, Some(combination(text))).unwrap();
            }
            let pads = FakePads::default();
            pads.0.borrow_mut().pads = [Some(Buttons::NONE), Some(Buttons::NONE), None, None];
            Self {
                controllers: pads.0.clone(),
                listener: Listener::new(pads, &combinations),
            }
        }

        /// Makes these the buttons down on the controller in `slot`.
        fn hold(&mut self, slot: usize, text: &str) {
            self.controllers.borrow_mut().pads[slot] = Some(buttons(text));
        }

        /// Looks `looks` times, as the thread does, and returns the actions
        /// heard.
        fn pass(&mut self, looks: u32) -> Vec<Action> {
            (0..looks)
                .flat_map(|_| self.listener.listen().actions)
                .collect()
        }

        /// Looks `looks` times and returns the combinations taken down for
        /// the page.
        fn pressed(&mut self, looks: u32) -> Vec<String> {
            (0..looks)
                .filter_map(|_| self.listener.listen().pressed)
                .map(|combination| combination.to_string())
                .collect()
        }
    }

    #[test]
    fn a_combination_fires_when_its_last_button_goes_down() {
        let mut f = Fixture::new(&[(Action::SaveClip, "LB+RB")]);

        f.hold(0, "LB");
        assert_eq!(f.pass(4), []);
        f.hold(0, "LB+RB");
        assert_eq!(f.pass(1), [Action::SaveClip]);
    }

    #[test]
    fn a_combination_held_down_counts_once() {
        let mut f = Fixture::new(&[(Action::SaveClip, "LB+RB")]);

        f.hold(0, "LB+RB");
        assert_eq!(f.pass(120), [Action::SaveClip]);

        // Letting one button go and pressing it again is a second press.
        f.hold(0, "LB");
        assert_eq!(f.pass(2), []);
        f.hold(0, "LB+RB");
        assert_eq!(f.pass(2), [Action::SaveClip]);
    }

    #[test]
    fn buttons_spread_over_two_controllers_do_not_fire() {
        let mut f = Fixture::new(&[(Action::SaveClip, "LB+RB")]);

        f.hold(0, "LB");
        f.hold(1, "RB");
        assert_eq!(f.pass(4), []);

        // All of them on the second controller do.
        f.hold(1, "RB+LB");
        assert_eq!(f.pass(1), [Action::SaveClip]);
    }

    #[test]
    fn other_buttons_down_do_not_stop_a_combination() {
        let mut f = Fixture::new(&[(Action::Mark, "View+Menu"), (Action::Record, "LB+RB+A")]);

        f.hold(0, "LT+View+Menu+D-pad left");

        assert_eq!(f.pass(2), [Action::Mark]);
    }

    #[test]
    fn nothing_is_heard_while_listening_is_suspended() {
        let mut f = Fixture::new(&[(Action::Record, "LB+RB")]);

        f.listener.suspend(true);
        f.hold(0, "LB+RB");
        assert_eq!(f.pass(4), []);

        // Still held when the box loses focus: not a press.
        f.listener.suspend(false);
        assert_eq!(f.pass(4), []);
        f.hold(0, "");
        f.pass(1);
        f.hold(0, "LB+RB");
        assert_eq!(f.pass(1), [Action::Record]);
    }

    #[test]
    fn what_is_pressed_while_suspended_is_taken_down_once_every_button_is_let_go() {
        let mut f = Fixture::new(&[]);
        f.listener.suspend(true);

        // The buttons go down one after another and come up one by one.
        f.hold(0, "LB");
        assert_eq!(f.pressed(2), [] as [&str; 0]);
        f.hold(0, "LB+RB");
        assert_eq!(f.pressed(2), [] as [&str; 0]);
        f.hold(0, "LB+RB+A");
        f.pressed(2);
        f.hold(0, "RB");
        assert_eq!(f.pressed(2), [] as [&str; 0]);
        f.hold(0, "");

        assert_eq!(f.pressed(3), ["LB+RB+A"]);
    }

    #[test]
    fn a_second_controller_s_buttons_are_not_part_of_what_is_taken_down() {
        let mut f = Fixture::new(&[]);
        f.listener.suspend(true);

        f.hold(1, "X");
        f.pressed(1);
        f.hold(0, "LB");
        f.hold(1, "X+Y");
        f.pressed(1);
        f.hold(1, "");

        assert_eq!(f.pressed(1), ["X+Y"]);
    }

    #[test]
    fn nothing_is_taken_down_while_actions_are_heard() {
        let mut f = Fixture::new(&[(Action::Record, "LB+RB")]);

        f.hold(0, "LB+RB");
        f.pressed(2);
        f.hold(0, "");

        assert_eq!(f.pressed(2), [] as [&str; 0]);
    }

    #[test]
    fn the_controllers_are_left_alone_while_no_action_has_a_combination() {
        let mut f = Fixture::new(&[]);

        f.pass(40);
        assert_eq!(f.controllers.borrow().asked, [0; SLOTS]);

        // A waiting box needs them.
        f.listener.suspend(true);
        f.pass(1);
        assert_eq!(f.controllers.borrow().asked, [1; SLOTS]);
    }

    #[test]
    fn a_place_without_a_controller_is_asked_again_only_every_two_seconds() {
        let mut f = Fixture::new(&[(Action::Record, "LB+RB")]);

        // Four seconds of looks, 40 a second.
        f.pass(160);

        let asked = f.controllers.borrow().asked;
        assert_eq!(asked[0], 160, "a controller is asked at every look");
        assert_eq!(asked[2], 2);

        // A controller plugged in there is heard within two seconds.
        f.hold(2, "LB+RB");
        assert_eq!(f.pass(81), [Action::Record]);
    }

    #[test]
    fn changed_combinations_are_heard_and_the_old_ones_are_not() {
        let mut f = Fixture::new(&[(Action::Record, "LB+RB")]);
        let mut combinations = Combinations::none();
        combinations
            .set(Action::Record, Some(combination("View+Menu")))
            .unwrap();

        f.listener.bind(&combinations);

        f.hold(0, "LB+RB");
        assert_eq!(f.pass(2), []);
        f.hold(0, "View+Menu");
        assert_eq!(f.pass(2), [Action::Record]);
    }
}
