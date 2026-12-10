//! Which capture gives the recording its picture: OBS's game capture, from
//! inside the game, or the screen. These are the rules and nothing else: no
//! OBS, no Windows. `capture` tells a [`Chooser`] what it sees a few times a
//! second and does what it gets back.
//!
//! The rules, from the recorder reference of spec #21 ("Hosting libobs", 4
//! to 10):
//!
//! - The game capture is only ever aimed at the followed game's own window,
//!   and only while that window is in front.
//! - While the game capture has the game, the screen is not captured. The
//!   two together made one graphics card skip most of its frames.
//! - Another window takes the capture only after [`TAKE_OVER`] in front.
//!   The game capture is then hidden, which makes OBS let go of the game
//!   without unloading from it, and shown again when the game returns.
//! - Attaching is tried a few times a process and no more
//!   ([`TRIES_SURE`], [`TRY_GAPS`]). Left to itself OBS tries every few
//!   seconds for ever, starting a helper program each time.
//! - A game that cannot be opened is never tried.
//! - A picture is looked at ([`crate::black`]) and a black one is not
//!   trusted: the screen changes to its other method, and a game whose
//!   picture is black while the screen has one is recorded from the screen.
//!
//! With chosen apps (item 11) none of that applies. The picture is then the
//! window of one chosen app, from OBS's window capture:
//!
//! - The chosen app in front is recorded. With none in front it is the
//!   last one recorded, while it is open.
//! - After [`NO_APP_PICTURE`] without a picture from a chosen app the
//!   screen is recorded instead, and the reason is told. The app capture
//!   stays aimed, and takes the picture back when it has one.
//! - With no app chosen everything is as if apps had never been heard of.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use recorder_core::recorder_process::protocol::{Capture, FollowedGame, MOST_APPS};

/// How long another window must stay in front before it takes the capture.
pub const TAKE_OVER: Duration = Duration::from_secs(3);
/// How many times attaching is tried in one process of a sure game, and of
/// an app that only might be a game.
pub const TRIES_SURE: u8 = 3;
pub const TRIES_UNSURE: u8 = 1;
/// The wait before the second try, and before every later one.
pub const TRY_GAPS: [Duration; 2] = [Duration::from_secs(15), Duration::from_secs(30)];
/// How long the game capture is shown for one try. With OBS's slow hook
/// rate it tries at once and again 8 s after a helper that did not attach
/// (`docs/apis/libobs.md`), so this is one helper a try.
pub const TRY_LENGTH: Duration = Duration::from_secs(7);
/// The wait before the first try when another program draws inside games,
/// and when a wrapper DLL sits beside the game. Both attach as the game
/// starts, and attaching in the middle of that crashes games.
pub const WAIT_FOR_OVERLAYS: Duration = Duration::from_secs(6);
pub const WAIT_FOR_WRAPPER: Duration = Duration::from_secs(15);
/// Programs that draw inside games: RivaTuner (MSI Afterburner) and Discord.
pub const OVERLAY_PROCESSES: [&str; 2] = ["RTSS.exe", "Discord.exe"];
/// Graphics libraries Windows has of its own. A copy beside a game's exe is
/// a wrapper: ReShade, DXVK, Special K and mod loaders install themselves
/// under these names.
pub const WRAPPER_FILES: [&str; 9] = [
    "dxgi.dll",
    "d3d8.dll",
    "d3d9.dll",
    "d3d10.dll",
    "d3d11.dll",
    "d3d12.dll",
    "opengl32.dll",
    "ddraw.dll",
    "dinput8.dll",
];
/// A game capture that stays black this long is given up.
pub const NO_PICTURE: Duration = Duration::from_secs(60);
/// A picture is black after this many black looks in a row.
pub const BLACK_LOOKS: u8 = 3;
/// The time between those looks.
pub const LOOK_GAP: Duration = Duration::from_millis(700);
/// The first look at a capture after it is shown or changed, and the time
/// from one check to the next.
pub const FIRST_CHECK: Duration = Duration::from_secs(6);
pub const CHECK_EVERY: Duration = Duration::from_secs(10);
/// The wait before looking at the other capture when a black picture is
/// being compared with it.
pub const COMPARE_AFTER: Duration = Duration::from_secs(2);
/// How many processes are remembered. More than anyone starts in a day.
const REMEMBERED: usize = 32;
/// How long the chosen apps may give no picture before the screen is
/// recorded instead.
pub const NO_APP_PICTURE: Duration = Duration::from_secs(2);

/// How OBS captures a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenMethod {
    /// Desktop duplication (OBS's "DXGI"). It draws no border on any
    /// Windows, so it comes first.
    Duplication,
    /// Windows Graphics Capture. Windows 10 draws a yellow border round
    /// what it captures; Windows 11 lets OBS switch that off.
    GraphicsCapture,
}

impl ScreenMethod {
    /// The method tried first.
    pub const FIRST: Self = Self::Duplication;

    pub fn other(self) -> Self {
        match self {
            Self::Duplication => Self::GraphicsCapture,
            Self::GraphicsCapture => Self::Duplication,
        }
    }
}

/// The window in front.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Front {
    pub pid: u32,
    /// The exe's file name.
    pub exe: String,
    pub title: String,
    /// The window's class, which OBS needs to name a window.
    pub class: String,
    /// The recorder process may open the process: see
    /// `recorder_core::platform::process_can_be_opened`.
    pub can_open: bool,
    /// One of [`OVERLAY_PROCESSES`] runs. Only read the first time the
    /// process is seen, like `wrapper`.
    pub overlays: bool,
    /// One of [`WRAPPER_FILES`] sits beside the exe.
    pub wrapper: bool,
}

/// What a look at the recorded picture found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Black,
    Lit,
}

/// What the recorder sees at one step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    pub front: Option<Front>,
    /// OBS says the game capture has its game.
    pub hooked: bool,
    /// The look the last step asked for, if it asked.
    pub look: Option<Look>,
    /// The windows that are open, whosever they are. Only read while apps
    /// are chosen.
    pub open: Vec<AppWindow>,
    /// OBS says the app capture has a picture.
    pub app_pictured: bool,
}

/// An app's window, as Windows lists it: one with a title and no owner,
/// the kind Alt+Tab shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppWindow {
    /// Windows's own number for the window, which tells two windows of one
    /// app apart.
    pub id: u64,
    pub pid: u32,
    /// The exe's file name.
    pub exe: String,
    pub title: String,
    pub class: String,
    pub minimised: bool,
    /// It is the window in front, or a dialog of its is.
    pub in_front: bool,
}

impl AppWindow {
    /// OBS's name for the window, as its `window` setting takes it.
    pub fn window_id(&self) -> String {
        window_id(&self.title, &self.class, &self.exe)
    }
}

/// The window the game capture is aimed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub pid: u32,
    pub exe: String,
    /// The window's title when it was last seen. It may change while the
    /// game runs; the target is the same while `pid` and `exe` are.
    pub title: String,
    pub class: String,
}

impl Target {
    /// OBS's name for the window, as its `window` setting takes it.
    pub fn window_id(&self) -> String {
        window_id(&self.title, &self.class, &self.exe)
    }
}

/// What should be showing after a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The screen capture, by this method. `None` while the game capture
    /// has the game.
    pub screen: Option<ScreenMethod>,
    /// The game capture, aimed at this window. With `screen` it is trying
    /// to attach and has no picture yet.
    pub game: Option<Target>,
    /// Take a look at the picture and give it to the next step.
    pub look: bool,
    /// Set when what gives the picture, or the reason, changed.
    pub news: Option<News>,
    /// The app capture, aimed at this window of a chosen app. With `screen`
    /// it has no picture and the screen stands in for it.
    pub app: Option<AppWindow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct News {
    pub capture: Capture,
    pub why: Why,
}

/// Why the capture is what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// No game is followed.
    NoGame,
    /// The followed game's window is not the one in front.
    NotInFront,
    /// The game capture is waiting for a try or in one.
    Attaching,
    /// The game capture has the game.
    Hooked,
    /// The game capture had this game before and is taking it again.
    Returning,
    /// The game's picture is black and the screen is being looked at.
    Comparing,
    GaveUp(GaveUp),

    /// The chosen app in front is recorded.
    AppInFront,
    /// No chosen app is in front, so the last one recorded still is.
    LastApp,
    /// The screen, because no chosen app is in front and the last one
    /// recorded is not open.
    NoApp,
    /// The screen, because the chosen app is minimised.
    AppMinimised,
    /// The screen, because the chosen app's window gave no picture.
    AppNoPicture,
}

/// Why a game is recorded from the screen for as long as its process lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GaveUp {
    CannotOpen,
    DidNotAttach,
    Black,
    NoPicture,
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoGame => "no game is followed",
            Self::NotInFront => "the game is not in front",
            Self::Attaching => "the game capture is attaching to the game",
            Self::Hooked => "the game capture has the game",
            Self::Returning => "the game capture is taking the game again",
            Self::Comparing => "the game's picture is black, so the screen is looked at",
            Self::GaveUp(GaveUp::CannotOpen) => {
                "the game cannot be opened: it runs as administrator or under anti-cheat"
            }
            Self::GaveUp(GaveUp::DidNotAttach) => "the game capture did not attach to the game",
            Self::GaveUp(GaveUp::Black) => {
                "the game capture gave a black picture while the screen had one"
            }
            Self::GaveUp(GaveUp::NoPicture) => "the game capture gave no picture for a minute",
            Self::AppInFront => "the chosen app in front is recorded",
            Self::LastApp => "no chosen app is in front, so the last one recorded still is",
            Self::NoApp => "no chosen app is in front and the last one recorded is not open",
            Self::AppMinimised => "the chosen app is minimised",
            Self::AppNoPicture => "the chosen app gave no picture for two seconds",
        })
    }
}

/// The reason as the app is told it: `why`, and the app it is about.
pub fn reason(why: Why, app: Option<&AppWindow>) -> String {
    let about_an_app = matches!(
        why,
        Why::AppInFront | Why::LastApp | Why::AppMinimised | Why::AppNoPicture
    );
    match app.filter(|_| about_an_app) {
        Some(app) => format!("{why} ({})", app.exe),
        None => why.to_string(),
    }
}

/// True if a file beside a game's exe is a wrapper DLL.
pub fn has_wrapper(beside: &[String]) -> bool {
    beside.iter().any(|name| {
        WRAPPER_FILES
            .iter()
            .any(|wrapper| name.eq_ignore_ascii_case(wrapper))
    })
}

/// OBS's name for a window, as its `window` setting takes it: title, class
/// and exe joined by colons, each with `#` and `:` escaped. OBS reads an
/// empty class as no window at all.
pub fn window_id(title: &str, class: &str, exe: &str) -> String {
    let escape = |text: &str| text.replace('#', "#22").replace(':', "#3A");
    format!("{}:{}:{}", escape(title), escape(class), escape(exe))
}

/// A process: its id and its exe's name in lower case. Windows uses ids
/// again, so the id alone is not enough.
type Key = (u32, String);

fn key_of(front: &Front) -> Key {
    (front.pid, front.exe.to_lowercase())
}

/// When to look at a picture next, and how many black looks came in a row.
#[derive(Debug, Clone, Copy)]
struct Watch {
    next: Duration,
    blacks: u8,
}

impl Watch {
    fn after(now: Duration, wait: Duration) -> Self {
        Self {
            next: now + wait,
            blacks: 0,
        }
    }

    fn due(&self, now: Duration) -> bool {
        now >= self.next
    }

    /// Takes a look in. One lit look settles a check, and it takes
    /// [`BLACK_LOOKS`] black ones [`LOOK_GAP`] apart to call it black.
    fn saw(&mut self, now: Duration, look: Look) -> Option<Look> {
        if look == Look::Black && self.blacks + 1 < BLACK_LOOKS {
            self.blacks += 1;
            self.next = now + LOOK_GAP;
            return None;
        }
        *self = Self::after(now, CHECK_EVERY);
        Some(look)
    }
}

/// How far attaching to one process has got.
#[derive(Debug)]
enum Attach {
    /// `tries` are used up and the next may begin at `next`.
    Waiting {
        tries: u8,
        next: Duration,
    },
    /// The game capture is shown until `until`, for OBS to attach.
    Trying {
        tries: u8,
        until: Duration,
    },
    Attached(Attached),
    GivenUp(GaveUp),
}

/// A process the game capture got into. OBS's hook stays loaded in it, so
/// showing the game capture again takes the game without a new helper.
#[derive(Debug)]
struct Attached {
    tries: u8,
    /// Since when the game capture is shown and OBS does not have the game.
    lost: Option<Duration>,
    watch: Watch,
    /// Since when the game's picture is black.
    black_since: Option<Duration>,
    doubt: Doubt,
}

/// What is being done about a black picture from the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doubt {
    None,
    /// The screen is shown instead, to see whether it has a picture.
    Comparing,
    /// The screen had one. The game capture is shown again: black once
    /// more and it is given up, a picture and all is well. One black
    /// moment that ends while the screen is looked at must not cost a game
    /// its capture.
    Confirming,
    /// The screen was black too, so black is what the game shows.
    Compared,
}

/// What a process's state asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    Screen,
    /// The screen, with the game capture shown and trying.
    Both,
    Game,
    /// The screen alone, looked at for the game's sake.
    Compare,
}

/// Whose picture a look was asked of.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Subject {
    Screen,
    Game(Key),
}

#[derive(Debug)]
struct Screen {
    method: ScreenMethod,
    shown: bool,
    watch: Watch,
    /// Changes of method since the screen last had a picture. After two it
    /// is back on the method it began with and stays: the screen is black.
    switches: u8,
}

/// The chosen apps, and how recording them stands.
#[derive(Debug, Default)]
struct Apps {
    /// Their exes' names, in lower case.
    chosen: Vec<String>,
    /// The process of the app that last gave the picture.
    recorded: Option<Key>,
    /// The window the last step aimed the app capture at. A picture only
    /// counts when it is this window's.
    aimed: Option<u64>,
    /// Since when no chosen app gives a picture.
    missing_since: Option<Duration>,
}

#[derive(Debug)]
pub struct Chooser {
    apps: Apps,
    game: Option<FollowedGame>,
    /// The process whose window is in front, and since when.
    candidate: Option<Key>,
    candidate_since: Duration,
    /// The window that has the capture: in front for [`TAKE_OVER`].
    holder: Option<Front>,
    processes: HashMap<Key, Attach>,
    /// The followed game's process that has the capture, if one has.
    current: Option<Key>,
    screen: Screen,
    asked: Option<Subject>,
    told: Option<News>,
}

impl Default for Chooser {
    fn default() -> Self {
        Self::new()
    }
}

impl Chooser {
    pub fn new() -> Self {
        Self {
            apps: Apps::default(),
            game: None,
            candidate: None,
            candidate_since: Duration::ZERO,
            holder: None,
            processes: HashMap::new(),
            current: None,
            screen: Screen {
                method: ScreenMethod::FIRST,
                shown: false,
                watch: Watch::after(Duration::ZERO, FIRST_CHECK),
                switches: 0,
            },
            asked: None,
            told: None,
        }
    }

    /// The game to capture from now on. What is known about its processes
    /// is kept: following the same game again does not earn it new tries.
    pub fn follow(&mut self, game: Option<FollowedGame>) {
        self.game = game;
    }

    /// True if a game is followed and no app is chosen. Otherwise the
    /// window in front does not matter and need not be looked up.
    pub fn is_following(&self) -> bool {
        self.game.is_some() && !self.has_apps()
    }

    /// The apps to record instead of the full screen, by exe name. The
    /// first [`MOST_APPS`] count. None means the full screen again.
    pub fn choose_apps(&mut self, apps: &[String]) {
        let mut chosen: Vec<String> = Vec::new();
        for app in apps.iter().map(|app| app.trim().to_lowercase()) {
            if !app.is_empty() && !chosen.contains(&app) && chosen.len() < MOST_APPS {
                chosen.push(app);
            }
        }
        if chosen != self.apps.chosen {
            // An app that is still chosen goes on being recorded.
            let recorded = self.apps.recorded.take();
            self.apps = Apps {
                recorded: recorded.filter(|(_, exe)| chosen.contains(exe)),
                chosen,
                ..Apps::default()
            };
        }
    }

    /// True if apps are chosen. The open windows are only needed then.
    pub fn has_apps(&self) -> bool {
        !self.apps.chosen.is_empty()
    }

    /// True if `exe` is the followed game's.
    pub fn follows(&self, exe: &str) -> bool {
        self.game
            .as_ref()
            .is_some_and(|game| game.process.eq_ignore_ascii_case(exe))
    }

    /// True if the process of `front` has not been weighed yet, which is
    /// when its `overlays` and `wrapper` are read.
    pub fn is_new(&self, front: &Front) -> bool {
        !self.processes.contains_key(&key_of(front))
    }

    /// Takes in what the recorder sees at `now`, a time on any steady
    /// clock, and says what should be showing.
    pub fn step(&mut self, now: Duration, seen: &Seen) -> Wanted {
        if self.has_apps() {
            return self.step_apps(now, seen);
        }
        self.settle(now, seen.front.as_ref());
        let look = self.asked.take().zip(seen.look);

        let game = self.holder.clone().filter(|front| self.follows(&front.exe));
        let key = game.as_ref().map(key_of);
        if self.current != key {
            if let Some(left) = self.current.take() {
                self.leave(now, &left);
            }
            self.current = key.clone();
        }

        let mut ask_of_game = false;
        let (plan, why) = match &game {
            None if self.game.is_none() => (Plan::Screen, Why::NoGame),
            None => (Plan::Screen, Why::NotInFront),
            Some(front) => {
                let look = match &look {
                    Some((Subject::Game(asked), look)) if Some(asked) == key.as_ref() => {
                        Some(*look)
                    }
                    _ => None,
                };
                self.attach(now, front, seen.hooked, look, &mut ask_of_game)
            }
        };

        let mut ask_of_screen = false;
        let screen = if plan == Plan::Game {
            self.screen.shown = false;
            None
        } else {
            let look = match &look {
                Some((Subject::Screen, look)) => Some(*look),
                _ => None,
            };
            Some(
                self.screen
                    .show(now, plan == Plan::Compare, look, &mut ask_of_screen),
            )
        };
        self.asked = match (ask_of_game, ask_of_screen, key) {
            (true, _, Some(key)) => Some(Subject::Game(key)),
            (false, true, _) => Some(Subject::Screen),
            _ => None,
        };

        let news = News {
            capture: match screen {
                Some(_) => Capture::Screen,
                None => Capture::Game,
            },
            why,
        };
        Wanted {
            screen,
            game: game
                .filter(|_| matches!(plan, Plan::Both | Plan::Game))
                .map(|front| Target {
                    pid: front.pid,
                    exe: front.exe,
                    title: front.title,
                    class: front.class,
                }),
            look: self.asked.is_some(),
            news: (self.told != Some(news)).then(|| {
                self.told = Some(news);
                news
            }),
            app: None,
        }
    }

    /// A step while apps are chosen. The game capture is not used: a game
    /// that is to be recorded this way is chosen like any other app.
    fn step_apps(&mut self, now: Duration, seen: &Seen) -> Wanted {
        let look = self.asked.take().zip(seen.look);
        if let Some(left) = self.current.take() {
            self.leave(now, &left);
        }
        self.holder = None;
        self.candidate = None;

        let process_of = |window: &AppWindow| (window.pid, window.exe.to_lowercase());
        let windows: Vec<&AppWindow> = seen
            .open
            .iter()
            // OBS reads a window without a class as no window at all.
            .filter(|window| !window.class.is_empty())
            .filter(|window| self.apps.chosen.contains(&window.exe.to_lowercase()))
            .collect();
        let in_front = windows.iter().find(|window| window.in_front).copied();
        // The chosen app in front, or else the last one recorded.
        let window = in_front.or_else(|| {
            let recorded = self.apps.recorded.as_ref()?;
            let mut own = windows
                .iter()
                .filter(|window| process_of(window) == *recorded);
            // The window that was being recorded, while it is open.
            own.clone()
                .find(|window| Some(window.id) == self.apps.aimed)
                .or_else(|| own.next())
                .copied()
        });

        let pictured = seen.app_pictured
            && window.is_some_and(|window| {
                !window.minimised && Some(window.id) == self.apps.aimed
            });
        self.apps.aimed = window.map(|window| window.id);
        if pictured {
            self.apps.missing_since = None;
            self.apps.recorded = window.map(process_of);
        }
        let missing_for = match pictured {
            true => Duration::ZERO,
            false => now.saturating_sub(*self.apps.missing_since.get_or_insert(now)),
        };

        let mut ask = false;
        let screen = if !pictured && missing_for >= NO_APP_PICTURE {
            let look = match &look {
                Some((Subject::Screen, look)) => Some(*look),
                _ => None,
            };
            Some(self.screen.show(now, false, look, &mut ask))
        } else {
            self.screen.shown = false;
            None
        };
        self.asked = ask.then_some(Subject::Screen);

        // While a picture is only being waited for there is nothing to tell.
        let news = match (pictured, screen, window) {
            (true, ..) => Some(News {
                capture: Capture::App,
                why: match in_front {
                    Some(_) => Why::AppInFront,
                    None => Why::LastApp,
                },
            }),
            (false, None, _) => None,
            (false, Some(_), window) => Some(News {
                capture: Capture::Screen,
                why: match window {
                    None => Why::NoApp,
                    Some(window) if window.minimised => Why::AppMinimised,
                    Some(_) => Why::AppNoPicture,
                },
            }),
        };
        Wanted {
            screen,
            game: None,
            look: ask,
            news: news.filter(|news| self.told != Some(*news)).inspect(|news| {
                self.told = Some(*news);
            }),
            app: window.cloned(),
        }
    }

    /// Follows the window in front, and hands it the capture once it has
    /// been there for [`TAKE_OVER`].
    fn settle(&mut self, now: Duration, front: Option<&Front>) {
        let key = front.map(key_of);
        if key != self.candidate {
            self.candidate = key.clone();
            self.candidate_since = now;
        }
        let same = key == self.holder.as_ref().map(key_of);
        if same || now.saturating_sub(self.candidate_since) >= TAKE_OVER {
            // Also when it is the same process: its title may have changed.
            self.holder = front.cloned();
        }
    }

    /// The followed game's process `key` no longer has the capture.
    fn leave(&mut self, now: Duration, key: &Key) {
        match self.processes.get_mut(key) {
            // The try is spent: OBS started its helper when it began.
            Some(Attach::Trying { tries, .. }) => {
                let tries = *tries;
                self.processes.insert(key.clone(), waiting(tries, now));
            }
            Some(Attach::Attached(attached)) => {
                attached.lost = None;
                attached.black_since = None;
                attached.doubt = Doubt::None;
                attached.watch = Watch::after(now, FIRST_CHECK);
            }
            _ => {}
        }
    }

    /// What the followed game's process in front asks for.
    fn attach(
        &mut self,
        now: Duration,
        front: &Front,
        hooked: bool,
        look: Option<Look>,
        ask: &mut bool,
    ) -> (Plan, Why) {
        let limit = match self.game.as_ref().is_some_and(|game| game.sure) {
            true => TRIES_SURE,
            false => TRIES_UNSURE,
        };
        let key = key_of(front);
        if !self.processes.contains_key(&key) && self.processes.len() >= REMEMBERED {
            self.processes.clear();
        }
        let state = self.processes.entry(key).or_insert_with(|| {
            if !front.can_open {
                return Attach::GivenUp(GaveUp::CannotOpen);
            }
            let wait = match (front.wrapper, front.overlays) {
                (true, _) => WAIT_FOR_WRAPPER,
                (false, true) => WAIT_FOR_OVERLAYS,
                (false, false) => Duration::ZERO,
            };
            Attach::Waiting {
                tries: 0,
                next: now + wait,
            }
        });
        loop {
            *state = match state {
                Attach::GivenUp(why) => return (Plan::Screen, Why::GaveUp(*why)),
                Attach::Waiting { tries, .. } if *tries >= limit => {
                    Attach::GivenUp(GaveUp::DidNotAttach)
                }
                Attach::Waiting { next, .. } if now < *next => {
                    return (Plan::Screen, Why::Attaching);
                }
                Attach::Waiting { tries, .. } => Attach::Trying {
                    tries: *tries + 1,
                    until: now + TRY_LENGTH,
                },
                Attach::Trying { tries, .. } if hooked => Attach::Attached(Attached {
                    tries: *tries,
                    lost: None,
                    watch: Watch::after(now, FIRST_CHECK),
                    black_since: None,
                    doubt: Doubt::None,
                }),
                Attach::Trying { until, .. } if now < *until => {
                    return (Plan::Both, Why::Attaching);
                }
                Attach::Trying { tries, .. } => waiting(*tries, now),
                Attach::Attached(attached) => match attached.step(now, hooked, look, ask) {
                    Ok(wanted) => return wanted,
                    Err(next) => next,
                },
            };
        }
    }
}

/// The wait after try number `tries` did not attach.
fn waiting(tries: u8, now: Duration) -> Attach {
    let gap = TRY_GAPS[usize::from(tries.max(1) - 1).min(TRY_GAPS.len() - 1)];
    Attach::Waiting {
        tries,
        next: now + gap,
    }
}

impl Attached {
    /// What an attached process asks for, or the state it falls back to.
    fn step(
        &mut self,
        now: Duration,
        hooked: bool,
        look: Option<Look>,
        ask: &mut bool,
    ) -> Result<(Plan, Why), Attach> {
        if self
            .black_since
            .is_some_and(|since| now.saturating_sub(since) >= NO_PICTURE)
        {
            return Err(Attach::GivenUp(GaveUp::NoPicture));
        }
        if self.doubt == Doubt::Comparing {
            // The look is of the screen, which is what shows.
            self.doubt = match look.and_then(|look| self.watch.saw(now, look)) {
                Some(Look::Lit) => Doubt::Confirming,
                Some(Look::Black) => Doubt::Compared,
                None => {
                    *ask = self.watch.due(now);
                    return Ok((Plan::Compare, Why::Comparing));
                }
            };
            // Back to the game, which OBS let go of while it was hidden.
            self.lost = Some(now);
            return Ok((Plan::Both, Why::Returning));
        }
        if !hooked {
            let since = *self.lost.get_or_insert(now);
            if now.saturating_sub(since) >= TRY_LENGTH {
                // OBS has been trying to attach afresh: that was a try.
                return Err(waiting(self.tries + 1, now));
            }
            return Ok((Plan::Both, Why::Returning));
        }
        if self.lost.take().is_some() {
            // Let the game capture give a few frames before judging them.
            self.watch = Watch::after(now, COMPARE_AFTER);
        }
        match look.and_then(|look| self.watch.saw(now, look)) {
            Some(Look::Lit) => {
                self.black_since = None;
                self.doubt = Doubt::None;
            }
            Some(Look::Black) => match self.doubt {
                Doubt::None => {
                    self.black_since.get_or_insert(now);
                    self.doubt = Doubt::Comparing;
                    self.watch = Watch::after(now, COMPARE_AFTER);
                    return Ok((Plan::Compare, Why::Comparing));
                }
                Doubt::Confirming => return Err(Attach::GivenUp(GaveUp::Black)),
                Doubt::Compared | Doubt::Comparing => {}
            },
            None => {}
        }
        *ask = self.watch.due(now);
        Ok((Plan::Game, Why::Hooked))
    }
}

impl Screen {
    /// The method to show the screen with. A screen that is black changes
    /// to the other method, unless it is `comparing`: then the look was
    /// for the game's sake and says nothing about the method.
    fn show(
        &mut self,
        now: Duration,
        comparing: bool,
        look: Option<Look>,
        ask: &mut bool,
    ) -> ScreenMethod {
        if !self.shown {
            self.shown = true;
            self.watch = Watch::after(now, FIRST_CHECK);
        }
        if comparing {
            return self.method;
        }
        match look.and_then(|look| self.watch.saw(now, look)) {
            Some(Look::Lit) => self.switches = 0,
            Some(Look::Black) if self.switches < 2 => {
                self.switches += 1;
                self.method = self.method.other();
                self.watch = Watch::after(now, FIRST_CHECK);
            }
            _ => {}
        }
        *ask = self.watch.due(now);
        self.method
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    const STEP: Duration = Duration::from_millis(250);
    const GAME: &str = "Game.exe";
    /// How long OBS waits to try again after a helper that did not attach,
    /// at the slow hook rate.
    const OBS_TRIES_AGAIN: Duration = Duration::from_secs(8);

    fn secs(seconds: f32) -> Duration {
        Duration::from_secs_f32(seconds)
    }

    fn game_window(pid: u32) -> Front {
        Front {
            pid,
            exe: GAME.into(),
            title: "The Game".into(),
            class: "UnrealWindow".into(),
            can_open: true,
            ..Front::default()
        }
    }

    fn browser() -> Front {
        Front {
            pid: 7,
            exe: "firefox.exe".into(),
            title: "A page".into(),
            can_open: true,
            ..Front::default()
        }
    }

    /// A PC as the recorder reports it: a window in front, and OBS doing
    /// what OBS does with the captures the chooser asks for.
    struct Pc {
        chooser: Chooser,
        now: Duration,
        front: Option<Front>,
        /// The hook takes: the game lets OBS in.
        takes_hook: bool,
        game_black: bool,
        duplication_black: bool,
        graphics_capture_black: bool,

        /// The process the game capture is shown for, and OBS's next try.
        shown: Option<(u32, Duration)>,
        hooked: bool,
        /// Processes with OBS's hook loaded.
        loaded: HashSet<u32>,
        /// When OBS started a helper.
        helpers: Vec<Duration>,
        look: Option<Look>,
        wanted: Option<Wanted>,
        news: Vec<(Capture, Why)>,
        screen_changes: u32,
    }

    impl Pc {
        fn new(sure: bool) -> Self {
            let mut chooser = Chooser::new();
            chooser.follow(Some(FollowedGame {
                process: "game.exe".into(),
                sure,
            }));
            Self {
                chooser,
                now: Duration::ZERO,
                front: Some(game_window(100)),
                takes_hook: true,
                game_black: false,
                duplication_black: false,
                graphics_capture_black: false,
                shown: None,
                hooked: false,
                loaded: HashSet::new(),
                helpers: Vec::new(),
                look: None,
                wanted: None,
                news: Vec::new(),
                screen_changes: 0,
            }
        }

        fn step(&mut self) {
            let seen = Seen {
                front: self.front.clone(),
                hooked: self.hooked,
                look: self.look.take(),
                ..Seen::default()
            };
            let wanted = self.chooser.step(self.now, &seen);
            assert!(
                !(seen.hooked && wanted.game.is_some() && wanted.screen.is_some()),
                "both captures run at {:?}",
                self.now
            );
            assert!(
                wanted.game.is_some() || wanted.screen.is_some(),
                "nothing is captured at {:?}",
                self.now
            );
            if let Some(target) = &wanted.game {
                assert_eq!(target.exe, GAME, "the game capture is aimed elsewhere");
            }

            // OBS: a shown game capture takes a game its hook is in, or
            // starts a helper to get in, now and every so often.
            match &wanted.game {
                None => {
                    self.shown = None;
                    self.hooked = false;
                }
                Some(target) => {
                    let (pid, next_try) = match self.shown {
                        Some((pid, next_try)) if pid == target.pid => (pid, next_try),
                        _ => (target.pid, self.now),
                    };
                    let mut next_try = next_try;
                    if !self.hooked && self.loaded.contains(&pid) {
                        self.hooked = true;
                    } else if !self.hooked && self.now >= next_try {
                        self.helpers.push(self.now);
                        next_try = self.now + OBS_TRIES_AGAIN;
                        if self.takes_hook {
                            self.loaded.insert(pid);
                            self.hooked = true;
                        }
                    }
                    self.shown = Some((pid, next_try));
                }
            }
            if wanted.look {
                let black = match wanted.screen {
                    Some(ScreenMethod::Duplication) => self.duplication_black,
                    Some(ScreenMethod::GraphicsCapture) => self.graphics_capture_black,
                    None => self.game_black,
                };
                self.look = Some(if black { Look::Black } else { Look::Lit });
            }
            if let Some(news) = wanted.news {
                self.news.push((news.capture, news.why));
            }
            let method = |wanted: &Wanted| wanted.screen;
            if let Some(before) = &self.wanted
                && let (Some(a), Some(b)) = (method(before), method(&wanted))
                && a != b
            {
                self.screen_changes += 1;
            }
            self.wanted = Some(wanted);
            self.now += STEP;
        }

        /// Steps until the clock reads `until` seconds.
        fn run_until(&mut self, until: f32) {
            while self.now < secs(until) {
                self.step();
            }
        }

        fn capture(&self) -> Capture {
            match self.wanted.as_ref().unwrap().screen {
                Some(_) => Capture::Screen,
                None => Capture::Game,
            }
        }

        fn why(&self) -> Why {
            self.news.last().unwrap().1
        }

        fn helpers_at(&self) -> Vec<f32> {
            self.helpers.iter().map(Duration::as_secs_f32).collect()
        }
    }

    #[test]
    fn attaching_is_tried_a_set_number_of_times_and_no_more() {
        struct Case {
            name: &'static str,
            sure: bool,
            can_open: bool,
            overlays: bool,
            wrapper: bool,
            takes_hook: bool,
            /// When OBS started a helper, in seconds. The game is in front
            /// from the start and takes the capture after 3 s.
            helpers: &'static [f32],
            capture: Capture,
            why: Why,
        }
        let plain = Case {
            name: "",
            sure: true,
            can_open: true,
            overlays: false,
            wrapper: false,
            takes_hook: true,
            helpers: &[3.0],
            capture: Capture::Game,
            why: Why::Hooked,
        };
        let cases = [
            Case {
                name: "a game that lets OBS in is attached at once",
                ..plain
            },
            Case {
                name: "a sure game gets three tries, 15 s and 30 s apart",
                takes_hook: false,
                // Each try lasts 7 s: 3 to 10, 25 to 32, 62 to 69.
                helpers: &[3.0, 25.0, 62.0],
                capture: Capture::Screen,
                why: Why::GaveUp(GaveUp::DidNotAttach),
                ..plain
            },
            Case {
                name: "an app that only might be a game gets one",
                sure: false,
                takes_hook: false,
                helpers: &[3.0],
                capture: Capture::Screen,
                why: Why::GaveUp(GaveUp::DidNotAttach),
                ..plain
            },
            Case {
                name: "a game that cannot be opened is never tried",
                can_open: false,
                helpers: &[],
                capture: Capture::Screen,
                why: Why::GaveUp(GaveUp::CannotOpen),
                ..plain
            },
            Case {
                name: "the first try waits 6 s for RivaTuner or Discord",
                overlays: true,
                helpers: &[9.0],
                ..plain
            },
            Case {
                name: "and 15 s for a wrapper beside the game",
                wrapper: true,
                overlays: true,
                helpers: &[18.0],
                ..plain
            },
        ];
        for case in cases {
            let mut pc = Pc::new(case.sure);
            pc.takes_hook = case.takes_hook;
            pc.front = Some(Front {
                can_open: case.can_open,
                overlays: case.overlays,
                wrapper: case.wrapper,
                ..game_window(100)
            });

            pc.run_until(300.0);

            assert_eq!(pc.helpers_at(), case.helpers, "{}", case.name);
            assert_eq!(pc.capture(), case.capture, "{}", case.name);
            assert_eq!(pc.why(), case.why, "{}", case.name);
        }
    }

    #[test]
    fn the_screen_is_recorded_while_the_game_capture_attaches() {
        let mut pc = Pc::new(true);
        pc.takes_hook = false;

        pc.run_until(5.0);

        let wanted = pc.wanted.clone().unwrap();
        assert_eq!(wanted.screen, Some(ScreenMethod::Duplication));
        assert_eq!(
            wanted.game,
            Some(Target {
                pid: 100,
                exe: GAME.into(),
                title: "The Game".into(),
                class: "UnrealWindow".into(),
            })
        );
    }

    #[test]
    fn the_screen_is_off_while_the_game_capture_has_the_game() {
        let mut pc = Pc::new(true);

        pc.run_until(5.0);

        assert_eq!(pc.wanted.as_ref().unwrap().screen, None);
        assert_eq!(
            pc.news,
            [
                (Capture::Screen, Why::NotInFront),
                (Capture::Screen, Why::Attaching),
                (Capture::Game, Why::Hooked),
            ]
        );
    }

    #[test]
    fn another_app_in_front_gets_the_screen_and_the_game_returns_without_a_new_helper() {
        let mut pc = Pc::new(true);
        pc.run_until(20.0);
        assert_eq!(pc.capture(), Capture::Game);

        // Alt+Tab. The other window must stay in front 3 s first.
        pc.front = Some(browser());
        pc.run_until(22.75);
        assert_eq!(pc.capture(), Capture::Game);
        pc.run_until(23.25);
        assert_eq!(pc.capture(), Capture::Screen);
        assert_eq!(pc.wanted.as_ref().unwrap().game, None);
        assert_eq!(pc.why(), Why::NotInFront);

        pc.front = Some(game_window(100));
        pc.run_until(40.0);

        assert_eq!(pc.capture(), Capture::Game);
        assert_eq!(pc.helpers_at(), [3.0]);
        assert_eq!(
            pc.news[3..],
            [
                (Capture::Screen, Why::NotInFront),
                (Capture::Screen, Why::Returning),
                (Capture::Game, Why::Hooked),
            ]
        );
    }

    #[test]
    fn a_window_in_front_for_a_moment_changes_nothing() {
        let mut pc = Pc::new(true);
        pc.run_until(20.0);

        pc.front = Some(browser());
        pc.run_until(22.0);
        pc.front = None;
        pc.run_until(24.0);
        pc.front = Some(game_window(100));
        pc.run_until(30.0);

        assert_eq!(pc.news.len(), 3, "{:?}", pc.news);
        assert_eq!(pc.capture(), Capture::Game);
    }

    #[test]
    fn only_the_followed_game_s_window_is_ever_aimed_at() {
        // Another game, full screen or not, is none of the game capture's
        // business: `step` panics if a target is not the followed game.
        let mut pc = Pc::new(true);
        pc.front = Some(Front {
            exe: "OtherGame.exe".into(),
            ..game_window(55)
        });

        pc.run_until(60.0);

        assert_eq!(pc.helpers_at(), [] as [f32; 0]);
        assert_eq!(pc.news, [(Capture::Screen, Why::NotInFront)]);
    }

    #[test]
    fn with_no_game_followed_the_screen_is_recorded() {
        let mut pc = Pc::new(true);
        pc.run_until(20.0);

        pc.chooser.follow(None);
        pc.run_until(21.0);

        assert_eq!(pc.capture(), Capture::Screen);
        assert_eq!(pc.why(), Why::NoGame);
    }

    #[test]
    fn a_try_cut_short_by_another_window_is_still_a_try() {
        let mut pc = Pc::new(true);
        pc.takes_hook = false;
        pc.run_until(4.0);

        pc.front = Some(browser());
        pc.run_until(10.0);
        pc.front = Some(game_window(100));
        pc.run_until(300.0);

        // The game capture was hidden at 7 s and the wait began there.
        assert_eq!(pc.helpers_at(), [3.0, 22.0, 59.0]);
    }

    #[test]
    fn a_game_started_again_is_a_new_process_with_tries_of_its_own() {
        let mut pc = Pc::new(false);
        pc.takes_hook = false;
        pc.run_until(60.0);
        assert_eq!(pc.why(), Why::GaveUp(GaveUp::DidNotAttach));

        pc.front = Some(game_window(101));
        pc.takes_hook = true;
        pc.run_until(70.0);

        assert_eq!(pc.capture(), Capture::Game);
        assert_eq!(pc.helpers_at(), [3.0, 63.0]);
    }

    #[test]
    fn a_hook_that_does_not_come_back_costs_a_try() {
        let mut pc = Pc::new(true);
        pc.run_until(20.0);
        pc.front = Some(browser());
        pc.run_until(30.0);

        // The game threw OBS's hook out while it was away.
        pc.loaded.clear();
        pc.takes_hook = false;
        pc.front = Some(game_window(100));
        pc.run_until(300.0);

        // Back at 33 s: OBS starts a helper, which is try two. Try three
        // is 30 s after that one ends at 40 s.
        assert_eq!(pc.helpers_at(), [3.0, 33.0, 70.0]);
        assert_eq!(pc.why(), Why::GaveUp(GaveUp::DidNotAttach));
    }

    #[test]
    fn a_black_screen_is_tried_with_the_other_method() {
        let mut pc = Pc::new(true);
        pc.front = Some(browser());
        pc.duplication_black = true;

        // Looked at 6 s after it is shown, then twice more 0.7 s apart.
        // At four steps a second each look takes a step to come back and
        // the next is asked for on the step after 0.7 s: 6, 7 and 8 s.
        pc.run_until(8.25);
        assert_eq!(
            pc.wanted.as_ref().unwrap().screen,
            Some(ScreenMethod::Duplication)
        );
        pc.run_until(8.5);
        assert_eq!(
            pc.wanted.as_ref().unwrap().screen,
            Some(ScreenMethod::GraphicsCapture)
        );

        pc.run_until(300.0);
        assert_eq!(
            pc.wanted.as_ref().unwrap().screen,
            Some(ScreenMethod::GraphicsCapture)
        );
        assert_eq!(pc.screen_changes, 1);
    }

    #[test]
    fn a_screen_black_either_way_goes_back_to_the_first_method_and_stays() {
        let mut pc = Pc::new(true);
        pc.front = Some(browser());
        pc.duplication_black = true;
        pc.graphics_capture_black = true;

        pc.run_until(300.0);

        assert_eq!(
            pc.wanted.as_ref().unwrap().screen,
            Some(ScreenMethod::Duplication)
        );
        assert_eq!(pc.screen_changes, 2);

        // Once it has a picture again, the next black spell is a new one.
        pc.duplication_black = false;
        pc.run_until(320.0);
        pc.duplication_black = true;
        pc.run_until(400.0);
        assert_eq!(pc.screen_changes, 4);
    }

    #[test]
    fn a_game_black_while_its_screen_has_a_picture_is_recorded_from_the_screen() {
        let mut pc = Pc::new(true);
        pc.game_black = true;

        pc.run_until(60.0);

        assert_eq!(
            pc.news[2..],
            [
                (Capture::Game, Why::Hooked),
                // Three black looks, so the screen is looked at: it is lit.
                (Capture::Screen, Why::Comparing),
                // The game capture once more, in case the black had ended.
                (Capture::Screen, Why::Returning),
                (Capture::Game, Why::Hooked),
                (Capture::Screen, Why::GaveUp(GaveUp::Black)),
            ]
        );
        assert_eq!(pc.helpers_at(), [3.0]);
        assert_eq!(pc.screen_changes, 0);
    }

    #[test]
    fn a_black_moment_that_ends_while_the_screen_is_looked_at_keeps_the_game_capture() {
        let mut pc = Pc::new(true);
        pc.game_black = true;
        pc.step();
        while pc.why() != Why::Comparing {
            pc.step();
        }

        // The loading screen ends: both have a picture now.
        pc.game_black = false;
        pc.run_until(120.0);

        assert_eq!(pc.capture(), Capture::Game);
        assert_eq!(pc.why(), Why::Hooked);
    }

    #[test]
    fn a_game_that_shows_black_is_left_with_the_game_capture() {
        // A loading screen: the game is black and so is the screen.
        let mut pc = Pc::new(true);
        pc.run_until(20.0);
        pc.game_black = true;
        pc.duplication_black = true;
        pc.run_until(50.0);
        pc.game_black = false;
        pc.duplication_black = false;

        pc.run_until(200.0);

        assert_eq!(pc.capture(), Capture::Game);
        assert_eq!(
            pc.news[3..],
            [
                (Capture::Screen, Why::Comparing),
                (Capture::Screen, Why::Returning),
                (Capture::Game, Why::Hooked),
            ]
        );
        // The screen's method is not blamed for a look taken for the game.
        assert_eq!(pc.screen_changes, 0);
    }

    #[test]
    fn a_game_capture_black_for_a_minute_is_given_up() {
        let mut pc = Pc::new(true);
        pc.game_black = true;
        pc.duplication_black = true;
        pc.graphics_capture_black = true;

        pc.run_until(60.0);
        assert_eq!(pc.capture(), Capture::Game);
        pc.run_until(80.0);

        assert_eq!(pc.why(), Why::GaveUp(GaveUp::NoPicture));
        assert_eq!(pc.capture(), Capture::Screen);
    }

    #[test]
    fn a_wrapper_is_a_graphics_library_beside_the_game() {
        let beside = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };

        assert!(has_wrapper(&beside(&["Game.exe", "DXGI.dll"])));
        assert!(has_wrapper(&beside(&["d3d11.dll"])));
        assert!(!has_wrapper(&beside(&["Game.exe", "steam_api64.dll"])));
        assert!(!has_wrapper(&[]));
    }

    #[test]
    fn a_window_is_named_the_way_obs_reads_it() {
        assert_eq!(
            window_id("Deadlock", "SDL_app", "deadlock.exe"),
            "Deadlock:SDL_app:deadlock.exe"
        );
        // OBS splits on colons and unescapes `#3A` and `#22`.
        assert_eq!(
            window_id("Tomb Raider: Legend #1", "TR:7", "tr.exe"),
            "Tomb Raider#3A Legend #221:TR#3A7:tr.exe"
        );
    }

    const NOTEPAD: &str = "notepad.exe";
    const EDITOR: &str = "Code.exe";
    const BROWSER: &str = "firefox.exe";

    /// A desk of open windows, and OBS's app capture doing what a window
    /// capture does: it has a picture a step after it is aimed at a window
    /// that is open, not minimised and gives one.
    struct Desk {
        chooser: Chooser,
        now: Duration,
        open: Vec<AppWindow>,
        /// Windows that give no picture, by exe.
        dark: HashSet<&'static str>,
        aimed: Option<u64>,
        pictured: bool,
        look: Option<Look>,
        wanted: Option<Wanted>,
        news: Vec<(Capture, Why)>,
        screen_was_shown: bool,
    }

    impl Desk {
        /// The notepad, the editor and the browser are open, the browser in
        /// front.
        fn new(chosen: &[&str]) -> Self {
            let window = |id: u64, exe: &str| AppWindow {
                id,
                pid: 10 + id as u32,
                exe: exe.into(),
                title: format!("A document - {exe}"),
                class: "Window".into(),
                minimised: false,
                in_front: exe == BROWSER,
            };
            let mut chooser = Chooser::new();
            chooser.choose_apps(&chosen.iter().map(|app| app.to_string()).collect::<Vec<_>>());
            Self {
                chooser,
                now: Duration::ZERO,
                open: vec![window(1, NOTEPAD), window(2, EDITOR), window(3, BROWSER)],
                dark: HashSet::new(),
                aimed: None,
                pictured: false,
                look: None,
                wanted: None,
                news: Vec::new(),
                screen_was_shown: false,
            }
        }

        fn front(&mut self, exe: &str) {
            for window in &mut self.open {
                window.in_front = window.exe == exe;
                window.minimised &= !window.in_front;
            }
        }

        fn step(&mut self) {
            let seen = Seen {
                open: self.open.clone(),
                app_pictured: self.pictured,
                look: self.look.take(),
                ..Seen::default()
            };
            let wanted = self.chooser.step(self.now, &seen);
            let aim = wanted.app.as_ref().map(|window| window.id);
            assert_eq!(wanted.game, None, "the game capture is used");
            assert!(
                !(self.pictured && aim == self.aimed && wanted.screen.is_some()),
                "the screen and the app are both recorded at {:?}",
                self.now
            );

            self.pictured = aim.is_some()
                && aim == self.aimed
                && self.open.iter().any(|window| {
                    Some(window.id) == aim
                        && !window.minimised
                        && !self.dark.contains(window.exe.as_str())
                });
            self.aimed = aim;
            if wanted.look {
                self.look = Some(Look::Lit);
            }
            if let Some(news) = wanted.news {
                self.news.push((news.capture, news.why));
            }
            self.screen_was_shown |= wanted.screen.is_some();
            self.wanted = Some(wanted);
            self.now += STEP;
        }

        fn run_for(&mut self, seconds: f32) {
            let until = self.now + secs(seconds);
            while self.now < until {
                self.step();
            }
        }

        /// What gives the picture now: the screen, an app's exe, or nothing.
        fn records(&self) -> String {
            let wanted = self.wanted.as_ref().unwrap();
            match (&wanted.screen, &wanted.app) {
                (Some(_), _) => "the screen".into(),
                (None, Some(app)) if self.pictured => app.exe.clone(),
                _ => "nothing".into(),
            }
        }
    }

    /// What happens on a desk, in order.
    enum Then {
        Front(&'static str),
        Close(&'static str),
        Minimise(&'static str),
        /// The app's window gives no picture from now on, or gives one again.
        Dark(&'static str),
        Lit(&'static str),
        Wait(f32),
    }

    #[test]
    fn the_chosen_app_in_front_is_recorded_or_else_the_last_one_recorded() {
        use Then::*;
        struct Case {
            name: &'static str,
            chosen: &'static [&'static str],
            then: &'static [Then],
            records: &'static str,
            why: Option<Why>,
        }
        let both = &[NOTEPAD, EDITOR];
        let cases = [
            Case {
                name: "the chosen app in front is recorded",
                chosen: both,
                then: &[Front(NOTEPAD), Wait(1.0)],
                records: NOTEPAD,
                why: Some(Why::AppInFront),
            },
            Case {
                name: "another chosen app in front takes over",
                chosen: both,
                then: &[Front(NOTEPAD), Wait(1.0), Front(EDITOR), Wait(1.0)],
                records: EDITOR,
                why: Some(Why::AppInFront),
            },
            Case {
                name: "an app that is not chosen in front changes nothing",
                chosen: both,
                then: &[Front(NOTEPAD), Wait(1.0), Front(BROWSER), Wait(30.0)],
                records: NOTEPAD,
                why: Some(Why::LastApp),
            },
            Case {
                name: "it is the last one recorded, not the first one chosen",
                chosen: both,
                then: &[
                    Front(NOTEPAD),
                    Wait(1.0),
                    Front(EDITOR),
                    Wait(1.0),
                    Front(BROWSER),
                    Wait(30.0),
                ],
                records: EDITOR,
                why: Some(Why::LastApp),
            },
            Case {
                name: "an exe is the same app in any case of letters",
                chosen: &["NOTEPAD.EXE"],
                then: &[Front(NOTEPAD), Wait(1.0)],
                records: NOTEPAD,
                why: Some(Why::AppInFront),
            },
            Case {
                name: "with no chosen app recorded yet there is no picture for two seconds",
                chosen: both,
                then: &[Wait(2.0)],
                records: "nothing",
                why: None,
            },
            Case {
                name: "and then the screen is recorded instead",
                chosen: both,
                then: &[Wait(2.25)],
                records: "the screen",
                why: Some(Why::NoApp),
            },
            Case {
                name: "the last one recorded was closed: nothing for two seconds",
                chosen: both,
                then: &[
                    Front(NOTEPAD),
                    Wait(1.0),
                    Front(BROWSER),
                    Wait(1.0),
                    Close(NOTEPAD),
                    Wait(2.0),
                ],
                records: "nothing",
                why: Some(Why::LastApp),
            },
            Case {
                name: "and then the screen, though another chosen app is open",
                chosen: both,
                then: &[
                    Front(NOTEPAD),
                    Wait(1.0),
                    Front(BROWSER),
                    Wait(1.0),
                    Close(NOTEPAD),
                    Wait(2.25),
                ],
                records: "the screen",
                why: Some(Why::NoApp),
            },
            Case {
                name: "a chosen app in front that gives no picture: nothing for two seconds",
                chosen: both,
                then: &[Dark(NOTEPAD), Front(NOTEPAD), Wait(2.0)],
                records: "nothing",
                why: None,
            },
            Case {
                name: "and then the screen",
                chosen: both,
                then: &[Dark(NOTEPAD), Front(NOTEPAD), Wait(2.25)],
                records: "the screen",
                why: Some(Why::AppNoPicture),
            },
            Case {
                name: "an app whose picture comes back takes it back from the screen",
                chosen: both,
                then: &[
                    Dark(NOTEPAD),
                    Front(NOTEPAD),
                    Wait(20.0),
                    Lit(NOTEPAD),
                    Wait(1.0),
                ],
                records: NOTEPAD,
                why: Some(Why::AppInFront),
            },
            Case {
                name: "the last one recorded was minimised",
                chosen: both,
                then: &[
                    Front(NOTEPAD),
                    Wait(1.0),
                    Front(BROWSER),
                    Minimise(NOTEPAD),
                    Wait(2.25),
                ],
                records: "the screen",
                why: Some(Why::AppMinimised),
            },
            Case {
                name: "a chosen app that comes in front takes the picture from the screen",
                chosen: both,
                then: &[Wait(10.0), Front(EDITOR), Wait(1.0)],
                records: EDITOR,
                why: Some(Why::AppInFront),
            },
            Case {
                name: "a chosen app is recorded the same when another one is closed",
                chosen: both,
                then: &[Front(NOTEPAD), Wait(1.0), Close(EDITOR), Wait(10.0)],
                records: NOTEPAD,
                why: Some(Why::AppInFront),
            },
        ];
        for case in cases {
            let mut desk = Desk::new(case.chosen);
            for then in case.then {
                match *then {
                    Front(exe) => desk.front(exe),
                    Close(exe) => desk.open.retain(|window| window.exe != exe),
                    Minimise(exe) => {
                        for window in desk.open.iter_mut().filter(|window| window.exe == exe) {
                            window.minimised = true;
                        }
                    }
                    Dark(exe) => {
                        desk.dark.insert(exe);
                    }
                    Lit(exe) => {
                        desk.dark.remove(exe);
                    }
                    Wait(seconds) => desk.run_for(seconds),
                }
            }

            assert_eq!(desk.records(), case.records, "{}", case.name);
            assert_eq!(
                desk.news.last().map(|news| news.1),
                case.why,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn going_from_one_chosen_app_to_another_never_shows_the_screen() {
        let mut desk = Desk::new(&[NOTEPAD, EDITOR]);
        for exe in [NOTEPAD, EDITOR, NOTEPAD, BROWSER, EDITOR] {
            desk.front(exe);
            desk.run_for(1.5);
        }

        assert!(!desk.screen_was_shown);
        assert_eq!(desk.records(), EDITOR);
    }

    #[test]
    fn the_app_capture_stays_aimed_while_the_screen_stands_in() {
        let mut desk = Desk::new(&[NOTEPAD]);
        desk.dark.insert(NOTEPAD);
        desk.front(NOTEPAD);

        desk.run_for(10.0);

        let wanted = desk.wanted.clone().unwrap();
        assert_eq!(wanted.screen, Some(ScreenMethod::Duplication));
        assert_eq!(wanted.app.map(|app| app.exe), Some(NOTEPAD.to_string()));
        assert_eq!(desk.news, [(Capture::Screen, Why::AppNoPicture)]);
    }

    #[test]
    fn of_two_windows_of_one_app_the_one_in_front_is_recorded() {
        let mut desk = Desk::new(&[NOTEPAD]);
        let second = AppWindow {
            id: 9,
            title: "Another document".into(),
            ..desk.open[0].clone()
        };
        desk.open.push(second);
        desk.front(NOTEPAD);
        desk.open[0].in_front = false;
        desk.run_for(1.0);
        assert_eq!(desk.aimed, Some(9));

        // Behind another app, it is still that window and not the first.
        desk.open[3].in_front = false;
        desk.open[2].in_front = true;
        desk.run_for(5.0);

        assert_eq!(desk.aimed, Some(9));
        assert_eq!(desk.records(), NOTEPAD);
    }

    #[test]
    fn at_most_five_apps_are_chosen() {
        let apps = ["a.exe", "b.exe", "c.exe", "d.exe", "e.exe", BROWSER];
        let mut desk = Desk::new(&apps);

        // The sixth is in front and is not recorded.
        desk.run_for(5.0);

        assert_eq!(desk.records(), "the screen");
        assert_eq!(desk.news, [(Capture::Screen, Why::NoApp)]);
    }

    #[test]
    fn a_followed_game_is_not_captured_from_inside_while_apps_are_chosen() {
        let mut chooser = Chooser::new();
        chooser.follow(Some(FollowedGame {
            process: GAME.into(),
            sure: true,
        }));
        chooser.choose_apps(&[NOTEPAD.to_string()]);
        // The window in front need not even be looked up.
        assert!(!chooser.is_following());

        let mut news = Vec::new();
        for step in 0..120 {
            let seen = Seen {
                front: Some(game_window(100)),
                ..Seen::default()
            };
            let wanted = chooser.step(STEP * step, &seen);
            assert_eq!(wanted.game, None);
            news.extend(wanted.news.map(|news| (news.capture, news.why)));
        }

        assert_eq!(news, [(Capture::Screen, Why::NoApp)]);
    }

    #[test]
    fn with_no_app_chosen_everything_is_as_in_full_screen() {
        let mut pc = Pc::new(true);
        pc.chooser.choose_apps(&[]);
        assert!(!pc.chooser.has_apps());

        pc.run_until(5.0);

        assert_eq!(
            pc.news,
            [
                (Capture::Screen, Why::NotInFront),
                (Capture::Screen, Why::Attaching),
                (Capture::Game, Why::Hooked),
            ]
        );
    }

    #[test]
    fn taking_the_chosen_apps_away_goes_back_to_full_screen() {
        let mut desk = Desk::new(&[NOTEPAD]);
        desk.front(NOTEPAD);
        desk.run_for(5.0);
        assert_eq!(desk.records(), NOTEPAD);

        desk.chooser.choose_apps(&[]);
        desk.step();

        let wanted = desk.wanted.clone().unwrap();
        assert_eq!(wanted.app, None);
        assert_eq!(wanted.screen, Some(ScreenMethod::Duplication));
        assert_eq!(desk.news.last(), Some(&(Capture::Screen, Why::NoGame)));
    }

    #[test]
    fn choosing_one_more_app_does_not_disturb_the_one_recorded() {
        let mut desk = Desk::new(&[NOTEPAD]);
        desk.front(NOTEPAD);
        desk.run_for(5.0);
        desk.front(BROWSER);
        desk.run_for(5.0);

        desk.chooser
            .choose_apps(&[NOTEPAD.to_string(), EDITOR.to_string()]);
        desk.run_for(5.0);

        assert_eq!(desk.records(), NOTEPAD);
        assert!(!desk.screen_was_shown);
    }

    #[test]
    fn the_reason_names_the_app_it_is_about() {
        let notepad = Desk::new(&[]).open.remove(0);

        assert_eq!(
            reason(Why::AppNoPicture, Some(&notepad)),
            "the chosen app gave no picture for two seconds (notepad.exe)"
        );
        assert_eq!(
            reason(Why::NoApp, Some(&notepad)),
            "no chosen app is in front and the last one recorded is not open"
        );
        assert_eq!(reason(Why::NoGame, None), "no game is followed");
    }
}
