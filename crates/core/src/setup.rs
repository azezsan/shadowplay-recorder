//! The setup checklist: the things that must be true before a match can be
//! recorded, each with a state the UI can explain and fix. The console log
//! and the recordings folder are always checked; the recorder in use says
//! which other checks it needs (`Recorder::setup_checks`).
//!
//! There are two ways to read it. [`check`] gives the Tauri window a state
//! per check, which that window puts into words. [`checklist`] gives the new
//! window the checks already in words, so a check can be added here without
//! that window changing.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::built_in::Readiness;
use crate::detector::deadlock::{self, CONSOLE_LOG};
use crate::game::GameIdentity;
use crate::overlay::{Overlay, Probe};
use crate::recorder::RecorderCheck;
use crate::settings::Settings;
use crate::{overlay_setup, platform, steam};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum OverlayState {
    Ready,
    /// The NVIDIA App's overlay config file was not found.
    NvidiaAppMissing,
    /// The debug-port switch is not in the overlay config. Fixable by the
    /// app, with an administrator prompt.
    SwitchMissing,
    /// The switch is there but nothing listens: the NVIDIA App needs a full
    /// restart, or is not running.
    NotReachable,
    /// The port answers but the overlay page is not loaded yet.
    NoRecordPage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ConsoleLogState {
    Ready,
    /// The game was not found in any Steam library.
    GameNotFound,
    /// The game's launch options lack the console-log option.
    OptionMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum FolderState {
    Ready,
    NotSet,
    /// A folder is set but does not exist.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SetupReport {
    /// Null when the recorder in use does not need the overlay.
    pub overlay: Option<OverlayState>,
    pub console_log: ConsoleLogState,
    pub recordings_folder: FolderState,
}

impl SetupReport {
    pub fn is_ready(&self) -> bool {
        self.overlay
            .is_none_or(|overlay| overlay == OverlayState::Ready)
            && self.console_log == ConsoleLogState::Ready
            && self.recordings_folder == FolderState::Ready
    }
}

/// Checks the setup now. `recorder_checks` are the checks the recorder in
/// use needs.
pub fn check(
    settings: &Settings,
    game: &GameIdentity,
    recorder_checks: &[RecorderCheck],
) -> SetupReport {
    SetupReport {
        overlay: recorder_checks
            .contains(&RecorderCheck::Overlay)
            .then(overlay_state),
        console_log: console_log_state(settings, game, platform::steam_root().as_deref()),
        recordings_folder: folder_state(settings),
    }
}

/// One check of the setup checklist, in words for the state it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Names the check whatever state it is in.
    pub id: &'static str,
    pub ready: bool,
    /// What the check found.
    pub title: String,
    /// What to do about it. `None` when the check is ready.
    pub help: Option<String>,
    /// Numbered steps after `help`, for a fix that takes several clicks.
    pub steps: Vec<String>,
}

impl Check {
    fn ready(id: &'static str, title: String) -> Self {
        Self {
            id,
            ready: true,
            title,
            help: None,
            steps: Vec::new(),
        }
    }

    fn missing(id: &'static str, title: String, help: String) -> Self {
        Self {
            id,
            ready: false,
            title,
            help: Some(help),
            steps: Vec::new(),
        }
    }
}

/// The [`Check::id`] of the console-log check.
pub const CONSOLE_LOG_CHECK: &str = "console-log";
/// The [`Check::id`] of the recordings-folder check.
pub const RECORDINGS_FOLDER_CHECK: &str = "recordings-folder";
/// The [`Check::id`] of the built-in recorder's check.
pub const RECORDER_CHECK: &str = "recorder";

/// The folder suggested for recordings, inside the user's Videos folder.
const SUGGESTED_FOLDER: &str = "Recordings";

/// Checks the setup now and puts each check into words. `recorder_checks`
/// are the checks the recorder in use needs, `recorder` is how ready the
/// built-in recorder is when that is the recorder, and `videos` is the
/// user's Videos folder, where a recordings folder is suggested.
pub fn checklist(
    settings: &Settings,
    game: &GameIdentity,
    recorder_checks: &[RecorderCheck],
    recorder: &Readiness,
    videos: Option<&Path>,
) -> Vec<Check> {
    let steam_root = platform::steam_root();
    checklist_from(
        settings,
        game,
        recorder_checks,
        recorder,
        steam_root.as_deref(),
        videos,
    )
}

fn checklist_from(
    settings: &Settings,
    game: &GameIdentity,
    recorder_checks: &[RecorderCheck],
    recorder: &Readiness,
    steam_root: Option<&Path>,
    videos: Option<&Path>,
) -> Vec<Check> {
    let mut checks = vec![
        explain_console_log(console_log_state(settings, game, steam_root), game),
        explain_folder(folder_state(settings), settings, videos),
    ];
    checks.extend(recorder_checks.iter().filter_map(|check| match check {
        // Explained and repaired only in the Tauri window. ShadowPlay goes
        // when the built-in recorder arrives, and its check with it.
        RecorderCheck::Overlay => None,
        RecorderCheck::BuiltIn => Some(explain_recorder(recorder)),
    }));
    checks
}

fn explain_recorder(readiness: &Readiness) -> Check {
    let id = RECORDER_CHECK;
    match readiness {
        Readiness::Ready => Check::ready(id, "The recorder is ready".into()),
        Readiness::Starting => Check::missing(
            id,
            "The recorder is starting".into(),
            "This takes a few seconds.".into(),
        ),
        Readiness::NoEncoder => Check::missing(
            id,
            "The recorder found no video encoder".into(),
            "Update your graphics card's driver, then restart the app.".into(),
        ),
        Readiness::StandIn => Check::missing(
            id,
            "The recorder cannot record on this system".into(),
            "This is the stand-in recorder, which records nothing. Recording needs Windows.".into(),
        ),
        Readiness::Failed(why) => Check::missing(
            id,
            "The recorder is not running".into(),
            format!(
                "{why} The app keeps trying to start it. If this stays, install the app again."
            ),
        ),
    }
}

fn explain_console_log(state: ConsoleLogState, game: &GameIdentity) -> Check {
    let id = CONSOLE_LOG_CHECK;
    let name = &game.name;
    let option = CONSOLE_LOG.launch_option;
    match state {
        ConsoleLogState::Ready => Check::ready(id, format!("{name} writes its console log")),
        ConsoleLogState::GameNotFound => Check::missing(
            id,
            format!("{name} was not found in Steam"),
            format!(
                "Install {name} through Steam. If it is installed already, set the console \
                 log's location in Settings."
            ),
        ),
        ConsoleLogState::OptionMissing => Check {
            steps: vec![
                "In Steam, open your Library.".into(),
                format!("Right-click {name} and choose Properties."),
                "On the General tab, find Launch Options.".into(),
                format!(
                    "Type {option} in the box, after a space if it already holds other options."
                ),
                format!("Close the window. If {name} is running, restart it."),
            ],
            ..Check::missing(
                id,
                format!("{name} is not writing its console log"),
                format!("Add the {option} launch option in Steam:"),
            )
        },
    }
}

fn explain_folder(state: FolderState, settings: &Settings, videos: Option<&Path>) -> Check {
    let id = RECORDINGS_FOLDER_CHECK;
    let suggestion = match videos {
        Some(videos) => videos.join(SUGGESTED_FOLDER).display().to_string(),
        None => "a folder inside your Videos folder".into(),
    };
    match state {
        FolderState::Ready => {
            let folder = settings.recordings_folder.as_deref().unwrap_or_default();
            Check::ready(
                id,
                format!("Recordings go in {folder}, in a folder for each game"),
            )
        }
        FolderState::NotSet => Check::missing(
            id,
            "No recordings folder is set".into(),
            format!(
                "Choose a recordings folder in Settings. Nothing is recorded until one is \
                 set. Each game gets a folder of its own inside it. A good place is \
                 {suggestion}."
            ),
        ),
        FolderState::Missing => {
            let folder = settings.recordings_folder.as_deref().unwrap_or_default();
            Check::missing(
                id,
                "The recordings folder does not exist".into(),
                format!(
                    "Create {folder} again, or choose another folder in Settings. Each \
                     game gets a folder of its own inside it. A good place is {suggestion}."
                ),
            )
        }
    }
}

/// The overlay state that needs no network probe: is the switch in the file?
pub fn overlay_switch_missing() -> bool {
    overlay_setup::config_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|text| !overlay_setup::has_debug_switch(&text))
}

fn overlay_state() -> OverlayState {
    let probe = Overlay::default().probe();
    if !matches!(probe, Probe::Unreachable(_)) {
        return overlay_state_from(probe, None);
    }
    let config = overlay_setup::config_path().map(|path| {
        // An unreadable file cannot be shown to carry the switch.
        std::fs::read_to_string(path).unwrap_or_default()
    });
    overlay_state_from(probe, config.as_deref())
}

/// The overlay state from a probe of the debug port and the text of the
/// overlay config, `None` when the NVIDIA App is not installed.
fn overlay_state_from(probe: Probe, config: Option<&str>) -> OverlayState {
    // A reachable port is proof enough, whatever the file says.
    match probe {
        Probe::Ready => OverlayState::Ready,
        Probe::NoRecordPage => OverlayState::NoRecordPage,
        Probe::Unreachable(_) => match config {
            None => OverlayState::NvidiaAppMissing,
            Some(text) if !overlay_setup::has_debug_switch(text) => OverlayState::SwitchMissing,
            Some(_) => OverlayState::NotReachable,
        },
    }
}

fn console_log_state(
    settings: &Settings,
    game: &GameIdentity,
    steam_root: Option<&Path>,
) -> ConsoleLogState {
    let Some(log) = deadlock::console_log_path(settings, game, steam_root) else {
        return ConsoleLogState::GameNotFound;
    };
    let has_option = steam_root
        .and_then(|root| steam::has_console_log_option(root, game, &CONSOLE_LOG))
        // Steam's config was unreadable: an existing log is the next best sign.
        .unwrap_or_else(|| log.is_file());
    if has_option {
        ConsoleLogState::Ready
    } else {
        ConsoleLogState::OptionMissing
    }
}

fn folder_state(settings: &Settings) -> FolderState {
    match &settings.recordings_folder {
        None => FolderState::NotSet,
        Some(folder) if Path::new(folder).is_dir() => FolderState::Ready,
        Some(_) => FolderState::Missing,
    }
}

/// ShadowPlay's usual folder for the game, if it exists.
pub fn default_recordings_folder(game: &GameIdentity) -> Option<PathBuf> {
    let videos = Path::new(&std::env::var_os("USERPROFILE")?).join("Videos");
    usual_recordings_folder(&videos, game)
}

/// The first of ShadowPlay's usual folders for the game under `videos` that
/// exists.
fn usual_recordings_folder(videos: &Path, game: &GameIdentity) -> Option<PathBuf> {
    [
        videos.join("NVIDIA").join(&*game.name),
        videos.join(&*game.name),
    ]
    .into_iter()
    .find(|folder| folder.is_dir())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::game::DEADLOCK;
    use crate::recorder::RecorderCheck;
    use crate::steam::testing::{steam_with_deadlock, write_launch_options};

    const UNPATCHED: &str = r#"{"switches":["nv-osc=true"]}"#;
    const PATCHED: &str = r#"{"switches":["nv-remote-debugging-port=49222"]}"#;

    fn unreachable() -> Probe {
        Probe::Unreachable("connection refused".into())
    }

    #[test]
    fn runs_only_the_checks_the_recorder_needs() {
        let settings = Settings::default();
        let without = check(&settings, &DEADLOCK, &[]);
        assert_eq!(without.overlay, None, "no overlay check asked for");
        assert_eq!(without.recordings_folder, FolderState::NotSet);

        let with = check(&settings, &DEADLOCK, &[RecorderCheck::Overlay]);
        assert!(with.overlay.is_some());
    }

    #[test]
    fn a_check_the_recorder_does_not_need_never_holds_up_the_setup() {
        let report = SetupReport {
            overlay: None,
            console_log: ConsoleLogState::Ready,
            recordings_folder: FolderState::Ready,
        };
        assert!(report.is_ready());
        let report = SetupReport {
            overlay: Some(OverlayState::NotReachable),
            ..report
        };
        assert!(!report.is_ready());
    }

    fn settings_with_folder(folder: &Path) -> Settings {
        Settings {
            recordings_folder: Some(folder.to_string_lossy().into()),
            ..Settings::default()
        }
    }

    fn find<'a>(checks: &'a [Check], id: &str) -> &'a Check {
        checks
            .iter()
            .find(|check| check.id == id)
            .unwrap_or_else(|| panic!("no {id} check in {checks:?}"))
    }

    #[test]
    fn the_checklist_shows_the_console_log_and_the_recordings_folder() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console.log");
        fs::write(&log, "").unwrap();
        let mut settings = settings_with_folder(dir.path());
        settings.console_log = Some(log.to_string_lossy().into());

        let checks = checklist_from(&settings, &DEADLOCK, &[], &Readiness::Ready, None, None);

        assert_eq!(
            checks.iter().map(|check| check.id).collect::<Vec<_>>(),
            [CONSOLE_LOG_CHECK, RECORDINGS_FOLDER_CHECK]
        );
        for check in &checks {
            assert!(check.ready, "{check:?}");
            assert_eq!(check.help, None, "a ready check asks for nothing");
            assert!(check.steps.is_empty());
        }

        let checks = checklist_from(
            &Settings::default(),
            &DEADLOCK,
            &[],
            &Readiness::Ready,
            None,
            None,
        );

        assert!(checks.iter().all(|check| !check.ready), "{checks:?}");
    }

    #[test]
    fn the_console_log_check_finds_the_log_through_steam() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::default();
        let console_log = |steam: &Path| {
            let checks = checklist_from(
                &settings,
                &DEADLOCK,
                &[],
                &Readiness::Ready,
                Some(steam),
                None,
            );
            find(&checks, CONSOLE_LOG_CHECK).clone()
        };

        let not_installed = console_log(&dir.path().join("no Steam here"));
        assert!(!not_installed.ready);
        assert_eq!(not_installed.title, "Deadlock was not found in Steam");

        let (steam, _) = steam_with_deadlock(dir.path());
        write_launch_options(&steam, "1", "-novid");
        let option_missing = console_log(&steam);
        assert!(!option_missing.ready);
        assert_eq!(
            option_missing.help.as_deref(),
            Some("Add the -condebug launch option in Steam:")
        );
        assert_eq!(
            option_missing.steps,
            [
                "In Steam, open your Library.",
                "Right-click Deadlock and choose Properties.",
                "On the General tab, find Launch Options.",
                "Type -condebug in the box, after a space if it already holds other options.",
                "Close the window. If Deadlock is running, restart it.",
            ]
        );

        write_launch_options(&steam, "1", "-novid -condebug");
        let ready = console_log(&steam);
        assert!(ready.ready);
        assert_eq!(ready.title, "Deadlock writes its console log");
    }

    #[test]
    fn the_recordings_folder_check_suggests_a_folder_in_videos() {
        let videos = Path::new("Users").join("me").join("Videos");
        let suggested = videos.join("Recordings").display().to_string();
        let folder = |settings: &Settings, videos: Option<&Path>| {
            let checks = checklist_from(settings, &DEADLOCK, &[], &Readiness::Ready, None, videos);
            find(&checks, RECORDINGS_FOLDER_CHECK).clone()
        };

        // The folder that holds the games' folders, not one game's.
        let dir = tempfile::tempdir().unwrap();
        let ready = folder(&settings_with_folder(dir.path()), Some(&videos));
        assert!(ready.ready);
        assert_eq!(
            ready.title,
            format!(
                "Recordings go in {}, in a folder for each game",
                dir.path().display()
            )
        );

        let not_set = folder(&Settings::default(), Some(&videos));
        assert!(
            not_set
                .help
                .as_deref()
                .unwrap()
                .contains("Each game gets a folder of its own inside it"),
        );
        assert_eq!(not_set.title, "No recordings folder is set");
        let help = not_set.help.unwrap();
        assert!(help.contains(&suggested), "{help}");

        let gone = Path::new("gone").join("Clips");
        let missing = folder(&settings_with_folder(&gone), Some(&videos));
        assert_eq!(missing.title, "The recordings folder does not exist");
        let help = missing.help.unwrap();
        assert!(help.contains(&gone.display().to_string()), "{help}");
        assert!(help.contains(&suggested), "{help}");

        // The Videos folder itself can be unknown.
        let help = folder(&Settings::default(), None).help.unwrap();
        assert!(help.contains("inside your Videos folder"), "{help}");
    }

    #[test]
    fn every_state_of_a_check_has_its_own_wording() {
        let settings = settings_with_folder(Path::new("gone"));
        let console_log = [
            ConsoleLogState::Ready,
            ConsoleLogState::GameNotFound,
            ConsoleLogState::OptionMissing,
        ]
        .map(|state| explain_console_log(state, &DEADLOCK));
        let folder = [
            FolderState::Ready,
            FolderState::NotSet,
            FolderState::Missing,
        ]
        .map(|state| explain_folder(state, &settings, None));

        for states in [console_log, folder] {
            for (at, check) in states.iter().enumerate() {
                assert_eq!(check.ready, at == 0, "{check:?}");
                assert_eq!(check.help.is_some(), !check.ready, "{check:?}");
                for other in &states[at + 1..] {
                    assert_ne!(check.title, other.title);
                    assert_ne!(check.help, other.help);
                }
            }
        }
    }

    #[test]
    fn the_checklist_leaves_the_overlay_to_the_tauri_window() {
        let checks = checklist_from(
            &Settings::default(),
            &DEADLOCK,
            &[RecorderCheck::Overlay],
            &Readiness::Ready,
            None,
            None,
        );

        assert_eq!(checks.len(), 2, "{checks:?}");
    }

    /// The built-in recorder's check when the recorder is `readiness`.
    fn recorder_check(readiness: Readiness) -> Check {
        let checks = checklist_from(
            &Settings::default(),
            &DEADLOCK,
            &[RecorderCheck::BuiltIn],
            &readiness,
            None,
            None,
        );
        assert_eq!(checks.len(), 3, "{checks:?}");
        checks.into_iter().find(|c| c.id == RECORDER_CHECK).unwrap()
    }

    #[test]
    fn the_built_in_recorder_s_check_is_ready_when_the_recorder_is() {
        let check = recorder_check(Readiness::Ready);

        assert!(check.ready);
        assert_eq!(check.title, "The recorder is ready");
        assert_eq!(check.help, None);
    }

    #[test]
    fn a_recorder_that_is_not_ready_says_why_and_what_to_do() {
        let starting = recorder_check(Readiness::Starting);
        assert!(!starting.ready);
        assert_eq!(starting.title, "The recorder is starting");

        let no_encoder = recorder_check(Readiness::NoEncoder);
        assert!(!no_encoder.ready);
        assert_eq!(no_encoder.title, "The recorder found no video encoder");
        assert_eq!(
            no_encoder.help.as_deref(),
            Some("Update your graphics card's driver, then restart the app.")
        );

        let failed = recorder_check(Readiness::Failed(
            "The recorder's engine did not start: obs.dll is missing.".into(),
        ));
        assert!(!failed.ready);
        assert_eq!(failed.title, "The recorder is not running");
        assert_eq!(
            failed.help.as_deref(),
            Some(
                "The recorder's engine did not start: obs.dll is missing. The app keeps trying \
                 to start it. If this stays, install the app again."
            )
        );

        assert!(!recorder_check(Readiness::StandIn).ready);
    }

    #[test]
    fn overlay_state_trusts_a_reachable_port_over_the_file() {
        assert_eq!(
            overlay_state_from(Probe::Ready, Some(UNPATCHED)),
            OverlayState::Ready
        );
        assert_eq!(
            overlay_state_from(Probe::NoRecordPage, None),
            OverlayState::NoRecordPage
        );
    }

    #[test]
    fn overlay_state_explains_an_unreachable_port_from_the_file() {
        assert_eq!(
            overlay_state_from(unreachable(), None),
            OverlayState::NvidiaAppMissing
        );
        assert_eq!(
            overlay_state_from(unreachable(), Some(UNPATCHED)),
            OverlayState::SwitchMissing
        );
        assert_eq!(
            overlay_state_from(unreachable(), Some(PATCHED)),
            OverlayState::NotReachable,
            "the switch is in place, so the NVIDIA App needs a restart"
        );
    }

    #[test]
    fn finds_shadowplays_usual_folder_for_the_game() {
        let videos = tempfile::tempdir().unwrap();
        assert_eq!(usual_recordings_folder(videos.path(), &DEADLOCK), None);

        let plain = videos.path().join("Deadlock");
        fs::create_dir_all(&plain).unwrap();
        assert_eq!(
            usual_recordings_folder(videos.path(), &DEADLOCK),
            Some(plain)
        );

        let nvidia = videos.path().join("NVIDIA").join("Deadlock");
        fs::create_dir_all(&nvidia).unwrap();
        assert_eq!(
            usual_recordings_folder(videos.path(), &DEADLOCK),
            Some(nvidia)
        );
    }

    #[test]
    fn folder_state_follows_the_setting() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        assert_eq!(folder_state(&settings), FolderState::NotSet);
        settings.recordings_folder = Some(dir.path().join("gone").to_string_lossy().into());
        assert_eq!(folder_state(&settings), FolderState::Missing);
        settings.recordings_folder = Some(dir.path().to_string_lossy().into());
        assert_eq!(folder_state(&settings), FolderState::Ready);
    }

    #[test]
    fn console_log_state_without_steam_uses_the_override() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        assert_eq!(
            console_log_state(&settings, &DEADLOCK, None),
            ConsoleLogState::GameNotFound
        );

        let log = dir.path().join("console.log");
        settings.console_log = Some(log.to_string_lossy().into());
        assert_eq!(
            console_log_state(&settings, &DEADLOCK, None),
            ConsoleLogState::OptionMissing
        );
        fs::write(&log, "").unwrap();
        assert_eq!(
            console_log_state(&settings, &DEADLOCK, None),
            ConsoleLogState::Ready
        );
    }
}
