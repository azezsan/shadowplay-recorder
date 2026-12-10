//! The rules for recording sound: which capture feeds which sound row,
//! which sound track each lands on, and what happens while an app's sound
//! cannot be captured. Nothing here touches OBS or Windows; the engine
//! tells a [`Mixer`] what the PC is doing and builds what its [`Plan`] asks
//! for.
//!
//! The rules:
//! - Sound is captured app by app, so each sound is recorded once. Every
//!   app that plays sound goes to exactly one sound row: a row added for
//!   that app, else the Game row if it is the game, else the Voice chat row
//!   if it is a known voice chat app, else Other sounds.
//! - The PC is looked at every [`LOOK_EVERY`], and the apps are assigned
//!   again from what is found.
//! - Track 1 is the full mix: every capture goes to it. A row among the
//!   first five also has a track of its own, and its captures go there too.
//! - An app whose sound cannot be captured is tried again after
//!   [`FIRST_RETRY`], then after twice as long each time, up to
//!   [`LONGEST_RETRY`].
//! - While any app is waiting for such a retry, all-PC sound stands in:
//!   the full mix is everything the PC plays, taken in one piece, and the
//!   app captures that do work feed only their own tracks, so the mix still
//!   holds each sound once.
//! - All-PC sound never stands in while a row of PC sound is muted: it
//!   would carry the muted sound into the recording. The app that cannot be
//!   captured is then missing until its retry works.
//! - Every capture has a limiter except the microphone row's. The
//!   microphone row has its background noise removed when asked.
//! - The microphone row records the default microphone, or a real one in
//!   its place when the default is a Bluetooth hands-free device
//!   (`recorder_core::sound::microphone`). A device row for that same
//!   microphone records nothing: the microphone row has it.
//! - The app's own sounds are never recorded.

use std::collections::HashMap;
use std::time::Duration;

use recorder_core::sound::{OWN_TRACKS, SoundDevice, SoundSettings, SoundSource, microphone};

/// How often the PC is looked at and the apps assigned to rows again.
pub const LOOK_EVERY: Duration = Duration::from_secs(2);
/// The wait before an app capture that failed is tried again the first
/// time. Each further wait is twice the one before.
pub const FIRST_RETRY: Duration = Duration::from_secs(2);
/// The longest wait between two tries.
pub const LONGEST_RETRY: Duration = Duration::from_secs(60);
/// Where the limiter holds a capture, in decibels below full scale.
pub const LIMIT_AT_DB: f64 = -1.0;
/// The most apps captured at once. An app past that counts as one that
/// cannot be captured.
pub const MOST_APPS: usize = 16;
/// The name the engine gives the device Windows records from by default.
pub const DEFAULT_DEVICE: &str = "default";

/// OBS's number for finding an app's window by its executable name.
pub const MATCH_BY_EXE: i64 = 2;

/// How OBS's app sound capture is told which app: a window given as
/// `title:class:executable`. With [`MATCH_BY_EXE`] the title and the class
/// may be anything, so they are left empty. OBS writes `#` and `:` inside a
/// part as `#22` and `#3A`.
pub fn window_of(exe: &str) -> String {
    format!("::{}", exe.replace('#', "#22").replace(':', "#3A"))
}

/// The mix every capture goes to: track 1.
const FULL_MIX: u8 = 1;

/// The voice chat apps the Voice chat row records, by executable name.
pub const VOICE_CHAT_APPS: [&str; 14] = [
    "discord.exe",
    "discordcanary.exe",
    "discordptb.exe",
    "element.exe",
    "guilded.exe",
    "ms-teams.exe",
    "mumble.exe",
    "skype.exe",
    "slack.exe",
    "teams.exe",
    "teamspeak.exe",
    "telegram.exe",
    "ts3client_win64.exe",
    "zoom.exe",
];

/// What the PC is doing, as far as sound goes. Executable names are
/// compared without regard to case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pc {
    /// The apps that are playing sound, or have been lately.
    pub playing: Vec<String>,
    /// The apps that have a window the engine can find. It finds an app's
    /// sound through its window.
    pub windows: Vec<String>,
    /// The recording devices Windows lists.
    pub microphones: Vec<SoundDevice>,
    /// Whether the engine can capture one app's sound at all. Windows
    /// older than Windows 10 2004 cannot.
    pub app_capture: bool,
}

/// What one capture takes its sound from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum What {
    /// Everything the PC plays, in one piece.
    AllPc,
    /// One app, by executable name in lower case.
    App(String),
    /// A recording device by Windows's id, or [`DEFAULT_DEVICE`].
    Input(String),
}

/// One capture the engine should be running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub what: What,
    /// For the engine's log and its own lists.
    pub name: String,
    /// The mixes the capture goes to, a bit each: bit 0 is the full mix
    /// (track 1), bit 1 is track 2, and so on.
    pub mixes: u8,
    /// In percent; 100 is the sound as it is.
    pub level: u16,
    pub muted: bool,
    pub limiter: bool,
    pub remove_noise: bool,
}

/// Everything the engine should be capturing now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub sources: Vec<Wanted>,
    /// Whether all-PC sound stands in for an app that cannot be captured.
    pub standing_in: bool,
    /// The apps that play sound and are not captured now.
    pub missing: Vec<String>,
}

/// An app whose capture did not work.
#[derive(Debug, Clone, Copy)]
struct Failure {
    /// How many times it failed in a row.
    tries: u32,
    retry_at: Duration,
    /// The retry is under way: the app is in the plan again, and stays
    /// there unless the engine says it failed once more.
    trying: bool,
}

impl Failure {
    fn again(&mut self, now: Duration) {
        self.tries += 1;
        self.retry_at = now + wait_before_try(self.tries);
        self.trying = false;
    }
}

/// The wait after an app capture failed for the `failures`th time in a row.
pub fn wait_before_try(failures: u32) -> Duration {
    let doubled = FIRST_RETRY.saturating_mul(1 << failures.saturating_sub(1).min(16));
    doubled.min(LONGEST_RETRY)
}

/// Holds the sound rows, what the PC was last seen doing and which app
/// captures are failing, and says what to capture.
pub struct Mixer {
    settings: SoundSettings,
    /// The game's executable name, in lower case.
    game: Option<String>,
    /// This app's processes, which are never recorded.
    own: Vec<String>,
    pc: Pc,
    looked_at: Option<Duration>,
    failures: HashMap<String, Failure>,
}

impl Mixer {
    /// `own` names the app's own executables, whose sounds are left out.
    pub fn new(own: &[&str]) -> Self {
        Self {
            settings: SoundSettings::default(),
            game: None,
            own: own.iter().map(|exe| exe.to_lowercase()).collect(),
            pc: Pc::default(),
            looked_at: None,
            failures: HashMap::new(),
        }
    }

    /// The sound rows as last set.
    pub fn settings(&self) -> &SoundSettings {
        &self.settings
    }

    /// Takes new sound rows and the game they are for into use. The next
    /// [`Mixer::plan`] already follows them.
    pub fn set(&mut self, settings: SoundSettings, game: Option<&str>) {
        self.settings = settings.normalized();
        self.game = game.map(str::to_lowercase);
    }

    /// Whether it is time to look at the PC again.
    pub fn look_due(&self, now: Duration) -> bool {
        self.looked_at
            .is_none_or(|at| now.saturating_sub(at) >= LOOK_EVERY)
    }

    /// Takes in what the PC is doing at `now`, and works out which failed
    /// captures are due another try.
    pub fn look(&mut self, pc: Pc, now: Duration) {
        let lower = |names: Vec<String>| names.into_iter().map(|n| n.to_lowercase()).collect();
        self.pc = Pc {
            playing: lower(pc.playing),
            windows: lower(pc.windows),
            ..pc
        };
        self.looked_at = Some(now);

        // A retry the engine did not complain about worked.
        self.failures.retain(|_, failure| !failure.trying);
        let wanted = self.wanted_apps();
        self.failures.retain(|app, _| wanted.contains(app));
        for app in wanted {
            let can = self.can_capture(&app);
            match self.failures.get_mut(&app) {
                None if can => {}
                None => {
                    let mut failure = Failure {
                        tries: 0,
                        retry_at: now,
                        trying: false,
                    };
                    failure.again(now);
                    self.failures.insert(app, failure);
                }
                Some(failure) if now < failure.retry_at => {}
                Some(failure) if can => failure.trying = true,
                Some(failure) => failure.again(now),
            }
        }
    }

    /// The engine could not capture `app`, although the plan asked for it.
    pub fn failed(&mut self, app: &str, now: Duration) {
        self.failures
            .entry(app.to_lowercase())
            .or_insert(Failure {
                tries: 0,
                retry_at: now,
                trying: false,
            })
            .again(now);
    }

    /// When `app`'s capture is tried again, if it is waiting for that.
    pub fn retry_at(&self, app: &str) -> Option<Duration> {
        let failure = self.failures.get(&app.to_lowercase())?;
        (!failure.trying).then_some(failure.retry_at)
    }

    /// What to capture, from the rows and the last look at the PC.
    pub fn plan(&self) -> Plan {
        let mut captured = Vec::new();
        let mut missing = Vec::new();
        for app in self.wanted_apps() {
            let failing = self.failures.get(&app).is_some_and(|f| !f.trying);
            if failing || captured.len() >= MOST_APPS {
                missing.push(app);
            } else {
                captured.push(app);
            }
        }
        let rows = &self.settings.rows;
        let pc_sound_muted = rows.iter().any(|r| r.muted && r.source.is_pc_sound());
        let standing_in = !missing.is_empty() && !pc_sound_muted;

        let the_microphone = microphone(&self.pc.microphones);
        let mut sources = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let own: u8 = if index < OWN_TRACKS {
                1 << (index + 1)
            } else {
                0
            };
            let input = |device: String, is_microphone: bool| Wanted {
                what: What::Input(device),
                name: row.name.clone(),
                mixes: FULL_MIX | own,
                level: row.level,
                muted: row.muted,
                limiter: !is_microphone,
                remove_noise: is_microphone && self.settings.remove_microphone_noise,
            };
            match &row.source {
                SoundSource::Microphone => {
                    let device = match the_microphone {
                        Some(device) if !device.is_default => device.id.clone(),
                        _ => DEFAULT_DEVICE.to_string(),
                    };
                    sources.push(input(device, true));
                }
                SoundSource::Device { id } => {
                    if the_microphone.is_none_or(|device| device.id != *id) {
                        sources.push(input(id.clone(), false));
                    }
                }
                _ => {
                    // While all-PC sound is the mix, an app capture would
                    // put its sound there a second time.
                    let mixes = if standing_in { own } else { FULL_MIX | own };
                    let apps = captured
                        .iter()
                        .filter(|app| self.row_of(app) == Some(index));
                    for app in apps.filter(|_| mixes != 0) {
                        sources.push(Wanted {
                            what: What::App(app.clone()),
                            name: format!("{}: {app}", row.name),
                            mixes,
                            level: row.level,
                            muted: row.muted,
                            limiter: true,
                            remove_noise: false,
                        });
                    }
                }
            }
        }
        if standing_in {
            sources.push(Wanted {
                what: What::AllPc,
                name: "All PC sound".into(),
                mixes: FULL_MIX,
                level: 100,
                muted: false,
                limiter: true,
                remove_noise: false,
            });
        }
        Plan {
            sources,
            standing_in,
            missing,
        }
    }

    /// The apps whose sound should be captured, each once: those playing
    /// sound, and the game and the added apps as soon as they have a
    /// window, so their capture is running before their first sound.
    fn wanted_apps(&self) -> Vec<String> {
        let named = self
            .settings
            .rows
            .iter()
            .filter_map(|row| match &row.source {
                SoundSource::App { exe } => Some(exe.to_lowercase()),
                _ => None,
            });
        let open = named
            .chain(self.game.clone())
            .filter(|app| self.pc.windows.contains(app));
        let mut wanted: Vec<String> = Vec::new();
        for app in open.chain(self.pc.playing.iter().cloned()) {
            if !wanted.contains(&app) && !self.own.contains(&app) {
                wanted.push(app);
            }
        }
        wanted
    }

    fn can_capture(&self, app: &str) -> bool {
        self.pc.app_capture && self.pc.windows.iter().any(|open| open == app)
    }

    /// The index of the row that records `app`.
    fn row_of(&self, app: &str) -> Option<usize> {
        let rows = &self.settings.rows;
        let row =
            |wanted: &dyn Fn(&SoundSource) -> bool| rows.iter().position(|r| wanted(&r.source));
        let own = row(&|s| matches!(s, SoundSource::App { exe } if exe.eq_ignore_ascii_case(app)));
        own.or_else(|| {
            if self.game.as_deref() == Some(app) {
                row(&|s| *s == SoundSource::Game)
            } else if VOICE_CHAT_APPS.contains(&app) {
                row(&|s| *s == SoundSource::VoiceChat)
            } else {
                row(&|s| *s == SoundSource::Other)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = "deadlock.exe";
    const DISCORD: &str = "discord.exe";
    const CHROME: &str = "chrome.exe";
    const SPOTIFY: &str = "spotify.exe";

    const MIC: u8 = 0b10;
    const GAME_TRACK: u8 = 0b100;
    const VOICE_TRACK: u8 = 0b1000;
    const OTHER_TRACK: u8 = 0b1_0000;
    const FIFTH_TRACK: u8 = 0b10_0000;

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    /// A PC where `apps` play sound and each has a window.
    fn pc(apps: &[&str]) -> Pc {
        Pc {
            playing: names(apps),
            windows: names(apps),
            microphones: Vec::new(),
            app_capture: true,
        }
    }

    /// A mixer for the default rows and the game, after one look at `pc`.
    fn mixer(pc: Pc) -> Mixer {
        let mut mixer = Mixer::new(&["recorder-app.exe", "recorder-process.exe"]);
        mixer.set(SoundSettings::default(), Some(GAME));
        mixer.look(pc, secs(0));
        mixer
    }

    /// Each capture as "what → mixes", in plan order.
    fn routes(plan: &Plan) -> Vec<(String, u8)> {
        plan.sources
            .iter()
            .map(|source| {
                let what = match &source.what {
                    What::AllPc => "all pc".to_string(),
                    What::App(app) => app.clone(),
                    What::Input(device) => format!("input {device}"),
                };
                (what, source.mixes)
            })
            .collect()
    }

    fn route(what: &str, mixes: u8) -> (String, u8) {
        (what.to_string(), mixes)
    }

    fn source<'a>(plan: &'a Plan, what: &What) -> &'a Wanted {
        plan.sources
            .iter()
            .find(|source| source.what == *what)
            .unwrap_or_else(|| panic!("{what:?} is not in the plan"))
    }

    fn app(exe: &str) -> What {
        What::App(exe.into())
    }

    #[test]
    fn each_app_goes_to_one_row_and_to_that_row_s_track_and_the_full_mix() {
        let mixer = mixer(pc(&[GAME, DISCORD, CHROME, SPOTIFY]));

        let plan = mixer.plan();

        assert_eq!(
            routes(&plan),
            [
                route("input default", FULL_MIX | MIC),
                route(GAME, FULL_MIX | GAME_TRACK),
                route(DISCORD, FULL_MIX | VOICE_TRACK),
                route(CHROME, FULL_MIX | OTHER_TRACK),
                route(SPOTIFY, FULL_MIX | OTHER_TRACK),
            ]
        );
        assert!(!plan.standing_in);
        assert!(plan.missing.is_empty());
    }

    #[test]
    fn which_row_an_app_goes_to() {
        // (the app, the rows added for apps, the track it lands on)
        let cases: [(&str, &[&str], u8); 7] = [
            (GAME, &[], GAME_TRACK),
            (DISCORD, &[], VOICE_TRACK),
            ("ts3client_win64.exe", &[], VOICE_TRACK),
            (SPOTIFY, &[], OTHER_TRACK),
            (SPOTIFY, &[SPOTIFY], FIFTH_TRACK),
            // A row added for an app wins over the row it would go to.
            (DISCORD, &[DISCORD], FIFTH_TRACK),
            (GAME, &[GAME], FIFTH_TRACK),
        ];
        for (playing, added, track) in cases {
            let mut settings = SoundSettings::default();
            for exe in added {
                settings.add_app(exe);
            }
            let mut mixer = mixer(pc(&[playing]));
            mixer.set(settings, Some(GAME));

            let plan = mixer.plan();

            assert_eq!(
                source(&plan, &app(playing)).mixes,
                FULL_MIX | track,
                "{playing} with rows for {added:?}"
            );
            let captures = plan.sources.iter().filter(|s| s.what == app(playing));
            assert_eq!(captures.count(), 1, "{playing} is captured once");
        }
    }

    #[test]
    fn an_app_is_matched_whatever_the_case_of_its_name() {
        let mut mixer = Mixer::new(&[]);
        mixer.set(SoundSettings::default(), Some("Deadlock.exe"));
        mixer.look(pc(&["DEADLOCK.EXE", "Discord.exe"]), secs(0));

        let plan = mixer.plan();

        assert_eq!(source(&plan, &app(GAME)).mixes, FULL_MIX | GAME_TRACK);
        assert_eq!(source(&plan, &app(DISCORD)).mixes, FULL_MIX | VOICE_TRACK);
    }

    #[test]
    fn a_row_past_the_fifth_is_in_the_full_mix_only() {
        let mut settings = SoundSettings::default();
        settings.add_app(SPOTIFY);
        settings.add_app(CHROME);
        let mut mixer = mixer(pc(&[SPOTIFY, CHROME]));
        mixer.set(settings, Some(GAME));

        let plan = mixer.plan();

        assert_eq!(source(&plan, &app(SPOTIFY)).mixes, FULL_MIX | FIFTH_TRACK);
        assert_eq!(source(&plan, &app(CHROME)).mixes, FULL_MIX);
    }

    #[test]
    fn a_row_s_level_and_mute_are_those_of_its_captures() {
        let mut settings = SoundSettings::default();
        settings.rows[1].level = 150;
        settings.rows[2].muted = true;
        settings.rows[0].level = 0;
        let mut mixer = mixer(pc(&[GAME, DISCORD, CHROME]));
        mixer.set(settings, Some(GAME));

        let plan = mixer.plan();

        let levels = |what: &What| {
            let source = source(&plan, what);
            (source.level, source.muted)
        };
        assert_eq!(levels(&app(GAME)), (150, false));
        assert_eq!(levels(&app(DISCORD)), (100, true));
        assert_eq!(levels(&app(CHROME)), (100, false));
        assert_eq!(levels(&What::Input("default".into())), (0, false));
    }

    #[test]
    fn a_change_of_rows_shows_in_the_plan_without_another_look() {
        let mut mixer = mixer(pc(&[GAME]));
        assert!(!mixer.look_due(secs(1)));
        let mut settings = SoundSettings::default();
        settings.rows[1].muted = true;

        mixer.set(settings, Some(GAME));

        assert!(source(&mixer.plan(), &app(GAME)).muted);
    }

    #[test]
    fn the_limiter_is_on_every_capture_but_the_microphone_row_s() {
        let mut settings = SoundSettings::default();
        settings
            .rows
            .push(recorder_core::sound::SoundRow::new(SoundSource::Device {
                id: "{line-in}".into(),
            }));
        let mut mixer = mixer(Pc {
            // Chrome cannot be captured, so all-PC sound is in the plan too.
            windows: names(&[GAME]),
            ..pc(&[GAME, CHROME])
        });
        mixer.set(settings, Some(GAME));

        let plan = mixer.plan();

        let limited: Vec<_> = plan.sources.iter().map(|s| (&s.what, s.limiter)).collect();
        assert_eq!(
            limited,
            [
                (&What::Input("default".into()), false),
                (&app(GAME), true),
                (&What::Input("{line-in}".into()), true),
                (&What::AllPc, true),
            ]
        );
    }

    #[test]
    fn the_noise_switch_is_for_the_microphone_row_only() {
        let mut settings = SoundSettings {
            remove_microphone_noise: true,
            ..SoundSettings::default()
        };
        settings
            .rows
            .push(recorder_core::sound::SoundRow::new(SoundSource::Device {
                id: "{line-in}".into(),
            }));
        let mut mixer = mixer(pc(&[GAME]));
        mixer.set(settings, Some(GAME));

        let plan = mixer.plan();

        let cleaned: Vec<_> = plan
            .sources
            .iter()
            .filter(|s| s.remove_noise)
            .map(|s| &s.what)
            .collect();
        assert_eq!(cleaned, [&What::Input("default".into())]);
    }

    #[test]
    fn the_game_and_added_apps_are_captured_as_soon_as_they_have_a_window() {
        let mut settings = SoundSettings::default();
        settings.add_app(SPOTIFY);
        let mut mixer = Mixer::new(&[]);
        mixer.set(settings, Some(GAME));
        // Nothing plays yet. Chrome has a window too, and is nobody's row.
        mixer.look(
            Pc {
                playing: Vec::new(),
                windows: names(&[GAME, SPOTIFY, CHROME]),
                microphones: Vec::new(),
                app_capture: true,
            },
            secs(0),
        );

        let plan = mixer.plan();

        assert_eq!(
            routes(&plan)[1..],
            [
                route(GAME, FULL_MIX | GAME_TRACK),
                route(SPOTIFY, FULL_MIX | FIFTH_TRACK),
            ]
        );
        assert!(!plan.standing_in);
    }

    #[test]
    fn the_app_s_own_sounds_are_not_recorded() {
        let mixer = mixer(pc(&["Recorder-App.exe", "recorder-process.exe", CHROME]));

        let plan = mixer.plan();

        assert_eq!(routes(&plan)[1..], [route(CHROME, FULL_MIX | OTHER_TRACK)]);
        assert!(plan.missing.is_empty());
    }

    #[test]
    fn all_pc_sound_stands_in_while_an_app_cannot_be_captured() {
        // Discord plays sound from the tray: it has no window to find.
        let mixer = mixer(Pc {
            windows: names(&[GAME, CHROME]),
            ..pc(&[GAME, DISCORD, CHROME])
        });

        let plan = mixer.plan();

        assert!(plan.standing_in);
        assert_eq!(plan.missing, [DISCORD]);
        // The mix is all-PC sound and the microphone, each sound once. The
        // apps that can be captured keep their own tracks.
        assert_eq!(
            routes(&plan),
            [
                route("input default", FULL_MIX | MIC),
                route(GAME, GAME_TRACK),
                route(CHROME, OTHER_TRACK),
                route("all pc", FULL_MIX),
            ]
        );
    }

    #[test]
    fn while_standing_in_a_capture_with_no_track_of_its_own_is_not_run() {
        let mut settings = SoundSettings::default();
        settings.add_app(SPOTIFY);
        settings.add_app(CHROME);
        let mut mixer = mixer(Pc {
            windows: names(&[SPOTIFY, CHROME]),
            ..pc(&[SPOTIFY, CHROME, DISCORD])
        });
        mixer.set(settings, Some(GAME));

        let plan = mixer.plan();

        assert_eq!(
            routes(&plan)[1..],
            [route(SPOTIFY, FIFTH_TRACK), route("all pc", FULL_MIX)]
        );
    }

    #[test]
    fn all_pc_sound_never_stands_in_while_a_row_of_pc_sound_is_muted() {
        // (the index of the muted row, whether all-PC sound may stand in)
        let cases = [
            (1, false), // Game
            (2, false), // Voice chat, the row of the app that fails
            (3, false), // Other sounds
            (0, true),  // The microphone is not PC sound.
        ];
        for (muted, stands_in) in cases {
            let mut settings = SoundSettings::default();
            settings.rows[muted].muted = true;
            let mut mixer = mixer(Pc {
                windows: names(&[GAME]),
                ..pc(&[GAME, DISCORD])
            });
            mixer.set(settings, Some(GAME));

            let plan = mixer.plan();

            assert_eq!(plan.standing_in, stands_in, "row {muted} muted");
            assert_eq!(plan.missing, [DISCORD]);
            let all_pc = plan.sources.iter().any(|s| s.what == What::AllPc);
            assert_eq!(all_pc, stands_in, "row {muted} muted");
            if !stands_in {
                // What can be captured is in the mix as usual.
                assert_eq!(source(&plan, &app(GAME)).mixes, FULL_MIX | GAME_TRACK);
            }
        }
    }

    #[test]
    fn unmuting_lets_all_pc_sound_stand_in_at_once() {
        let mut settings = SoundSettings::default();
        settings.rows[1].muted = true;
        let mut mixer = mixer(Pc {
            windows: names(&[GAME]),
            ..pc(&[GAME, DISCORD])
        });
        mixer.set(settings, Some(GAME));
        assert!(!mixer.plan().standing_in);

        mixer.set(SoundSettings::default(), Some(GAME));

        assert!(mixer.plan().standing_in);
    }

    #[test]
    fn a_pc_that_cannot_capture_apps_records_all_pc_sound() {
        let mixer = mixer(Pc {
            app_capture: false,
            ..pc(&[GAME, DISCORD])
        });

        let plan = mixer.plan();

        assert_eq!(
            routes(&plan),
            [
                route("input default", FULL_MIX | MIC),
                route("all pc", FULL_MIX)
            ]
        );
    }

    #[test]
    fn the_waits_between_tries_double_from_two_seconds_to_a_minute() {
        let waits: Vec<u64> = (1..=8).map(|n| wait_before_try(n).as_secs()).collect();

        assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(wait_before_try(u32::MAX), LONGEST_RETRY);
    }

    #[test]
    fn a_capture_that_keeps_failing_is_tried_at_longer_and_longer_waits() {
        let no_window = || Pc {
            windows: Vec::new(),
            ..pc(&[DISCORD])
        };
        let mut mixer = mixer(no_window());
        let mut tried_at = Vec::new();
        let mut due = mixer.retry_at(DISCORD).unwrap();

        // A look every two seconds, for five minutes.
        for now in (2..300).step_by(2).map(secs) {
            mixer.look(no_window(), now);
            let next = mixer.retry_at(DISCORD).unwrap();
            if next != due {
                tried_at.push(now.as_secs());
                due = next;
            }
            assert!(mixer.plan().standing_in, "at {now:?}");
        }

        // 2 s after the first failure, then 4, 8, 16, 32 and every 60.
        assert_eq!(tried_at, [2, 6, 14, 30, 62, 122, 182, 242]);
    }

    #[test]
    fn a_window_that_turns_up_is_used_at_the_next_try_not_before() {
        let mut mixer = mixer(Pc {
            windows: Vec::new(),
            ..pc(&[DISCORD])
        });
        mixer.look(
            Pc {
                windows: Vec::new(),
                ..pc(&[DISCORD])
            },
            secs(2),
        );
        assert_eq!(mixer.retry_at(DISCORD), Some(secs(6)));

        // The window is there at 4 s; the try is due at 6 s.
        mixer.look(pc(&[DISCORD]), secs(4));
        assert!(mixer.plan().standing_in);

        mixer.look(pc(&[DISCORD]), secs(6));
        let plan = mixer.plan();

        assert!(!plan.standing_in);
        assert_eq!(source(&plan, &app(DISCORD)).mixes, FULL_MIX | VOICE_TRACK);
    }

    #[test]
    fn a_capture_the_engine_refuses_is_retried_like_any_other() {
        let mut mixer = mixer(pc(&[DISCORD]));
        assert!(!mixer.plan().standing_in);

        mixer.failed(DISCORD, secs(0));

        assert!(mixer.plan().standing_in);
        assert_eq!(mixer.retry_at(DISCORD), Some(secs(2)));

        // The retry is refused too: the wait doubles.
        mixer.look(pc(&[DISCORD]), secs(2));
        assert!(!mixer.plan().standing_in, "it is being tried");
        mixer.failed(DISCORD, secs(2));

        assert!(mixer.plan().standing_in);
        assert_eq!(mixer.retry_at(DISCORD), Some(secs(6)));
    }

    #[test]
    fn a_retry_that_works_starts_the_waits_over() {
        let mut mixer = mixer(pc(&[DISCORD]));
        mixer.failed(DISCORD, secs(0));
        mixer.look(pc(&[DISCORD]), secs(2));
        mixer.failed(DISCORD, secs(2));
        mixer.look(pc(&[DISCORD]), secs(6));
        // Nothing was refused between the looks at 6 s and 8 s.
        mixer.look(pc(&[DISCORD]), secs(8));
        assert_eq!(mixer.retry_at(DISCORD), None);

        mixer.failed(DISCORD, secs(20));

        assert_eq!(mixer.retry_at(DISCORD), Some(secs(22)));
    }

    #[test]
    fn an_app_that_went_quiet_is_no_longer_waited_for() {
        let mut mixer = mixer(Pc {
            windows: Vec::new(),
            ..pc(&[DISCORD])
        });
        assert!(mixer.plan().standing_in);

        mixer.look(pc(&[]), secs(2));

        let plan = mixer.plan();
        assert!(!plan.standing_in);
        assert_eq!(routes(&plan), [route("input default", FULL_MIX | MIC)]);
        assert_eq!(mixer.retry_at(DISCORD), None);
    }

    #[test]
    fn apps_past_the_most_captured_at_once_count_as_missing() {
        let apps: Vec<String> = (0..MOST_APPS + 2).map(|n| format!("app{n}.exe")).collect();
        let apps: Vec<&str> = apps.iter().map(String::as_str).collect();
        let mixer = mixer(pc(&apps));

        let plan = mixer.plan();

        assert_eq!(plan.missing, ["app16.exe", "app17.exe"]);
        assert!(plan.standing_in);
        let captured = plan
            .sources
            .iter()
            .filter(|s| matches!(s.what, What::App(_)));
        assert_eq!(captured.count(), MOST_APPS);
    }

    #[test]
    fn an_app_is_named_to_obs_by_its_executable_alone() {
        assert_eq!(window_of("discord.exe"), "::discord.exe");
        assert_eq!(window_of("a#b:c.exe"), "::a#22b#3Ac.exe");
    }

    #[test]
    fn the_pc_is_looked_at_every_two_seconds() {
        let mut mixer = Mixer::new(&[]);
        assert!(mixer.look_due(secs(0)), "never looked");

        mixer.look(pc(&[]), secs(10));

        assert!(!mixer.look_due(secs(11)));
        assert!(mixer.look_due(secs(12)));
    }

    fn device(id: &str, is_default: bool, enumerator: &str) -> SoundDevice {
        SoundDevice {
            id: id.into(),
            name: id.into(),
            is_default,
            enumerator: enumerator.into(),
        }
    }

    #[test]
    fn the_microphone_row_follows_windows_s_default_device() {
        let mixer = mixer(Pc {
            microphones: vec![
                device("{webcam}", false, "USB"),
                device("{yeti}", true, "USB"),
            ],
            ..pc(&[])
        });

        assert_eq!(
            routes(&mixer.plan()),
            [route("input default", FULL_MIX | MIC)]
        );
    }

    #[test]
    fn a_hands_free_default_microphone_is_swapped_for_a_real_one() {
        let mixer = mixer(Pc {
            microphones: vec![
                device("{headset}", true, "BTHHFENUM"),
                device("{yeti}", false, "USB"),
            ],
            ..pc(&[])
        });

        assert_eq!(
            routes(&mixer.plan()),
            [route("input {yeti}", FULL_MIX | MIC)]
        );
    }

    #[test]
    fn a_device_row_for_the_microphone_itself_records_nothing_more() {
        let mut settings = SoundSettings::default();
        for id in ["{yeti}", "{line-in}"] {
            settings
                .rows
                .push(recorder_core::sound::SoundRow::new(SoundSource::Device {
                    id: id.into(),
                }));
        }
        let mut mixer = mixer(Pc {
            microphones: vec![
                device("{yeti}", true, "USB"),
                device("{line-in}", false, "USB"),
            ],
            ..pc(&[])
        });
        mixer.set(settings, None);

        assert_eq!(
            routes(&mixer.plan()),
            [
                route("input default", FULL_MIX | MIC),
                // The sixth row: the full mix only.
                route("input {line-in}", FULL_MIX),
            ]
        );
    }
}
