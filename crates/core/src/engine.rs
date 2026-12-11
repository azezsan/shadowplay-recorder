//! The background loop: asks which game is running (a known game by its
//! process, any other by recognising the app in front), polls that game's
//! detector or, for a game without one, starts its play session once it is
//! in front, feeds the session, and applies the retention rule: the size cap after the
//! game closes, or fill the disk's free-space reserve every minute and as a
//! recordable map loads.
//!
//! `Engine::step` does one iteration and is called about once a second. It
//! owns no thread and no clock; the shell calls it and passes the time in.
//! OS access goes through [`Host`] and recording through a [`Recorder`], so
//! the whole loop is tested with fakes. The app that builds the engine hands
//! it the recorder to use.
//!
//! Between steps the shell hands over what a hotkey or the tray asked for
//! (`Engine::act`): starting or stopping a recording by hand, pausing it,
//! marking the moment. The rules for those are the session's.
//!
//! A screenshot is asked for the same way and is the engine's own: one at a
//! time, into the recordings folder, given up when the recorder takes too
//! long. It needs no recording and starts none.
//! Instant replay is the engine's own: on every step it tells the recorder
//! whether to keep the last minutes (the setting, the player's pause, and
//! whether a game is in front), and a save asked for through `Engine::act`
//! is judged, named and confirmed here by the rules of `instant_replay`.
//! What came of each save is handed over with `Engine::take_clip_news`.
//! The look-back window is the engine's to open and close, and to say
//! what it shows (`engine/look_back.rs`).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::cloud::{self, Pc, Provider};
use crate::detector::{Detector, Signals};
use crate::game::{self, GameIdentity, KnownGame};
use crate::hotkeys::Action;
use crate::instant_replay::{self, Facts, Gate, LastGame};
use crate::library::Item;
use crate::platform::DiskSpace;
use crate::recognise::{self, AppFiles, FrontApp};
use crate::recorder::{self, Recorder, RecorderCheck, Shot};
use crate::retention::{GIB, LowDisk, ReserveOutcome, Scope};
use crate::session::{GameWindow, NO_GAME, Phase, Saved, Session, SessionConfig};
use crate::settings::{RetentionRule, Settings};
use crate::test_recording::{self, TestRecordingError};
use crate::{platform, recording_name, retention, setup};

// Look back (#89).
mod look_back;

/// How often `step` should be called.
pub const STEP_INTERVAL: Duration = Duration::from_secs(1);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_secs(3);
/// Wait after the game closes before applying the size cap.
const CLEANUP_DELAY: Duration = Duration::from_secs(30);
/// How often the overlay config is re-read for the debug switch, which an
/// NVIDIA App update can remove while the app runs.
const SWITCH_CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// How often fill the disk checks the free-space reserve.
const RESERVE_CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// How long quitting waits for a clip that is being written.
const CLIP_WAIT_ON_QUIT: Duration = Duration::from_secs(30);

/// How long a screenshot may take. One that takes longer is given up, and
/// the key works again.
pub const SCREENSHOT_WITHIN: Duration = Duration::from_secs(2);

/// A screenshot that was taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub file: PathBuf,
    /// No shutter sound should play for it: it would be in a recording.
    pub silent: bool,
}

/// Lists the library under the recordings folder it is given, as the
/// library's index knows it. `None` when the folder cannot be read.
pub type ListLibrary = Box<dyn FnMut(&Path) -> Option<Vec<Item>>>;

/// What the engine needs to ask the operating system.
pub trait Host {
    /// True if a process with this executable name exists.
    fn is_process_running(&self, process: &str) -> bool;
    /// The app whose window is in front, if there is one.
    fn front_app(&self) -> Option<FrontApp>;
    /// What the files of the app at `path` say about it. Asked only when
    /// the app in front changes.
    fn app_files(&self, path: &str) -> AppFiles;
    /// Where Windows is installed.
    fn windows_folder(&self) -> Option<String>;
    fn steam_root(&self) -> Option<PathBuf>;
    /// True if the overlay config exists and lacks the debug switch.
    fn overlay_switch_missing(&self) -> bool;
    /// The disk holding `folder`; `None` if it cannot be read.
    fn disk_space(&self, folder: &Path) -> Option<DiskSpace>;
}

/// The real operating system.
pub struct SystemHost;

impl Host for SystemHost {
    fn is_process_running(&self, process: &str) -> bool {
        platform::is_process_running(process)
    }

    fn front_app(&self) -> Option<FrontApp> {
        platform::front_app()
    }

    fn app_files(&self, path: &str) -> AppFiles {
        platform::app_files(path)
    }

    fn windows_folder(&self) -> Option<String> {
        platform::windows_folder()
    }

    fn steam_root(&self) -> Option<PathBuf> {
        platform::steam_root()
    }

    fn overlay_switch_missing(&self) -> bool {
        setup::overlay_switch_missing()
    }

    fn disk_space(&self, folder: &Path) -> Option<DiskSpace> {
        platform::disk_space(folder)
    }
}

/// What the app is doing right now, for the status line and the tray.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub match_id: Option<String>,
    /// The phase in words, for the window's status line and the tray.
    pub label: String,
    /// A test recording is running. The phase stays what it was meanwhile.
    pub test_recording_running: bool,
    /// A test recording may be started now.
    pub test_recording_allowed: bool,
    /// The recordings folder's disk, while fill the disk is in use and its
    /// free space could be read.
    pub storage: Option<Storage>,
}

/// The disk fill the disk works on, as of its last check. Sizes are whole GB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Storage {
    /// The disk's name, such as `D:`.
    pub disk: String,
    pub free_gb: u32,
    pub total_gb: u32,
    pub reserve_gb: u32,
    /// The reserve is the automatic one, not the user's.
    pub automatic: bool,
    /// Deleting every recording would not free the reserve, so the next
    /// recording may not fit.
    pub short: bool,
}

/// The disk part of a Windows path, such as `D:` or `\\server\share`.
fn disk_name(folder: &str) -> String {
    let bytes = folder.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return folder[..2].to_uppercase();
    }
    if let Some(rest) = folder.strip_prefix(r"\\") {
        let share: Vec<_> = rest.splitn(3, '\\').take(2).collect();
        return format!(r"\\{}", share.join(r"\"));
    }
    folder.to_string()
}

fn whole_gb(bytes: u64) -> u32 {
    u32::try_from(bytes / GIB).unwrap_or(u32::MAX)
}

impl Status {
    /// The status before the engine's first step, for a recorder that
    /// records any game.
    pub fn idle() -> Self {
        Self::waiting_for(game::ANY_GAME)
    }

    /// The status before the engine's first step, waiting for `game`:
    /// today's app waits for Deadlock.
    pub fn waiting_for(game: &str) -> Self {
        Self::new(game, Phase::Idle, None, false)
    }

    /// `game` is the name of the game that is running or, while idle,
    /// `game::ANY_GAME`.
    pub fn new(
        game: &str,
        phase: Phase,
        match_id: Option<String>,
        test_recording_running: bool,
    ) -> Self {
        Self {
            label: label(game, phase, match_id.as_deref()),
            phase,
            match_id,
            test_recording_running,
            test_recording_allowed: !test_recording_running && test_recording::allowed_in(phase),
            storage: None,
        }
    }
}

/// The phase in words.
fn label(name: &str, phase: Phase, match_id: Option<&str>) -> String {
    let of_match = |id: &str| format!(" of match {id}");
    match (phase, match_id) {
        (Phase::Idle, _) => format!("Waiting for {name}"),
        (Phase::GameRunning, _) => format!("{name} is running"),
        (Phase::InMatch, Some(id)) => format!("In match {id}, not recording"),
        (Phase::InMatch, None) => "In a match, not recording".to_string(),
        (Phase::Starting, Some(id)) => format!("Starting the recording{}", of_match(id)),
        (Phase::Recording, Some(id)) => format!("Recording match {id}"),
        // A play session: the recording is of the game, not of a match.
        (Phase::Starting, None) => format!("Starting the recording of {name}"),
        (Phase::Recording, None) => format!("Recording {name}"),
        (Phase::Finishing, id) => format!(
            "Saving the recording{}",
            id.map(of_match).unwrap_or_default()
        ),
    }
}

/// What the retention rule works on: the library's items when there are
/// some, else the one folder. `cloud` is the provider whose folder the
/// library is in, where a rule never deletes.
fn scope<'a>(listed: &'a Option<Vec<Item>>, cloud: Option<(Provider, &'a dyn Pc)>) -> Scope<'a> {
    match (listed, cloud) {
        (Some(items), Some((provider, pc))) => Scope::Cloud {
            items,
            provider,
            pc,
        },
        (Some(items), None) => Scope::Library(items),
        (None, _) => Scope::Folder,
    }
}

// Instant replay on disk (#82).
#[path = "engine_replay_disk.rs"]
mod replay_on_disk;

// Instant replay (#81).
/// What came of a save of instant replay, for the confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipNews {
    /// The clip is whole, at `file`.
    Saved { file: PathBuf },
    /// Nothing was saved, and why, as a sentence.
    NotSaved { why: String },
    // On disk (#82).
    /// A clip was rebuilt from what instant replay held when the app or
    /// the PC crashed, at `file`.
    Recovered { file: PathBuf },
}

impl ClipNews {
    /// The news as the short confirmation the player sees.
    pub fn confirmation(&self) -> String {
        match self {
            ClipNews::Saved { file } => match file.file_stem() {
                Some(name) => format!("Clip saved: {}", name.to_string_lossy()),
                None => "Clip saved".into(),
            },
            ClipNews::NotSaved { why } => format!("No clip saved. {why}"),
            ClipNews::Recovered { file } => match file.file_stem() {
                Some(name) => format!("Clip recovered: {}", name.to_string_lossy()),
                None => "Clip recovered".into(),
            },
        }
    }
}

/// A clip being written.
struct ClipInFlight {
    /// The hidden file the recorder writes it to.
    working: PathBuf,
    /// The game's folder it goes in.
    folder: PathBuf,
    /// The name it gets once it is whole, without " (2)" or the
    /// extension: which of those is free is decided only then.
    name: String,
}

/// What a clip's file is called until it is whole: it starts with a dot,
/// so the library does not list it, has nothing in it the recorder could
/// misread, and ends as the video it is.
const WORKING_CLIP: (&str, &str) = (".clip-", ".mp4");

/// A name no file in `folder` has, for a clip until it is whole.
fn working_clip_name(folder: &Path) -> PathBuf {
    let (start, end) = WORKING_CLIP;
    (0..)
        .map(|n| folder.join(format!("{start}{n}{end}")))
        .find(|file| !file.exists())
        .expect("some name is free")
}

/// Gives the whole clip at `working` the name `name` in `folder`, or
/// `name (2)` and so on: the first that no file has at this moment. It
/// never replaces a file: the name is taken with a new empty file first,
/// which only the clip then replaces.
fn name_clip(working: &Path, folder: &Path, name: &str) -> std::io::Result<PathBuf> {
    for n in 1.. {
        let file = match n {
            1 => folder.join(format!("{name}.mp4")),
            n => folder.join(format!("{name} ({n}).mp4")),
        };
        match std::fs::File::create_new(&file) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
        return match std::fs::rename(working, &file) {
            Ok(()) => Ok(file),
            Err(e) => {
                let _ = std::fs::remove_file(&file);
                Err(e)
            }
        };
    }
    unreachable!("some name is free")
}

/// Removes the clips an earlier run left unfinished (a crash, or a quit
/// that could not wait) in `root` and in each game's folder in it.
fn remove_unfinished_clips(root: &Path) {
    let (start, end) = WORKING_CLIP;
    let folders = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path());
    for folder in std::iter::once(root.to_path_buf()).chain(folders) {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let unfinished = name.starts_with(start) && name.ends_with(end);
            if unfinished && entry.file_type().is_ok_and(|kind| kind.is_file()) {
                match std::fs::remove_file(entry.path()) {
                    Ok(()) => log::info!("removed a clip left unfinished: {name}"),
                    Err(e) => log::warn!("could not remove the unfinished clip {name}: {e}"),
                }
            }
        }
    }
}

/// The game being followed.
enum Followed {
    /// The position in the known list.
    Known(usize),
    /// A game recognised by its signs. It has no detector.
    Recognised(GameIdentity),
}

pub struct Engine<R: Recorder, W: GameWindow, H: Host> {
    known: &'static [KnownGame],
    /// One per known game, in the same order; `None` for a game without one.
    detectors: Vec<Option<Box<dyn Detector>>>,
    /// The game that is running.
    running: Option<Followed>,
    /// The app in front that was last found not to be a game, by process
    /// id and exe, so its files are read once and not at every poll.
    passed_over: Option<(u32, String)>,
    /// The followed game's window was in front at the last process poll.
    in_front: bool,
    /// Games followed that the settings do not list yet, until the app
    /// takes them.
    seen: Vec<GameIdentity>,
    /// The processes of the games already handed over as seen.
    reported: Vec<String>,
    host: H,
    session: Session<R, W>,
    settings: Settings,
    /// The recordings folder in use. A changed folder is taken into use only
    /// out of a match, so a recording is always stopped and named in the
    /// folder it was started in.
    folder: Option<String>,
    next_process_poll: Duration,
    cleanup_at: Option<Duration>,
    warned_no_folder: bool,
    next_switch_check: Duration,
    /// Whether the debug switch was missing at the last check; `None`
    /// before the first.
    switch_missing: Option<bool>,
    window_requested: bool,
    next_reserve_check: Duration,
    /// Fill the disk's last check.
    storage: Option<Storage>,
    warned_disk_unreadable: bool,
    /// The recordings saved since `take_saved_recordings` was last called.
    saved: Vec<Saved>,
    /// The screenshot being taken: its file and when it was asked for.
    screenshot: Option<(PathBuf, Duration)>,
    /// The screenshots taken, until the app takes them.
    screenshots: Vec<Screenshot>,
    /// Lists the library the retention rule works on, see
    /// [`Engine::manage_library`]; `None` for today's app.
    library: Option<ListLibrary>,
    warned_library_unreadable: bool,
    next_disk_watch: Duration,
    low_disk: LowDisk,
    /// Asked about cloud folders, see [`Engine::manage_cloud`].
    cloud: Option<Box<dyn Pc>>,
    warned_cloud_not_running: bool,

    // Instant replay (#81).
    replay_gate: Gate,
    /// A game is in front or was within the grace, or need not be.
    in_a_game: bool,
    /// The game a clip is filed under.
    last_game: LastGame,
    /// The player paused instant replay. Nothing is kept meanwhile.
    replay_paused: bool,
    /// Instant replay starts afresh at the next step, after a save.
    replay_starts_afresh: bool,
    clip: Option<ClipInFlight>,
    /// How long quitting waits for a clip being written.
    clip_wait_on_quit: Duration,
    clip_news: Vec<ClipNews>,

    // Look back (#89).
    look_back: look_back::LookBack,
    // Instant replay on disk (#82).
    replay_on_disk: replay_on_disk::ReplayOnDisk,
}

impl<R: Recorder, W: GameWindow, H: Host> Engine<R, W, H> {
    /// `recorder` is the recorder every match is recorded with; `window` is
    /// the game's window, focused when a match starts.
    pub fn new(known: &'static [KnownGame], mut recorder: R, window: W, host: H) -> Self {
        recorder.apply_settings(&Settings::default());
        let mut engine = Self {
            known,
            detectors: known
                .iter()
                .map(|game| game.detector.map(|make| make()))
                .collect(),
            running: None,
            passed_over: None,
            in_front: false,
            seen: Vec::new(),
            reported: Vec::new(),
            host,
            session: Session::new(SessionConfig::default(), recorder, window),
            settings: Settings::default(),
            folder: None,
            next_process_poll: Duration::ZERO,
            // Also apply the cap once at startup.
            cleanup_at: Some(Duration::ZERO),
            warned_no_folder: false,
            next_switch_check: Duration::ZERO,
            switch_missing: None,
            window_requested: false,
            next_reserve_check: Duration::ZERO,
            storage: None,
            warned_disk_unreadable: false,
            saved: Vec::new(),
            screenshot: None,
            screenshots: Vec::new(),
            library: None,
            warned_library_unreadable: false,
            next_disk_watch: Duration::ZERO,
            low_disk: LowDisk::default(),
            cloud: None,
            warned_cloud_not_running: false,
            replay_gate: Gate::default(),
            in_a_game: false,
            last_game: LastGame::default(),
            replay_paused: false,
            replay_starts_afresh: false,
            clip: None,
            clip_wait_on_quit: CLIP_WAIT_ON_QUIT,
            clip_news: Vec::new(),
            look_back: look_back::LookBack::default(),
            replay_on_disk: replay_on_disk::ReplayOnDisk::default(),
        };
        engine.apply_settings(Settings::default());
        engine
    }

    /// Makes the recordings folder a library the engine manages: the
    /// retention rule then deletes and counts only what `list` says the
    /// app made and the user has not kept (`retention::deletable`), in
    /// every game's folder, and the user is warned when the folder's disk
    /// is nearly full. Without it the rule works on the one folder
    /// ShadowPlay saves in, as in today's app.
    pub fn manage_library(&mut self, list: impl FnMut(&Path) -> Option<Vec<Item>> + 'static) {
        self.library = Some(Box::new(list));
    }

    /// Makes the retention rule ask `pc`, every time it runs, whether the
    /// library's recordings folder is in a cloud provider's folder. There
    /// it frees local copies or does nothing, and never deletes
    /// (`retention::Scope::Cloud`). `list` of [`Engine::manage_library`]
    /// is to say where each item's content is (`cloud::mark`). The user is
    /// warned when the provider's sync program is not running.
    pub fn manage_cloud(&mut self, pc: impl Pc + 'static) {
        self.cloud = Some(Box::new(pc));
    }

    /// The cloud provider `folder` is in, looked for now, with a warning
    /// the first time its sync program is found not running.
    fn cloud_provider(&mut self, folder: &Path) -> Option<Provider> {
        let pc = self.cloud.as_deref()?;
        let provider = cloud::provider_at(pc, folder);
        let warning = provider.and_then(|provider| cloud::not_running(pc, provider));
        if let Some(warning) = &warning
            && !self.warned_cloud_not_running
        {
            log::warn!("{warning}");
        }
        self.warned_cloud_not_running = warning.is_some();
        provider
    }

    pub fn session_mut(&mut self) -> &mut Session<R, W> {
        &mut self.session
    }

    pub fn recorder(&self) -> &R {
        self.session.recorder()
    }

    pub fn recorder_mut(&mut self) -> &mut R {
        self.session.recorder_mut()
    }

    /// Takes new settings into use. Safe to call on every step.
    pub fn apply_settings(&mut self, settings: Settings) {
        if settings == self.settings {
            return;
        }
        self.session.config.focus_on_match_start = settings.focus_on_match_start;
        self.session.config.stop_delay = Duration::from_secs(settings.stop_delay_seconds.into());
        let retention_changed = (
            settings.retention_rule,
            settings.manual_reserve,
            settings.reserve_gb,
        ) != (
            self.settings.retention_rule,
            self.settings.manual_reserve,
            self.settings.reserve_gb,
        );
        if retention_changed {
            // Show the new rule's effect at the next step.
            self.next_reserve_check = Duration::ZERO;
            self.storage = None;
        }
        self.session.recorder_mut().apply_settings(&settings);
        self.settings = settings;
        self.take_up_folder();
    }

    /// Takes the recordings folder from the settings into use, unless a
    /// match is in progress.
    fn take_up_folder(&mut self) {
        if self.folder == self.settings.recordings_folder {
            return;
        }
        if !matches!(self.session.phase(), Phase::Idle | Phase::GameRunning) {
            return;
        }
        if self.folder.is_some() {
            log::info!("now recording to {:?}", self.settings.recordings_folder);
        }
        self.folder = self.settings.recordings_folder.clone();
        let folder = self.folder.clone().unwrap_or_default();
        self.session
            .recorder_mut()
            .set_recordings_folder(Path::new(&folder));
        self.warned_no_folder = false;
        // No clip of this run can be in a folder taken up just now.
        if self.clip.is_none() && !self.is_recovering() && !folder.is_empty() {
            remove_unfinished_clips(Path::new(&folder));
        }
    }

    pub fn status(&self) -> Status {
        self.status_with(false)
    }

    fn status_with(&self, test_recording_running: bool) -> Status {
        // A recording by hand is not the match's, even during one.
        let match_id = match self.session.is_by_hand() {
            true => None,
            false => self.session.match_id().map(str::to_string),
        };
        let mut status = Status {
            storage: self.storage.clone(),
            ..Status::new(
                self.game_name(),
                self.session.phase(),
                match_id,
                test_recording_running,
            )
        };
        if self.session.is_by_hand() {
            // Not the game's either: it may be of the desktop.
            status.label = match status.phase {
                Phase::Starting => "Starting the recording",
                _ => "Recording",
            }
            .to_string();
        }
        if self.session.is_paused() {
            status.label.push_str(", paused");
        }
        status
    }

    /// Does what a hotkey or the tray asked for, between two steps. `now`
    /// and `wall` are as for `step`.
    pub fn act(&mut self, action: Action, now: Duration, wall: SystemTime) {
        match action {
            Action::Record => {
                self.take_up_folder();
                if self.folder.is_none() {
                    log::warn!("no recordings folder is set; nothing is recorded");
                    return;
                }
                self.session.toggle_recording(now, wall);
                // Make room before a recording starts.
                if self.session.phase() == Phase::Starting {
                    self.next_reserve_check = now;
                }
            }
            Action::PauseRecording => self.session.toggle_pause(now),
            Action::Mark => self.session.mark(now),
            Action::Screenshot => self.take_screenshot(now, wall),
            // Instant replay (#81).
            Action::SaveClip => self.save_clip(false, now),
            Action::QuickClip => self.save_clip(true, now),
            Action::PauseInstantReplay => self.toggle_replay_pause(now),
            // Look back (#89).
            Action::LookBack => self.toggle_look_back(now),
        }
        self.collect_saved();
    }

    /// Asks the recorder for a screenshot, unless one is being taken.
    fn take_screenshot(&mut self, now: Duration, wall: SystemTime) {
        if self.screenshot.is_some() {
            log::info!("a screenshot is being taken already; this press is ignored");
            return;
        }
        if !self.session.recorder().capabilities().screenshots {
            log::info!("this recorder takes no screenshots");
            return;
        }
        self.take_up_folder();
        let Some(folder) = &self.folder else {
            log::warn!("no recordings folder is set; no screenshot is taken");
            return;
        };
        // Named and placed as a recording started by hand now would be.
        let game = self.session.is_running().then(|| self.game_name());
        let folder = Path::new(folder);
        let file = if self.session.recorder().capabilities().game_folders {
            recording_name::screenshot(
                folder,
                game.unwrap_or(NO_GAME),
                wall,
                &self.session.config.zone,
                recorder::SCREENSHOT_EXTENSION,
            )
        } else {
            recorder::screenshot_file(folder, game, (self.session.clock)())
        };
        let Some(file) = file else {
            log::warn!("no name is free for a screenshot taken now; none is taken");
            return;
        };
        match self.session.recorder_mut().take_screenshot(&file) {
            Ok(()) => self.screenshot = Some((file, now)),
            Err(reason) => log::warn!("no screenshot was taken: {reason}"),
        }
    }

    /// Hears what came of the screenshot being taken, and gives it up when
    /// it has taken too long.
    fn follow_screenshot(&mut self, now: Duration) {
        for shot in self.session.recorder_mut().shots() {
            let (file, taken) = match shot {
                Shot::Taken { file, silent } => (file, Ok(silent)),
                Shot::Failed { file, reason } => (file, Err(reason)),
            };
            let awaited = self
                .screenshot
                .take_if(|(awaited, _)| *awaited == file)
                .is_some();
            let name = file.file_name().unwrap_or_default().to_owned();
            match (taken, awaited) {
                (Ok(silent), true) => {
                    log::info!("screenshot saved as {name:?}");
                    self.screenshots.push(Screenshot { file, silent });
                }
                // Given up before it came. The picture is whole, so it stays.
                (Ok(_), false) => log::info!("the screenshot {name:?} came late"),
                (Err(reason), _) => log::warn!("no screenshot was taken: {reason}"),
            }
        }
        if self
            .screenshot
            .take_if(|(_, asked)| now.saturating_sub(*asked) > SCREENSHOT_WITHIN)
            .is_some()
        {
            log::warn!(
                "the screenshot took over {} s and was given up",
                SCREENSHOT_WITHIN.as_secs()
            );
        }
    }

    /// Whether a screenshot was asked for and has neither come nor been
    /// given up. The app steps the engine more often meanwhile, so the
    /// answer is heard at once.
    pub fn is_taking_screenshot(&self) -> bool {
        self.screenshot.is_some()
    }

    /// The screenshots taken since the last call.
    pub fn take_screenshots(&mut self) -> Vec<Screenshot> {
        std::mem::take(&mut self.screenshots)
    }

    // Instant replay (#81).
    /// What came of the saves of instant replay since the last call, oldest
    /// first, for the app to confirm to the player.
    pub fn take_clip_news(&mut self) -> Vec<ClipNews> {
        std::mem::take(&mut self.clip_news)
    }

    /// Whether the player paused instant replay.
    pub fn is_replay_paused(&self) -> bool {
        self.replay_paused
    }

    /// Pauses instant replay, dropping what it kept, or lets it go on.
    fn toggle_replay_pause(&mut self, now: Duration) {
        if !self.settings.instant_replay.on || !self.recorder().capabilities().instant_replay {
            log::info!("instant replay is off; there is nothing to pause");
            return;
        }
        self.replay_paused = !self.replay_paused;
        log::info!(
            "instant replay is {}",
            match self.replay_paused {
                true => "paused; what it kept is dropped",
                false => "going on",
            }
        );
        self.keep_replay(now);
    }

    /// Tells the recorder whether to keep instant replay at `now`, and
    /// finishes a save that is over.
    fn keep_replay(&mut self, now: Duration) {
        let replay = self.settings.instant_replay;
        if self.in_front
            && let Some(game) = self.followed()
        {
            let name = recognise::clean_name(&game.name);
            self.last_game.in_front(&name, now);
        }
        // The look-back window (#89) stands in front of the game it is
        // opened over, and that is still being in the game.
        let in_front = self.in_front || self.is_looking_back();
        self.in_a_game = self.replay_gate.is_open(in_front, now) || !replay.only_in_a_game;
        self.finish_clip();
        // A clip being written is not disturbed, and neither is what the
        // look-back window waits for (#89).
        if self.clip.is_some() || self.look_back.is_fetching() {
            return;
        }
        let afresh = std::mem::take(&mut self.replay_starts_afresh);
        let wanted = replay.on && !self.replay_paused && self.in_a_game && !afresh;
        self.session
            .recorder_mut()
            .keep_replay(wanted.then(|| replay.lengths()), now);
    }

    /// Saves what instant replay holds as a clip, or says why not.
    fn save_clip(&mut self, quick: bool, now: Duration) {
        let replay = self.settings.instant_replay;
        if quick && !replay.quick {
            return self.no_clip("The quick clip is off.".into());
        }
        let seconds = match quick {
            true => replay.quick_seconds,
            false => replay.seconds,
        };
        self.take_up_folder();
        let game = self.last_game.folder_for(seconds, now).to_string();
        let folder = self
            .folder
            .as_ref()
            .map(|folder| Path::new(folder).join(&game));
        let folder_ok = folder
            .as_ref()
            .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok());
        let facts = Facts {
            on: replay.on && self.recorder().capabilities().instant_replay,
            paused: self.replay_paused || self.session.is_paused(),
            in_a_game: self.in_a_game,
            state: self.recorder().replay_state(),
            now,
            saving: self.clip.is_some(),
            folder_ok,
            free: folder
                .as_ref()
                .filter(|_| folder_ok)
                .and_then(|folder| self.host.disk_space(folder))
                .map(|space| space.free),
            seconds,
        };
        if let Some(refusal) = instant_replay::refusal(&facts) {
            return self.no_clip(refusal.sentence().into());
        }
        let Some(folder) = folder else {
            return;
        };
        let name = instant_replay::clip_name(&game, (self.session.clock)());
        let working = working_clip_name(&folder);
        match self.session.recorder_mut().save_replay(&working, quick) {
            Ok(()) => {
                log::info!("saving the last {seconds} s as a clip");
                self.clip = Some(ClipInFlight {
                    working,
                    folder,
                    name,
                });
            }
            Err(why) => {
                let _ = std::fs::remove_file(&working);
                self.no_clip(why)
            }
        }
    }

    fn no_clip(&mut self, why: String) {
        log::warn!("no clip saved: {why}");
        self.clip_news.push(ClipNews::NotSaved { why });
    }

    /// Gives a clip that was written its name, or says why it failed.
    fn finish_clip(&mut self) {
        if self.clip.is_none() {
            return;
        }
        let Some(saved) = self.session.recorder_mut().saved_replay() else {
            return;
        };
        let Some(ClipInFlight {
            working,
            folder,
            name,
        }) = self.clip.take()
        else {
            return;
        };
        let working = match saved {
            Ok(written) => written,
            Err(why) => {
                // What was written of it is of no use.
                let _ = std::fs::remove_file(&working);
                return self.no_clip(why);
            }
        };
        let size = std::fs::metadata(&working).map_or(0, |facts| facts.len());
        let free = working
            .parent()
            .and_then(|folder| self.host.disk_space(folder))
            .map(|space| space.free);
        if let Some(why) = instant_replay::failed_after_all(size, free) {
            let _ = std::fs::remove_file(&working);
            return self.no_clip(why.into());
        }
        let file = match name_clip(&working, &folder, &name) {
            Ok(file) => file,
            Err(e) => {
                let _ = std::fs::remove_file(&working);
                return self.no_clip(format!("The clip could not be named: {e}."));
            }
        };
        log::info!("clip saved: {}", file.display());
        self.clip_news.push(ClipNews::Saved { file });
        if self.settings.instant_replay.fresh_after_save {
            self.replay_starts_afresh = true;
        }
    }

    /// Takes the recordings the session saved since the last call, with
    /// their marks, for the app to note in the library's index.
    fn collect_saved(&mut self) {
        self.saved.extend(self.session.take_saved());
    }

    /// Runs the setup checklist's test recording and returns the path of the
    /// file it recorded. Refused unless the phase is idle or game running.
    /// Blocks for the test's length and its wait for a late file; no step
    /// runs meanwhile, so a match cannot start during the test. `report` is
    /// handed the status as the test starts and again as it ends, so the rest
    /// of the app (the update gate among it) knows a test is running.
    pub fn test_recording(
        &mut self,
        mut report: impl FnMut(&Status),
    ) -> Result<String, TestRecordingError> {
        let phase = self.session.phase();
        if !test_recording::allowed_in(phase) {
            log::info!("test recording refused: the recorder is busy ({phase:?})");
            return Err(TestRecordingError::Busy { phase });
        }
        self.take_up_folder();
        if self.folder.is_none() {
            return Err(TestRecordingError::NoRecordingsFolder);
        }
        report(&self.status_with(true));
        let result = self.session.recorder_mut().test_recording();
        report(&self.status());
        result.map(|recording| recording.to_string_lossy().into_owned())
    }

    /// True, once, if the window should open to show something the user must
    /// fix: the overlay's debug switch has disappeared since the last check.
    /// A switch already missing at startup is the startup check's to show.
    pub fn take_window_request(&mut self) -> bool {
        std::mem::take(&mut self.window_requested)
    }

    fn check_switch(&mut self, now: Duration) {
        // Only a recorder that records through the overlay needs the switch.
        if !self
            .recorder()
            .setup_checks()
            .contains(&RecorderCheck::Overlay)
        {
            return;
        }
        if now < self.next_switch_check {
            return;
        }
        self.next_switch_check = now + SWITCH_CHECK_INTERVAL;
        let missing = self.host.overlay_switch_missing();
        if self.switch_missing == Some(false) && missing {
            log::warn!(
                "the overlay's debug switch has disappeared; an NVIDIA App update may have removed it"
            );
            self.window_requested = true;
        }
        self.switch_missing = Some(missing);
    }

    /// Readies the app to quit: a recording in progress is stopped and named
    /// now, and a delayed stop is sent now, so quitting never leaves the
    /// recorder recording. Blocks until the file is named.
    pub fn quit(&mut self) {
        if self.session.phase() != Phase::Idle {
            log::info!("quitting: saving what is in progress");
        }
        self.session.end_now();
        self.collect_saved();
        // Look back (#89).
        self.end_look_back();
        // A clip being written is waited for, then instant replay ends.
        let waited = std::time::Instant::now();
        while self.clip.is_some() && waited.elapsed() < self.clip_wait_on_quit {
            self.finish_clip();
            if self.clip.is_some() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // One that is still not whole is given up. If the recorder still
        // holds it, the next start removes it.
        if let Some(clip) = self.clip.take() {
            log::warn!("quitting before the clip was saved; it is given up");
            let _ = std::fs::remove_file(&clip.working);
        }
    }

    /// The game being followed.
    fn followed(&self) -> Option<&GameIdentity> {
        match self.running.as_ref()? {
            Followed::Known(game) => Some(&self.known[*game].identity),
            Followed::Recognised(game) => Some(game),
        }
    }

    /// The running game's name or, while none runs, what is waited for.
    fn game_name(&self) -> &str {
        match self.followed() {
            Some(game) if self.session.is_running() => &game.name,
            _ => self.waited_for(),
        }
    }

    /// What is waited for while no game runs: `game::ANY_GAME` with a
    /// recorder that records any game. A recorder that cannot record a
    /// game without a detector (ShadowPlay, today's app) waits for the
    /// first known game, as today's app always said.
    fn waited_for(&self) -> &str {
        match self.recorder().capabilities().play_sessions {
            true => game::ANY_GAME,
            false => self.known.first().map_or(game::ANY_GAME, |game| &game.identity.name),
        }
    }

    /// Whether a game is recognised by its signs: only when the recorder
    /// can record one without a detector. Today's app follows its known
    /// games only.
    fn recognises_games(&self) -> bool {
        self.recorder().capabilities().play_sessions
    }

    /// The games followed since the last call that the settings do not
    /// list. The app adds them to the settings, so each can be switched off.
    pub fn take_seen_games(&mut self) -> Vec<GameIdentity> {
        std::mem::take(&mut self.seen)
    }

    /// True if the followed game has a detector, so its matches are what is
    /// recorded.
    fn has_detector(&self) -> bool {
        matches!(self.running, Some(Followed::Known(game)) if self.detectors[game].is_some())
    }

    /// The game `app` is, if its signs say it is one.
    fn recognise(&mut self, app: &FrontApp) -> Option<GameIdentity> {
        let key = (app.pid, app.exe.clone());
        if self.passed_over.as_ref() == Some(&key) {
            return None;
        }
        let files = match &app.path {
            Some(path) => self.host.app_files(path),
            None => AppFiles::default(),
        };
        let windows = self.host.windows_folder();
        let game = recognise::recognise(app, &files, windows.as_deref());
        self.passed_over = game.is_none().then_some(key);
        game
    }

    /// The game that takes the followed game's place while that one still
    /// runs. Only a game without a detector gives way: to a game with a
    /// detector that has started, so none of its matches is missed, or to
    /// another game that is in front.
    fn second_game(&mut self, front: Option<&FrontApp>) -> Option<Followed> {
        if self.has_detector() {
            return None;
        }
        let host = &self.host;
        let with_detector = self.known.iter().position(|game| {
            game.detector.is_some() && host.is_process_running(&game.identity.process)
        });
        if let Some(game) = with_detector {
            return Some(Followed::Known(game));
        }
        let followed = self.followed()?;
        let app = front.filter(|app| !app.exe.eq_ignore_ascii_case(&followed.process))?;
        let known = self
            .known
            .iter()
            .position(|game| game.identity.process.eq_ignore_ascii_case(&app.exe));
        match known {
            Some(game) => Some(Followed::Known(game)),
            None if self.recognises_games() => self.recognise(app).map(Followed::Recognised),
            None => None,
        }
    }

    /// Starts following `game`.
    fn follow(&mut self, game: Followed) {
        self.running = Some(game);
        let Some(game) = self.followed().cloned() else {
            return;
        };
        self.session.on_game(&game);
        let listed = |process: &String| process.eq_ignore_ascii_case(&game.process);
        if self.settings.games.iter().any(|g| listed(&g.process))
            || self.reported.iter().any(listed)
        {
            return;
        }
        self.reported.push(game.process.to_string());
        self.seen.push(game);
    }

    /// The followed game closed or gave way to another.
    fn game_over(&mut self, now: Duration) {
        self.cleanup_at = Some(now + CLEANUP_DELAY);
        if let Some(Followed::Known(game)) = self.running
            && let Some(detector) = self.detectors[game].as_mut()
        {
            detector.game_closed();
        }
        self.running = None;
        self.in_front = false;
    }

    /// Asks which game is running and tells the session: a known game whose
    /// process exists or, failing that, the app in front if it is a game. A
    /// game with a detector is followed until it closes, whatever else
    /// starts or comes in front. A game without one is followed until it
    /// closes or a second game starts (see `second_game`).
    fn poll_processes(&mut self, now: Duration) {
        let front = self.host.front_app();
        let is_in_front = |game: &GameIdentity| {
            front
                .as_ref()
                .is_some_and(|app| app.exe.eq_ignore_ascii_case(&game.process))
        };
        if self.session.is_running() {
            if let Some(second) = self.second_game(front.as_ref()) {
                self.session.on_replaced();
                self.game_over(now);
                self.follow(second);
            }
        } else {
            let host = &self.host;
            let found = match game::running(self.known, |process| host.is_process_running(process))
            {
                Some(game) => Some(Followed::Known(game)),
                None if self.recognises_games() => front
                    .as_ref()
                    .and_then(|app| self.recognise(app))
                    .map(Followed::Recognised),
                None => None,
            };
            match found {
                Some(game) => self.follow(game),
                None => self.running = None,
            }
        }
        let host = &self.host;
        let running = self
            .followed()
            .is_some_and(|game| host.is_process_running(&game.process));
        self.in_front = running && self.followed().is_some_and(is_in_front);
        if self.session.on_running(running) {
            self.game_over(now);
        }
    }

    /// Starts the play session of a followed game without a detector once
    /// it is in front, and ends its recording when the settings stop
    /// allowing it.
    fn play_session(&mut self, now: Duration, wall: SystemTime) {
        if self.has_detector() || !self.recorder().capabilities().play_sessions {
            return;
        }
        let Some(game) = self.followed().cloned() else {
            return;
        };
        if !self.settings.record_play_sessions || !self.settings.records(&game.process) {
            if self.session.in_play_session() {
                log::info!(
                    "automatic recording was turned off for {}; saving its recording",
                    game.name
                );
                self.session.end_play_session();
            }
            return;
        }
        if self.session.in_play_session() || !self.in_front {
            return;
        }
        if self.folder.is_none() {
            if !self.warned_no_folder {
                self.warned_no_folder = true;
                log::warn!("no recordings folder is set; {} is not recorded", game.name);
            }
            return;
        }
        self.session.start_play_session(now, wall);
    }

    pub fn step(&mut self, now: Duration, wall: SystemTime) -> Status {
        self.session.recorder_mut().tick(now);
        self.follow_screenshot(now);
        self.take_up_folder();
        self.check_switch(now);
        if now >= self.next_process_poll {
            self.next_process_poll = now + PROCESS_POLL_INTERVAL;
            self.poll_processes(now);
        }

        let was_starting = self.session.phase() == Phase::Starting;
        if self.session.is_running() {
            let settings = &self.settings;
            self.session.config.automatic = self
                .followed()
                .is_none_or(|game| settings.records(&game.process));
            self.poll_detector(now, wall);
            self.play_session(now, wall);
        }
        // A recordable map has just loaded or a play session has just
        // started: make room before the recording starts.
        if !was_starting && self.session.phase() == Phase::Starting {
            self.next_reserve_check = now;
        }
        self.keep_reserve(now);
        self.watch_disk(now);
        self.session.tick(now);
        self.collect_saved();
        // Look back (#89): before instant replay is told anything.
        self.follow_look_back();
        self.keep_replay(now);
        // On disk (#82).
        self.look_after_replay_on_disk(wall);
        // A match may have just ended.
        self.take_up_folder();

        if self.cleanup_at.is_some_and(|at| now >= at) {
            self.cleanup_at = None;
            if let Some(folder) = self.folder.clone()
                && self.settings.retention_rule == RetentionRule::SizeCap
                && let Some(listed) = self.list_library(Path::new(&folder))
            {
                let cap = retention::gib_to_bytes(self.settings.max_size_gb);
                let provider = self.cloud_provider(Path::new(&folder));
                retention::enforce_size_cap(
                    Path::new(&folder),
                    scope(&listed, provider.zip(self.cloud.as_deref())),
                    cap,
                    self.session.recording_since(),
                );
            }
        }
        self.status()
    }

    /// The library's items for the retention rule to work on: `Some(None)`
    /// for today's app, whose rule works on the one folder instead, and
    /// `None` when the library cannot be listed now, so that nothing is
    /// deleted.
    fn list_library(&mut self, folder: &Path) -> Option<Option<Vec<Item>>> {
        let Some(list) = self.library.as_mut() else {
            // A recorder that files recordings by game shares its folder
            // with the user's own videos: without the library to say which
            // are the app's, no rule runs.
            return (!self.recorder().capabilities().game_folders).then_some(None);
        };
        let listed = list(folder);
        if listed.is_none() && !self.warned_library_unreadable {
            log::warn!(
                "the recordings folder could not be read; no recordings are deleted until it can be"
            );
        }
        self.warned_library_unreadable = listed.is_none();
        listed.map(Some)
    }

    /// Warns when the disk of a library's recordings folder is nearly
    /// full, whatever the retention rule: a recording that does not fit is
    /// lost.
    fn watch_disk(&mut self, now: Duration) {
        if self.library.is_none() || now < self.next_disk_watch {
            return;
        }
        self.next_disk_watch = now + RESERVE_CHECK_INTERVAL;
        let Some(folder) = self.folder.as_deref() else {
            return;
        };
        let Some(space) = self.host.disk_space(Path::new(folder)) else {
            return;
        };
        if self.low_disk.due(space.free, now) {
            log::warn!(
                "{} is nearly full: {} free. A recording that does not fit is lost, so free \
                 some space or lower the retention rule's limit",
                disk_name(folder),
                crate::library::size_text(space.free)
            );
        }
    }

    /// The recordings saved and named since the last call, each with what
    /// it is of, for the app to note in the library's index.
    pub fn take_saved_recordings(&mut self) -> Vec<Saved> {
        self.collect_saved();
        std::mem::take(&mut self.saved)
    }

    /// Under fill the disk, deletes the oldest recordings until the
    /// free-space reserve is free, once a minute or when asked for sooner.
    fn keep_reserve(&mut self, now: Duration) {
        if self.settings.retention_rule != RetentionRule::FillDisk {
            self.storage = None;
            self.warned_disk_unreadable = false;
            return;
        }
        if now < self.next_reserve_check {
            return;
        }
        self.next_reserve_check = now + RESERVE_CHECK_INTERVAL;
        let Some(folder) = self.folder.clone() else {
            self.storage = None;
            return;
        };
        let folder_path = Path::new(&folder);
        let disk = disk_name(&folder);
        let Some(space) = self.host.disk_space(folder_path) else {
            if !self.warned_disk_unreadable {
                self.warned_disk_unreadable = true;
                log::warn!(
                    "could not read the free space on {disk}; no recordings are deleted until it can be read"
                );
            }
            self.storage = None;
            return;
        };
        if self.warned_disk_unreadable {
            self.warned_disk_unreadable = false;
            log::info!("the free space on {disk} can be read again");
        }

        let manual = self.settings.manual_reserve_bytes(space.total);
        let Some(listed) = self.list_library(folder_path) else {
            self.storage = None;
            return;
        };
        let provider = self.cloud_provider(folder_path);
        let scope = scope(&listed, provider.zip(self.cloud.as_deref()));
        let reserve = manual.unwrap_or_else(|| retention::automatic_reserve(folder_path, scope));
        let outcome = retention::keep_reserve(
            folder_path,
            scope,
            space.free,
            reserve,
            self.session.recording_since(),
        );
        let short = outcome == ReserveOutcome::Short;
        let was_short = self.storage.as_ref().is_some_and(|s| s.short);
        if short && !was_short {
            log::warn!(
                "{disk} is short of its {} GB free-space reserve, and deleting every recording would not free it; the next recording may not fit",
                reserve.div_ceil(GIB)
            );
        } else if !short && was_short {
            log::info!("{disk} has its free-space reserve again");
        }
        let free = if space.free < reserve && !short {
            // Deleted something: show the space it freed.
            self.host
                .disk_space(folder_path)
                .map_or(space.free, |s| s.free)
        } else {
            space.free
        };
        self.storage = Some(Storage {
            disk,
            free_gb: whole_gb(free),
            total_gb: whole_gb(space.total),
            reserve_gb: u32::try_from(reserve.div_ceil(GIB)).unwrap_or(u32::MAX),
            automatic: manual.is_none(),
            short,
        });
    }

    /// Hands the running game's match events to the session. A game
    /// without a detector has none.
    fn poll_detector(&mut self, now: Duration, wall: SystemTime) {
        let Some(Followed::Known(game)) = self.running else {
            return;
        };
        let Some(detector) = self.detectors[game].as_mut() else {
            return;
        };
        let host = &self.host;
        let signals = Signals {
            game: &self.known[game].identity,
            settings: &self.settings,
            steam_root: &|| host.steam_root(),
        };
        for event in detector.poll(&signals, now) {
            // Without a folder a recording could be started but never
            // confirmed or stopped, so nothing is recorded at all.
            if self.folder.is_none() {
                if !self.warned_no_folder {
                    self.warned_no_folder = true;
                    log::warn!("no recordings folder is set; matches are not recorded");
                }
                continue;
            }
            self.session.on_event(event, now, wall);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::cell::{Cell, RefCell};
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::rc::Rc;

    use super::*;
    use crate::detector::deadlock;
    use crate::game::{DEADLOCK, GameIdentity};
    use crate::library::{self, Index, Kind};
    use crate::recorder::testing::{Call, FakeRecorder};
    use crate::recorder::{ReplayLengths, ReplayState};
    use crate::recording_name;
    use crate::settings::GameChoice;
    use crate::test_log;
    use crate::update;

    /// A disk of `total` bytes holding `other` bytes besides the recordings
    /// folder, or `None` for a disk that cannot be read.
    type FakeDisk = Rc<Cell<Option<(u64, u64)>>>;

    /// Deadlock, and a game without a detector.
    static KNOWN: &[KnownGame] = &[
        KnownGame {
            identity: DEADLOCK,
            detector: Some(deadlock::detector),
        },
        KnownGame {
            identity: GameIdentity {
                name: Cow::Borrowed("Plain"),
                process: Cow::Borrowed("plain.exe"),
                steam_app_id: None,
            },
            detector: None,
        },
    ];

    struct FakeHost {
        /// The process `running` is about.
        process: Rc<Cell<&'static str>>,
        running: Rc<Cell<bool>>,
        /// Processes that run besides that one.
        others: Rc<RefCell<Vec<&'static str>>>,
        front: FakeFront,
        switch_missing: Rc<Cell<bool>>,
        disk: FakeDisk,
    }

    /// The app in front with what its files say, and how often the files
    /// were read.
    #[derive(Default)]
    struct Front {
        app: Option<(FrontApp, AppFiles)>,
        files_read: u32,
    }

    type FakeFront = Rc<RefCell<Front>>;

    impl Host for FakeHost {
        fn is_process_running(&self, process: &str) -> bool {
            self.running.get() && process == self.process.get()
                || self.others.borrow().contains(&process)
        }

        fn front_app(&self) -> Option<FrontApp> {
            let front = self.front.borrow();
            front.app.as_ref().map(|(app, _)| app.clone())
        }

        fn app_files(&self, path: &str) -> AppFiles {
            let mut front = self.front.borrow_mut();
            front.files_read += 1;
            let (app, files) = front.app.as_ref().unwrap();
            assert_eq!(app.path.as_deref(), Some(path));
            files.clone()
        }

        fn windows_folder(&self) -> Option<String> {
            Some(r"C:\Windows".to_string())
        }

        fn overlay_switch_missing(&self) -> bool {
            self.switch_missing.get()
        }

        fn steam_root(&self) -> Option<PathBuf> {
            None
        }

        /// The free space follows what the recordings folder holds, so
        /// deleting a recording frees its size.
        fn disk_space(&self, folder: &Path) -> Option<DiskSpace> {
            let (total, other) = self.disk.get()?;
            let files = |folder: &Path| -> Vec<PathBuf> {
                let entries = fs::read_dir(folder).unwrap();
                entries.map(|e| e.unwrap().path()).collect()
            };
            // The folder's files and those of the games' folders.
            let recordings: u64 = files(folder)
                .into_iter()
                .flat_map(|path| {
                    if path.is_dir() {
                        files(&path)
                    } else {
                        vec![path]
                    }
                })
                .map(|path| path.metadata().unwrap().len())
                .sum();
            Some(DiskSpace {
                free: total.saturating_sub(other + recordings),
                total,
            })
        }
    }

    /// Always in the foreground; counts the times it was focused.
    struct FakeWindow {
        focuses: Rc<Cell<u32>>,
    }

    impl GameWindow for FakeWindow {
        fn follow(&mut self, _game: &GameIdentity) {}

        fn focus(&mut self) -> bool {
            self.focuses.set(self.focuses.get() + 1);
            true
        }

        fn is_foreground(&self) -> bool {
            true
        }
    }

    struct Fixture {
        engine: Engine<FakeRecorder, FakeWindow, FakeHost>,
        settings: Settings,
        process: Rc<Cell<&'static str>>,
        running: Rc<Cell<bool>>,
        others: Rc<RefCell<Vec<&'static str>>>,
        front: FakeFront,
        switch_missing: Rc<Cell<bool>>,
        disk: FakeDisk,
        focuses: Rc<Cell<u32>>,
        log: PathBuf,
        recordings: PathBuf,
        now: Duration,
        /// The library's index, for a fixture with game folders.
        index: Rc<RefCell<Index>>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new(with_folder: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let recordings = dir.path().join("recordings");
            fs::create_dir(&recordings).unwrap();
            let log = dir.path().join("console.log");
            fs::write(&log, "old session line\n").unwrap();
            let process = Rc::new(Cell::new("deadlock.exe"));
            let front = FakeFront::default();
            let running = Rc::new(Cell::new(false));
            let others = Rc::new(RefCell::new(Vec::new()));
            let switch_missing = Rc::new(Cell::new(false));
            let disk = Rc::new(Cell::new(Some((1000 * GIB, 0))));

            let host = FakeHost {
                process: process.clone(),
                running: running.clone(),
                others: others.clone(),
                front: front.clone(),
                switch_missing: switch_missing.clone(),
                disk: disk.clone(),
            };
            let focuses = Rc::new(Cell::new(0));
            let window = FakeWindow {
                focuses: focuses.clone(),
            };
            let mut recorder = FakeRecorder::new();
            recorder.capabilities.play_sessions = true;
            let mut engine = Engine::new(KNOWN, recorder, window, host);
            let settings = Settings {
                recordings_folder: with_folder.then(|| recordings.to_string_lossy().into()),
                console_log: Some(log.to_string_lossy().into()),
                stop_delay_seconds: 0,
                max_size_gb: 1.0,
                ..Settings::default()
            };
            engine.apply_settings(settings.clone());
            Self {
                engine,
                settings,
                process,
                running,
                others,
                front,
                switch_missing,
                disk,
                focuses,
                log,
                recordings,
                now: Duration::ZERO,
                index: Rc::new(RefCell::new(Index::in_memory())),
                _dir: dir,
            }
        }

        /// A fixture whose recorder saves each game's recordings in a
        /// folder of the game's own, as the built-in recorder does.
        fn with_game_folders() -> Self {
            let mut f = Self::new(true);
            f.engine.recorder_mut().capabilities.game_folders = true;
            let index = f.index.clone();
            f.engine
                .manage_library(move |root| library::items(root, &mut index.borrow_mut()).ok());
            f
        }

        /// Writes a recording the app made, as the library's index knows
        /// it, in a game's folder.
        fn recording_of(&self, game: &str, name: &str, gib: u64, age_hours: u64) -> PathBuf {
            let path = self.video_of(game, name, gib, age_hours);
            self.index.borrow_mut().made(&path, Kind::Recording);
            path
        }

        /// Marks a library item as kept, as the library page does.
        fn keep(&self, file: &Path) {
            self.index.borrow_mut().keep(file, true).unwrap();
        }

        /// Writes a video of `gib` GB in a game's folder, last modified
        /// `age_hours` ago.
        fn video_of(&self, game: &str, name: &str, gib: u64, age_hours: u64) -> PathBuf {
            fs::create_dir_all(self.recordings.join(game)).unwrap();
            self.video(&format!("{game}/{name}"), gib, age_hours)
        }

        /// The names of the files in a game's folder, each taken apart.
        fn recordings_of(&self, game: &str) -> Vec<recording_name::Named> {
            let Ok(entries) = fs::read_dir(self.recordings.join(game)) else {
                return Vec::new();
            };
            entries
                .map(|e| e.unwrap().path())
                .map(|path| {
                    assert_eq!(path.extension().unwrap(), "mp4");
                    let stem = path.file_stem().unwrap().to_str().unwrap();
                    recording_name::read(stem).unwrap_or_else(|| panic!("{stem:?}"))
                })
                .collect()
        }

        /// Advances by whole seconds, one step per second.
        fn run(&mut self, seconds: u64) -> Status {
            let mut status = self.engine.status();
            for _ in 0..seconds {
                self.now += STEP_INTERVAL;
                status = self.engine.step(self.now, SystemTime::now());
            }
            status
        }

        /// Changes the settings the way the shell does: handing the engine
        /// the whole new value before its next step.
        fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
            change(&mut self.settings);
            self.engine.apply_settings(self.settings.clone());
        }

        fn write_log(&self, text: &str) {
            let mut file = OpenOptions::new().append(true).open(&self.log).unwrap();
            file.write_all(text.as_bytes()).unwrap();
        }

        /// What the recorder was asked to do so far.
        fn calls(&self) -> Vec<Call> {
            self.engine.recorder().calls.clone()
        }

        /// Writes a video of `gib` GB, last modified `age_hours` ago.
        fn video(&self, name: &str, gib: u64, age_hours: u64) -> PathBuf {
            let path = self.recordings.join(name);
            let file = File::create(&path).unwrap();
            file.set_len(gib * GIB).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age_hours * 3600))
                .unwrap();
            path
        }

        /// Switches to fill the disk with a manual reserve of `reserve_gb`,
        /// on a 100 GB disk holding `other_gb` besides the recordings.
        fn fill_the_disk(&mut self, reserve_gb: f64, other_gb: u64) {
            self.disk.set(Some((100 * GIB, other_gb * GIB)));
            self.change_settings(|s| {
                s.retention_rule = RetentionRule::FillDisk;
                s.manual_reserve = true;
                s.reserve_gb = reserve_gb;
            });
        }

        /// Something other than a recording now takes `other_gb` of the disk.
        fn set_other_gb(&self, other_gb: u64) {
            self.disk.set(Some((100 * GIB, other_gb * GIB)));
        }
    }

    #[test]
    fn records_a_match_read_from_the_console_log() {
        let mut f = Fixture::new(true);
        assert_eq!(f.run(1).phase, Phase::Idle);

        f.running.set(true);
        assert_eq!(f.run(3).phase, Phase::GameRunning);

        f.write_log("Lobby 5 for Match 81038409 created\n[Client] Map: \"start\"\n");
        let status = f.run(2);
        assert_eq!(status.phase, Phase::Recording);
        assert_eq!(status.match_id.as_deref(), Some("81038409"));

        f.write_log("Lobby 5 for Match 81038409 destroyed\n");
        assert_eq!(f.run(1).phase, Phase::GameRunning);
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert!(f.recordings.join("81038409.mp4").exists());
    }

    #[test]
    fn a_match_recording_is_filed_in_its_games_folder_with_its_match_id() {
        let mut f = Fixture::with_game_folders();
        let before = SystemTime::now();
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 81038409 created\n[Client] Map: \"start\"\n");
        f.run(2);
        f.write_log("Lobby 5 for Match 81038409 destroyed\n");
        f.run(1);

        let [named] = &f.recordings_of("Deadlock")[..] else {
            panic!("expected one recording in Deadlock's folder");
        };
        assert_eq!(named.title, "Deadlock");
        assert_eq!(named.match_id.as_deref(), Some("81038409"));
        assert!(named.started.is_some());
        assert_eq!(named.part, 1);
        // Nothing is left in the recordings folder itself.
        let left: Vec<_> = fs::read_dir(&f.recordings).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");

        let [saved] = &f.engine.take_saved_recordings()[..] else {
            panic!("expected one saved recording");
        };
        assert!(saved.file.starts_with(f.recordings.join("Deadlock")));
        assert!(saved.file.exists());
        assert_eq!(saved.game.as_deref(), Some("Deadlock"));
        assert_eq!(saved.match_id.as_deref(), Some("81038409"));
        assert!(saved.started >= before && saved.started <= SystemTime::now());
        assert_eq!(f.engine.take_saved_recordings(), []);
    }

    #[test]
    fn a_play_session_is_filed_in_its_games_folder_under_the_game_and_its_start() {
        let mut f = Fixture::with_game_folders();
        play(&f, 7, MOLE, Some("Hollow Mole"));
        f.run(3);
        f.running.set(false);
        assert_eq!(f.run(6).phase, Phase::Idle);

        let [named] = &f.recordings_of("Hollow Mole")[..] else {
            panic!("expected one recording in Hollow Mole's folder");
        };
        assert_eq!(named.title, "Hollow Mole");
        assert_eq!(named.match_id, None);
        assert!(named.started.is_some());
        assert_eq!(
            f.engine.take_saved_recordings()[0].game.as_deref(),
            Some("Hollow Mole")
        );
    }

    /// Runs a game and closes it, then waits for the size cap to run.
    fn play_and_close(f: &mut Fixture) {
        f.running.set(true);
        f.run(3);
        f.running.set(false);
        f.run(6 + CLEANUP_DELAY.as_secs());
    }

    #[test]
    fn the_size_cap_runs_over_every_games_folder_after_the_game_closes() {
        let mut f = Fixture::with_game_folders();
        f.run(1);
        // The cap is 1 GB. The user's own videos are not the app's, even
        // one named as today's app names a recording.
        let old = f.recording_of("Hollow Mole", "Hollow Mole 2026-12-08 19-03-00.mp4", 1, 3);
        let new = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 1, 2);
        let own = f.video_of("Deadlock", "the pentakill.mp4", 1, 9);
        let theirs = f.video_of("Deadlock", "81038409.mp4", 1, 9);
        let wedding = f.video("wedding.mp4", 1, 9);

        play_and_close(&mut f);

        assert!(
            !old.exists(),
            "the oldest recording, in another game's folder"
        );
        assert!(new.exists());
        assert!(own.exists() && theirs.exists() && wedding.exists());
    }

    #[test]
    fn a_kept_item_is_neither_deleted_nor_counted_by_the_size_cap() {
        let mut f = Fixture::with_game_folders();
        f.run(1);
        // The cap is 1 GB.
        let kept = f.recording_of("Deadlock", "Deadlock 2026-12-07 20-00-00.mp4", 5, 9);
        let other = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 1, 2);
        f.keep(&kept);

        play_and_close(&mut f);

        assert!(kept.exists());
        assert!(other.exists(), "1 GB counts, which is not over the cap");
    }

    #[test]
    fn each_deletion_by_a_rule_is_for_good_and_written_to_the_activity() {
        let mut f = Fixture::with_game_folders();
        f.run(1);
        let old = f.recording_of("Hollow Mole", "Hollow Mole 2026-12-08 19-03-00.mp4", 1, 4);
        let mid = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 1, 3);
        f.recording_of("Deadlock", "Deadlock 2026-12-10 20-00-00.mp4", 1, 2);
        test_log::start();

        play_and_close(&mut f);

        assert!(!old.exists() && !mid.exists());
        let deleted: Vec<_> = test_log::lines(log::Level::Info)
            .into_iter()
            .filter(|line| line.contains("deleted"))
            .collect();
        assert_eq!(
            deleted,
            [
                r#"size cap: deleted "Hollow Mole 2026-12-08 19-03-00.mp4" (1.00 GB)"#,
                r#"size cap: deleted "Deadlock 2026-12-09 20-00-00.mp4" (1.00 GB)"#,
            ]
        );
    }

    #[test]
    fn fill_the_disk_works_across_every_games_folder() {
        let mut f = Fixture::with_game_folders();
        let old = f.recording_of("Hollow Mole", "Hollow Mole 2026-12-08 19-03-00.mp4", 4, 3);
        let new = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 2, 2);
        let own = f.video_of("Deadlock", "the pentakill.mp4", 1, 9);
        // 100 GB disk: 7 GB of videos and 90 of other things leave 3 free.
        f.fill_the_disk(2.0, 90);
        f.change_settings(|s| s.manual_reserve = false);

        let storage = f.run(1).storage.unwrap();

        // One and a half times Hollow Mole's 4 GB, the largest of any game.
        assert!(storage.automatic);
        assert_eq!(storage.reserve_gb, 6);
        assert!(!old.exists(), "deleted to free the reserve");
        assert!(new.exists());
        assert!(own.exists());
        assert_eq!(storage.free_gb, 7);
    }

    #[test]
    fn fill_the_disk_never_deletes_a_kept_item_or_another_programs_file() {
        let mut f = Fixture::with_game_folders();
        let kept = f.recording_of("Deadlock", "Deadlock 2026-12-07 20-00-00.mp4", 4, 9);
        f.keep(&kept);
        let own = f.video_of("Deadlock", "the pentakill.mp4", 4, 9);
        let recording = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 1, 2);
        // 9 GB of videos and 90 of other things leave 1 GB free of the 5
        // asked for. Only 1 GB may be deleted, which is not enough.
        f.fill_the_disk(5.0, 90);

        let storage = f.run(1).storage.unwrap();

        assert!(storage.short);
        assert!(kept.exists() && own.exists() && recording.exists());
    }

    #[test]
    fn no_rule_deletes_while_the_library_cannot_be_listed() {
        let mut f = Fixture::with_game_folders();
        let recording = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 4, 2);
        f.engine.manage_library(|_| None);
        f.fill_the_disk(50.0, 90);
        test_log::start();

        assert_eq!(f.run(1).storage, None);
        f.change_settings(|s| {
            s.retention_rule = RetentionRule::SizeCap;
            s.max_size_gb = 1.0;
        });
        play_and_close(&mut f);

        assert!(recording.exists());
        let warnings: Vec<_> = test_log::lines(log::Level::Warn)
            .into_iter()
            .filter(|line| line.contains("could not be read"))
            .collect();
        assert_eq!(warnings.len(), 1, "said once: {warnings:?}");
    }

    #[test]
    fn a_recorder_with_game_folders_and_no_library_runs_no_rule() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.game_folders = true;
        f.run(1);
        let video = f.video("wedding.mp4", 5, 9);

        play_and_close(&mut f);
        f.fill_the_disk(50.0, 90);
        f.run(1);

        assert!(video.exists());
    }

    /// The warnings about a nearly full disk logged since the capture
    /// started.
    fn low_disk_warnings() -> Vec<String> {
        test_log::lines(log::Level::Warn)
            .into_iter()
            .filter(|line| line.contains("nearly full"))
            .collect()
    }

    #[test]
    fn a_nearly_full_disk_is_warned_about_at_most_every_six_hours() {
        const SIX_HOURS: u64 = 6 * 60 * 60;
        let mut f = Fixture::with_game_folders();
        test_log::start();
        // 100 GB disk with 80 GB taken: nothing to say.
        f.set_other_gb(80);
        f.run(120);
        assert_eq!(low_disk_warnings(), [] as [&str; 0]);

        // 9 GB free, under either retention rule.
        f.set_other_gb(91);
        f.run(60);
        let warnings = low_disk_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("9.0 GB free"), "{warnings:?}");

        f.run(SIX_HOURS - 120);
        assert_eq!(low_disk_warnings().len(), 1, "not again inside six hours");
        f.run(180);
        assert_eq!(low_disk_warnings().len(), 2);
    }

    #[test]
    fn todays_app_is_not_warned_about_a_nearly_full_disk() {
        let mut f = Fixture::new(true);
        test_log::start();
        f.set_other_gb(99);

        f.run(120);

        assert_eq!(low_disk_warnings(), [] as [&str; 0]);
    }

    #[test]
    fn today_s_app_starts_out_waiting_for_deadlock() {
        assert_eq!(Status::waiting_for("Deadlock").label, "Waiting for Deadlock");
        assert_eq!(Status::idle().label, "Waiting for a game");
    }

    #[test]
    fn a_game_without_a_detector_runs_but_has_no_matches() {
        let mut f = Fixture::new(true);
        assert_eq!(f.run(1).label, "Waiting for a game");

        f.process.set("plain.exe");
        f.running.set(true);
        let status = f.run(3);
        assert_eq!(status.phase, Phase::GameRunning);
        assert_eq!(status.label, "Plain is running");

        f.write_log("Lobby 5 for Match 81038409 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::GameRunning);
        assert_eq!(f.calls(), []);

        f.running.set(false);
        assert_eq!(f.run(6).phase, Phase::Idle);
    }

    #[test]
    fn follows_the_running_game_until_it_closes() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        assert_eq!(f.run(3).label, "Deadlock is running");

        // Deadlock closes and the other game is found on the same poll.
        f.process.set("plain.exe");
        assert_eq!(f.run(3).label, "Deadlock is running", "one missed poll");
        assert_eq!(f.run(3).phase, Phase::Idle);
        assert_eq!(f.run(3).label, "Plain is running");
    }

    /// Puts a made-up app in front.
    fn put_in_front(f: &Fixture, pid: u32, path: &str, product: Option<&str>) {
        let app = FrontApp {
            pid,
            exe: path.rsplit('\\').next().unwrap().to_string(),
            path: Some(path.to_string()),
            window_title: None,
        };
        let files = AppFiles {
            product_name: product.map(str::to_string),
            ..AppFiles::default()
        };
        f.front.borrow_mut().app = Some((app, files));
    }

    const MOLE: &str = r"D:\SteamLibrary\steamapps\common\HollowMole\mole.exe";
    const BROWSER: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";

    #[test]
    fn recognises_a_game_in_front_and_names_it() {
        let mut f = Fixture::new(true);
        f.change_settings(|s| s.record_play_sessions = false);
        assert_eq!(f.run(1).label, "Waiting for a game");

        put_in_front(&f, 7, MOLE, Some("Hollow Mole"));
        f.process.set("mole.exe");
        f.running.set(true);
        let status = f.run(3);
        assert_eq!(status.phase, Phase::GameRunning);
        assert_eq!(status.label, "Hollow Mole is running");
        assert_eq!(
            crate::tray::tooltip(&status),
            "ShadowPlay Recorder: Hollow Mole is running"
        );

        f.running.set(false);
        let status = f.run(6);
        assert_eq!(status.phase, Phase::Idle);
        assert_eq!(status.label, "Waiting for a game");
    }

    #[test]
    fn a_recognised_game_is_followed_while_another_app_is_in_front() {
        let mut f = Fixture::new(true);
        f.change_settings(|s| s.record_play_sessions = false);
        put_in_front(&f, 7, MOLE, None);
        f.process.set("mole.exe");
        f.running.set(true);
        assert_eq!(f.run(3).label, "HollowMole is running");

        put_in_front(&f, 8, BROWSER, None);
        assert_eq!(f.run(9).label, "HollowMole is running");
    }

    #[test]
    fn ignores_an_app_that_is_not_a_game() {
        let mut f = Fixture::new(true);
        put_in_front(&f, 8, BROWSER, None);
        f.process.set("chrome.exe");
        f.running.set(true);
        let status = f.run(9);
        assert_eq!(status.phase, Phase::Idle);
        assert_eq!(status.label, "Waiting for a game");
    }

    #[test]
    fn reads_an_apps_files_once_while_it_stays_in_front() {
        let mut f = Fixture::new(true);
        f.change_settings(|s| s.record_play_sessions = false);
        put_in_front(&f, 9, r"C:\Program Files\Sums\sums.exe", None);
        f.run(9);
        assert_eq!(f.front.borrow().files_read, 1);

        // Windows gave the same process id to another run of another app.
        put_in_front(&f, 9, MOLE, None);
        f.process.set("mole.exe");
        f.running.set(true);
        assert_eq!(f.run(3).label, "HollowMole is running");
        assert_eq!(f.front.borrow().files_read, 2);
    }

    #[test]
    fn a_known_game_is_followed_before_the_game_in_front() {
        let mut f = Fixture::new(true);
        put_in_front(&f, 7, MOLE, None);
        f.running.set(true);
        assert_eq!(f.run(3).label, "Deadlock is running");

        f.write_log("Lobby 5 for Match 81038409 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);
    }

    /// Starts a made-up game and puts it in front.
    fn play(f: &Fixture, pid: u32, path: &'static str, product: Option<&str>) {
        put_in_front(f, pid, path, product);
        f.process.set(path.rsplit('\\').next().unwrap());
        f.running.set(true);
    }

    const HEROES: &str = r"D:\Epic Games\Heroes\heroes.exe";

    #[test]
    fn records_a_play_session_from_the_game_in_front_until_it_closes() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, Some("Hollow Mole"));

        let status = f.run(1);
        assert_eq!(status.phase, Phase::Starting);
        assert_eq!(status.label, "Starting the recording of Hollow Mole");
        let status = f.run(2);
        assert_eq!(status.phase, Phase::Recording);
        assert_eq!(status.label, "Recording Hollow Mole");
        assert_eq!(status.match_id, None);

        // Hours later the game closes.
        f.run(3600);
        assert_eq!(f.calls(), [Call::Start]);
        f.running.set(false);
        assert_eq!(f.run(6).phase, Phase::Idle);
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert!(f.recordings.join("Hollow Mole.mp4").exists());
    }

    #[test]
    fn a_game_that_is_not_in_front_is_not_recorded_until_it_is() {
        let mut f = Fixture::new(true);
        // The known game without a detector is found by its process while
        // the player is still in the browser.
        put_in_front(&f, 8, BROWSER, None);
        f.process.set("plain.exe");
        f.running.set(true);
        let status = f.run(9);
        assert_eq!(status.label, "Plain is running");
        assert_eq!(f.calls(), []);

        put_in_front(&f, 9, r"C:\Games\Plain\plain.exe", None);
        assert_eq!(f.run(5).label, "Recording Plain");
    }

    #[test]
    fn a_start_the_recorder_tries_again_is_waited_for_as_for_a_match() {
        let mut f = Fixture::new(true);
        // The recorder's first tries fail; it starts inside its start
        // window.
        f.engine.recorder_mut().slow_start = 60;
        play(&f, 7, MOLE, None);

        assert_eq!(f.run(60).label, "Starting the recording of HollowMole");
        assert_eq!(f.run(3).label, "Recording HollowMole");
        assert_eq!(f.calls(), [Call::Start], "the retries are the recorder's");
    }

    #[test]
    fn a_play_session_whose_recording_never_starts_is_not_recorded() {
        let mut f = Fixture::new(true);
        // The recorder tries for its start window and then gives up.
        f.engine.recorder_mut().starts = false;
        play(&f, 7, MOLE, None);

        let status = f.run(4);
        assert_eq!(status.phase, Phase::GameRunning);
        assert_eq!(status.label, "HollowMole is running");
        f.run(60);
        assert_eq!(f.calls(), [Call::Start], "asked for once a play session");

        f.running.set(false);
        f.run(6);
        assert_eq!(f.calls(), [Call::Start]);
        assert_eq!(fs::read_dir(&f.recordings).unwrap().count(), 0);
    }

    #[test]
    fn a_play_session_recording_that_ends_by_itself_is_saved_and_started_again() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(3).phase, Phase::Recording);

        f.engine.recorder_mut().end_recording();
        assert_eq!(f.run(1).phase, Phase::Starting);
        assert!(f.recordings.join("HollowMole.mp4").exists());
        assert_eq!(f.run(2).phase, Phase::Recording);

        f.running.set(false);
        f.run(6);
        assert!(f.recordings.join("HollowMole (2).mp4").exists());
        assert_eq!(
            f.calls(),
            [Call::Start, Call::Stop, Call::Start, Call::Stop]
        );
    }

    #[test]
    fn alt_tab_away_and_back_does_not_end_the_play_session() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(3).phase, Phase::Recording);

        put_in_front(&f, 8, BROWSER, None);
        assert_eq!(f.run(30).label, "Recording HollowMole");
        f.front.borrow_mut().app = None;
        assert_eq!(f.run(30).phase, Phase::Recording);
        put_in_front(&f, 7, MOLE, None);
        assert_eq!(f.run(30).phase, Phase::Recording);

        assert_eq!(f.calls(), [Call::Start], "one recording all along");
    }

    #[test]
    fn starting_a_second_game_ends_the_first_ones_recording() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(3).label, "Recording HollowMole");

        // The first game stays open behind the second.
        f.others.borrow_mut().push("heroes.exe");
        put_in_front(&f, 9, HEROES, None);
        let status = f.run(3);
        assert!(f.recordings.join("HollowMole.mp4").exists());
        assert_eq!(status.label, "Recording Heroes");
        assert_eq!(f.calls(), [Call::Start, Call::Stop, Call::Start]);

        // The second closes; the first is in front again and gets a new
        // play session.
        f.others.borrow_mut().clear();
        put_in_front(&f, 7, MOLE, None);
        assert_eq!(f.run(3).label, "Recording HollowMole");
        assert!(f.recordings.join("Heroes.mp4").exists());
    }

    #[test]
    fn a_game_with_a_detector_that_starts_ends_the_play_session() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(3).phase, Phase::Recording);

        // Deadlock starts behind the game: its matches must not be missed.
        f.others.borrow_mut().push("deadlock.exe");
        let status = f.run(3);
        assert_eq!(status.label, "Deadlock is running");
        assert!(f.recordings.join("HollowMole.mp4").exists());

        f.write_log("Lobby 5 for Match 81038409 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).label, "Recording match 81038409");
    }

    #[test]
    fn a_game_with_a_detector_is_followed_whatever_game_comes_in_front() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        assert_eq!(f.run(3).label, "Deadlock is running");

        f.others.borrow_mut().push("mole.exe");
        put_in_front(&f, 7, MOLE, None);
        assert_eq!(f.run(9).label, "Deadlock is running");
        assert_eq!(f.calls(), []);
    }

    #[test]
    fn no_play_session_is_recorded_while_the_setting_is_off() {
        let mut f = Fixture::new(true);
        f.change_settings(|s| s.record_play_sessions = false);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(9).label, "HollowMole is running");
        assert_eq!(f.calls(), []);

        // Matches are still recorded.
        f.others.borrow_mut().push("deadlock.exe");
        f.run(3);
        f.write_log("Lobby 5 for Match 1 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);
    }

    #[test]
    fn turning_the_setting_on_records_the_game_in_front() {
        let mut f = Fixture::new(true);
        f.change_settings(|s| s.record_play_sessions = false);
        play(&f, 7, MOLE, None);
        f.run(9);

        f.change_settings(|s| s.record_play_sessions = true);
        assert_eq!(f.run(3).phase, Phase::Recording);
    }

    fn switch_off(f: &mut Fixture, name: &str, process: &str) {
        f.change_settings(|s| {
            s.games.push(GameChoice {
                name: name.into(),
                process: process.into(),
                record: false,
            });
        });
    }

    #[test]
    fn a_game_switched_off_is_never_recorded() {
        let mut f = Fixture::new(true);
        switch_off(&mut f, "HollowMole", "mole.exe");
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(9).label, "HollowMole is running");
        assert_eq!(f.calls(), []);

        // Another game still is.
        f.others.borrow_mut().push("heroes.exe");
        put_in_front(&f, 9, HEROES, None);
        assert_eq!(f.run(5).label, "Recording Heroes");
    }

    #[test]
    fn a_match_of_a_game_switched_off_is_not_recorded() {
        let mut f = Fixture::new(true);
        switch_off(&mut f, "Deadlock", "deadlock.exe");
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 1 created\n[Client] Map: \"start\"\n");
        let status = f.run(3);
        assert_eq!(status.label, "In match 1, not recording");
        f.write_log("Lobby 5 for Match 1 destroyed\n");
        f.run(2);
        assert_eq!(f.calls(), []);
    }

    #[test]
    fn switching_a_game_off_during_its_play_session_saves_the_recording() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(3).phase, Phase::Recording);

        switch_off(&mut f, "HollowMole", "mole.exe");
        assert_eq!(f.run(1).label, "HollowMole is running");
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert!(f.recordings.join("HollowMole.mp4").exists());
    }

    #[test]
    fn a_recorder_without_play_sessions_waits_for_deadlock_and_follows_no_other_game() {
        // Today's app, with ShadowPlay: nothing a player sees changes.
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.play_sessions = false;
        assert_eq!(f.run(1).label, "Waiting for Deadlock");

        play(&f, 7, MOLE, Some("Hollow Mole"));
        let status = f.run(9);
        assert_eq!(status.phase, Phase::Idle);
        assert_eq!(status.label, "Waiting for Deadlock");
        assert_eq!(f.calls(), []);
        assert!(f.engine.take_seen_games().is_empty());

        // Deadlock is followed as always.
        f.process.set("deadlock.exe");
        f.running.set(true);
        assert_eq!(f.run(3).label, "Deadlock is running");
    }

    #[test]
    fn no_play_session_is_recorded_without_a_recordings_folder() {
        let mut f = Fixture::new(false);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(9).phase, Phase::GameRunning);
        assert_eq!(f.calls(), []);
    }

    #[test]
    fn each_game_is_reported_as_seen_when_it_is_first_followed() {
        let mut f = Fixture::new(true);
        f.run(3);
        assert!(f.engine.take_seen_games().is_empty());

        play(&f, 7, MOLE, Some("Hollow Mole"));
        f.run(3);
        let seen = f.engine.take_seen_games();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (&*seen[0].name, &*seen[0].process),
            ("Hollow Mole", "mole.exe")
        );
        f.run(9);
        assert!(f.engine.take_seen_games().is_empty(), "reported once");

        // Once it is listed in the settings it is not reported again.
        f.running.set(false);
        f.run(6);
        f.change_settings(|s| {
            s.add_game(&seen[0]);
        });
        f.running.set(true);
        f.run(3);
        assert!(f.engine.take_seen_games().is_empty());
    }

    #[test]
    fn quitting_during_a_play_session_saves_its_recording() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(3).phase, Phase::Recording);

        f.engine.quit();
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert!(f.recordings.join("HollowMole.mp4").exists());
    }

    #[test]
    fn fill_the_disk_never_deletes_the_play_session_being_recorded() {
        let mut f = Fixture::new(true);
        f.fill_the_disk(4.0, 50);
        play(&f, 7, MOLE, None);
        assert_eq!(f.run(3).phase, Phase::Recording);
        let in_progress = f.recordings.join(FakeRecorder::IN_PROGRESS);
        File::options()
            .write(true)
            .open(&in_progress)
            .unwrap()
            .set_len(3 * GIB)
            .unwrap();
        f.set_other_gb(95);

        let storage = f.run(RESERVE_CHECK_INTERVAL.as_secs()).storage.unwrap();
        assert!(storage.short);
        assert!(in_progress.exists());
    }

    #[test]
    fn uses_changed_settings_without_a_restart() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 1 created\n[Client] Map: \"start\"\n");
        f.run(2);
        f.write_log("Lobby 5 for Match 1 destroyed\n");
        f.run(1);
        assert_eq!(f.focuses.get(), 1);
        assert!(f.recordings.join("1.mp4").exists());

        // The player moves the recordings folder, lengthens the stop delay
        // and turns focusing off while the app keeps running.
        let moved = f.recordings.parent().unwrap().join("moved");
        fs::create_dir(&moved).unwrap();
        f.change_settings(|s| {
            s.recordings_folder = Some(moved.to_string_lossy().into());
            s.stop_delay_seconds = 5;
            s.focus_on_match_start = false;
        });

        f.write_log("Lobby 6 for Match 2 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);
        assert_eq!(f.focuses.get(), 1, "focusing is off now");

        f.write_log("Lobby 6 for Match 2 destroyed\n");
        assert_eq!(f.run(5).phase, Phase::Finishing);
        assert_eq!(f.calls().last(), Some(&Call::Start));
        assert_eq!(f.run(1).phase, Phase::GameRunning);
        assert_eq!(f.calls().last(), Some(&Call::Stop));
        assert!(moved.join("2.mp4").exists());
        assert!(!f.recordings.join("2.mp4").exists());
    }

    #[test]
    fn quitting_mid_match_stops_and_names_the_recording() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 7 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);

        f.engine.quit();
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert!(f.recordings.join("7.mp4").exists());
    }

    #[test]
    fn quitting_during_the_stop_delay_sends_the_stop_now() {
        let mut f = Fixture::new(true);
        f.change_settings(|s| s.stop_delay_seconds = 30);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 7 created\n[Client] Map: \"start\"\n");
        f.run(2);
        f.write_log("Lobby 5 for Match 7 destroyed\n");
        assert_eq!(f.run(1).phase, Phase::Finishing);

        f.engine.quit();
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert!(f.recordings.join("7.mp4").exists());
    }

    #[test]
    fn quitting_out_of_a_match_sends_nothing() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        assert_eq!(f.run(3).phase, Phase::GameRunning);
        f.engine.quit();
        assert!(f.calls().is_empty());
    }

    #[test]
    fn a_folder_change_mid_match_waits_for_the_match_to_end() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 1 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);

        // The player picks another folder while the recorder still records
        // into the old one.
        let moved = f.recordings.parent().unwrap().join("moved");
        fs::create_dir(&moved).unwrap();
        f.change_settings(|s| s.recordings_folder = Some(moved.to_string_lossy().into()));
        f.write_log("Lobby 5 for Match 1 destroyed\n");
        assert_eq!(f.run(1).phase, Phase::GameRunning);
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert!(
            f.recordings.join("1.mp4").exists(),
            "named in the old folder"
        );

        // The next match uses the new folder.
        f.write_log("Lobby 6 for Match 2 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);
        f.write_log("Lobby 6 for Match 2 destroyed\n");
        f.run(1);
        assert!(moved.join("2.mp4").exists());
    }

    #[test]
    fn asks_for_the_window_once_when_the_debug_switch_disappears() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().checks = &[RecorderCheck::Overlay];
        f.run(SWITCH_CHECK_INTERVAL.as_secs() + 1);
        assert!(!f.engine.take_window_request(), "the switch is there");

        // An NVIDIA App update removes the switch while the app runs.
        f.switch_missing.set(true);
        f.run(SWITCH_CHECK_INTERVAL.as_secs());
        assert!(f.engine.take_window_request());
        assert!(!f.engine.take_window_request(), "asked once");
        f.run(SWITCH_CHECK_INTERVAL.as_secs() * 2);
        assert!(
            !f.engine.take_window_request(),
            "still missing, not asked again"
        );

        // Fixed, then removed again by the next update.
        f.switch_missing.set(false);
        f.run(SWITCH_CHECK_INTERVAL.as_secs());
        f.switch_missing.set(true);
        f.run(SWITCH_CHECK_INTERVAL.as_secs());
        assert!(f.engine.take_window_request());
    }

    #[test]
    fn a_recorder_that_does_not_use_the_overlay_never_asks_about_its_switch() {
        let mut f = Fixture::new(true);
        f.run(SWITCH_CHECK_INTERVAL.as_secs() + 1);

        f.switch_missing.set(true);
        f.run(SWITCH_CHECK_INTERVAL.as_secs() * 2);

        assert!(!f.engine.take_window_request());
    }

    #[test]
    fn the_recorder_is_ticked_on_every_step_in_a_match_or_not() {
        let mut f = Fixture::new(true);

        f.run(4);

        assert_eq!(f.engine.recorder().ticks, 4);
    }

    #[test]
    fn a_recording_that_ends_by_itself_is_named_and_the_match_recorded_on() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 7 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(3).phase, Phase::Recording);

        f.engine.recorder_mut().end_recording();
        assert_eq!(f.run(1).phase, Phase::Starting);

        assert!(f.recordings.join("7.mp4").exists());
        assert_eq!(f.run(2).phase, Phase::Recording);
        assert_eq!(f.calls(), [Call::Start, Call::Stop, Call::Start]);
    }

    #[test]
    fn a_switch_missing_at_startup_is_left_to_the_startup_check() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().checks = &[RecorderCheck::Overlay];
        f.switch_missing.set(true);
        f.run(SWITCH_CHECK_INTERVAL.as_secs() * 2);
        assert!(!f.engine.take_window_request());
    }

    #[test]
    fn records_nothing_without_a_recordings_folder() {
        let mut f = Fixture::new(false);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 1 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(3).phase, Phase::GameRunning);
        assert!(f.calls().is_empty());
    }

    #[test]
    fn applies_the_size_cap_after_the_game_closes() {
        let mut f = Fixture::new(true);
        f.run(1);
        let old = f.recordings.join("old.mp4");
        let new = f.recordings.join("new.mp4");
        for (path, age_hours) in [(&old, 2), (&new, 1)] {
            let file = File::create(path).unwrap();
            file.set_len(700 * 1024 * 1024).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age_hours * 3600))
                .unwrap();
        }

        f.running.set(true);
        f.run(3);
        f.running.set(false);
        f.run(6);
        assert!(
            old.exists(),
            "the cap waits out the delay after the game closes"
        );
        f.run(CLEANUP_DELAY.as_secs());
        assert!(!old.exists());
        assert!(new.exists());
    }

    #[test]
    fn fill_the_disk_keeps_the_reserve_free_every_minute() {
        let mut f = Fixture::new(true);
        let old = f.video("1.mp4", 1, 3);
        let mid = f.video("2.mp4", 1, 2);
        f.fill_the_disk(2.0, 95);
        let storage = f.run(1).storage.unwrap();
        assert_eq!(
            (storage.free_gb, storage.total_gb, storage.reserve_gb),
            (3, 100, 2)
        );
        assert!(!storage.automatic);
        assert!(old.exists() && mid.exists(), "3 GB free covers the reserve");

        // A Steam download takes 2 GB more between checks.
        f.set_other_gb(97);
        f.run(RESERVE_CHECK_INTERVAL.as_secs() - 1);
        assert!(old.exists(), "not checked again before the minute is up");
        let storage = f.run(1).storage.unwrap();
        assert!(!old.exists());
        assert!(mid.exists());
        assert_eq!(storage.free_gb, 2);
        assert!(!storage.short);
    }

    #[test]
    fn fill_the_disk_makes_room_as_a_recordable_map_loads() {
        let mut f = Fixture::new(true);
        let old = f.video("1.mp4", 1, 3);
        f.fill_the_disk(2.0, 90);
        f.run(1);
        f.running.set(true);
        f.run(3);

        f.set_other_gb(98);
        f.write_log("Lobby 5 for Match 9 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);
        assert!(!old.exists(), "deleted well before the minute's check");
        assert!(f.recordings.join(FakeRecorder::IN_PROGRESS).exists());
    }

    #[test]
    fn fill_the_disk_never_deletes_the_recording_in_progress() {
        let mut f = Fixture::new(true);
        let old = f.video("1.mp4", 1, 3);
        f.fill_the_disk(4.0, 50);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 9 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);
        // The recording grows to 3 GB while the disk fills up.
        let in_progress = f.recordings.join(FakeRecorder::IN_PROGRESS);
        File::options()
            .write(true)
            .open(&in_progress)
            .unwrap()
            .set_len(3 * GIB)
            .unwrap();
        f.set_other_gb(94);

        // 2 GB free; deleting the old recording would only make it 3 GB.
        let storage = f.run(RESERVE_CHECK_INTERVAL.as_secs()).storage.unwrap();
        assert!(storage.short);
        assert!(
            old.exists(),
            "nothing is deleted when it would not be enough"
        );
        assert!(in_progress.exists());

        // The download is cleaned up; the reserve can be kept again.
        f.set_other_gb(93);
        let storage = f.run(RESERVE_CHECK_INTERVAL.as_secs()).storage.unwrap();
        assert!(!storage.short);
        assert!(!old.exists());
        assert!(in_progress.exists());
    }

    #[test]
    fn fill_the_disk_deletes_nothing_when_the_disk_cannot_be_read() {
        let mut f = Fixture::new(true);
        let old = f.video("1.mp4", 1, 3);
        f.fill_the_disk(2.0, 99);
        f.disk.set(None);
        assert_eq!(f.run(1).storage, None);
        assert!(old.exists());

        f.set_other_gb(98);
        f.run(RESERVE_CHECK_INTERVAL.as_secs());
        assert!(!old.exists(), "checked again once the disk can be read");
    }

    #[test]
    fn fill_the_disk_starts_with_the_automatic_reserve() {
        let mut f = Fixture::new(true);
        f.fill_the_disk(2.0, 0);
        f.change_settings(|s| s.manual_reserve = false);
        let storage = f.run(1).storage.unwrap();
        assert!(storage.automatic);
        assert_eq!(storage.reserve_gb, 30);
    }

    #[test]
    fn fill_the_disk_replaces_the_size_cap() {
        let mut f = Fixture::new(true);
        let old = f.video("1.mp4", 1, 2);
        let new = f.video("2.mp4", 1, 1);
        f.fill_the_disk(2.0, 0);
        f.running.set(true);
        f.run(3);
        f.running.set(false);
        f.run(6 + CLEANUP_DELAY.as_secs());
        assert!(old.exists() && new.exists(), "2 GB is over the 1 GB cap");

        // Back on the size cap, the status no longer shows the disk.
        f.change_settings(|s| s.retention_rule = RetentionRule::SizeCap);
        assert_eq!(f.run(1).storage, None);
    }

    #[test]
    fn names_the_disk_of_a_folder() {
        assert_eq!(disk_name(r"d:\Videos\NVIDIA"), "D:");
        assert_eq!(disk_name(r"\\nas\videos\NVIDIA"), r"\\nas\videos");
        assert_eq!(disk_name("/Users/me"), "/Users/me");
    }

    #[test]
    fn a_test_recording_names_the_file_it_recorded() {
        let mut f = Fixture::new(true);
        f.run(1);
        let recording = f.engine.test_recording(|_| {}).unwrap();
        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert_eq!(
            Path::new(&recording),
            f.recordings.join(FakeRecorder::IN_PROGRESS)
        );
    }

    #[test]
    fn no_update_installs_while_a_test_recording_runs() {
        let mut f = Fixture::new(true);
        assert!(update::may_install(&f.run(1)));
        let mut reported = Vec::new();
        f.engine
            .test_recording(|status| reported.push(status.clone()))
            .unwrap();
        let [during, after] = reported.as_slice() else {
            panic!("expected a status as the test starts and one as it ends: {reported:?}");
        };
        assert_eq!(during.phase, Phase::Idle);
        assert!(during.test_recording_running);
        assert!(!update::may_install(during));
        assert!(!after.test_recording_running);
        assert!(update::may_install(after));
    }

    #[test]
    fn a_test_recording_is_refused_during_a_match() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        f.run(3);
        f.write_log("Lobby 5 for Match 1 created\n[Client] Map: \"start\"\n");
        assert_eq!(f.run(2).phase, Phase::Recording);
        let sent = f.calls().len();

        assert_eq!(
            f.engine.test_recording(|_| {}),
            Err(TestRecordingError::Busy {
                phase: Phase::Recording
            })
        );
        assert_eq!(f.calls().len(), sent, "the test recorded nothing");
    }

    #[test]
    fn a_test_recording_runs_while_the_game_is_out_of_a_match() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        assert_eq!(f.run(3).phase, Phase::GameRunning);
        assert!(f.engine.test_recording(|_| {}).is_ok());
    }

    #[test]
    fn a_test_recording_needs_a_recordings_folder() {
        let mut f = Fixture::new(false);
        f.run(1);
        assert_eq!(
            f.engine.test_recording(|_| {}),
            Err(TestRecordingError::NoRecordingsFolder)
        );
        assert!(f.calls().is_empty());
    }

    #[test]
    fn a_test_recording_reports_why_the_recorder_failed() {
        let mut f = Fixture::new(true);
        let failure = TestRecordingError::StartRejected {
            detail: "busy".into(),
        };
        f.engine.recorder_mut().test_failure = Some(failure.clone());
        assert_eq!(f.engine.test_recording(|_| {}), Err(failure));
    }

    #[test]
    fn the_record_key_starts_and_stops_a_recording_with_no_game_running() {
        let mut f = Fixture::new(true);
        f.run(2);

        f.engine.act(Action::Record, f.now, SystemTime::now());
        let status = f.run(3);

        assert_eq!(status.phase, Phase::Recording);
        assert_eq!(status.label, "Recording");
        assert!(!status.test_recording_allowed);

        f.engine.act(Action::Record, f.now, SystemTime::now());

        assert_eq!(f.calls(), [Call::Start, Call::Stop]);
        assert_eq!(f.engine.status().phase, Phase::Idle);
        let saved: Vec<_> = fs::read_dir(&f.recordings).unwrap().collect();
        assert_eq!(saved.len(), 1, "one named recording");
    }

    #[test]
    fn the_record_key_records_nothing_without_a_recordings_folder() {
        let mut f = Fixture::new(false);
        f.run(2);

        f.engine.act(Action::Record, f.now, SystemTime::now());

        assert_eq!(f.calls(), []);
        assert_eq!(f.run(2).phase, Phase::Idle);
    }

    #[test]
    fn a_recording_by_hand_outlasts_a_match_and_is_not_called_the_match_s() {
        let mut f = Fixture::new(true);
        f.running.set(true);
        f.run(4);
        f.engine.act(Action::Record, f.now, SystemTime::now());
        f.run(3);

        f.write_log("Lobby 5 for Match 77 created\n[Client] Map: \"start\"\n");
        let status = f.run(3);
        assert_eq!(status.label, "Recording");
        assert_eq!(status.match_id, None);
        f.write_log("Lobby 5 for Match 77 destroyed\n");
        f.run(5);
        f.running.set(false);
        let status = f.run(10);

        assert_eq!(f.calls(), [Call::Start], "nothing cut it");
        assert_eq!(status.phase, Phase::Recording);
    }

    #[test]
    fn the_status_says_when_the_recording_is_paused() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.pause = true;
        f.engine.act(Action::Record, f.now, SystemTime::now());
        f.run(3);

        f.engine
            .act(Action::PauseRecording, f.now, SystemTime::now());
        assert_eq!(f.run(1).label, "Recording, paused");

        f.engine
            .act(Action::PauseRecording, f.now, SystemTime::now());
        assert_eq!(f.run(1).label, "Recording");
        assert_eq!(f.calls(), [Call::Start, Call::Pause, Call::Resume]);
    }

    #[test]
    fn a_marked_moment_is_handed_over_with_the_recording_once_it_is_saved() {
        let mut f = Fixture::new(true);
        f.engine.act(Action::Record, f.now, SystemTime::now());
        // The fake recorder's recording runs from the second step on.
        f.run(12);

        f.engine.act(Action::Mark, f.now, SystemTime::now());
        f.run(5);
        f.engine.act(Action::Record, f.now, SystemTime::now());

        let file = fs::read_dir(&f.recordings)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let saved = f.engine.take_saved_recordings();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].file, file);
        assert_eq!(saved[0].marks, [Duration::from_secs(10)]);
    }

    // Screenshots (#83).

    /// An engine whose recorder takes screenshots and whose clock shows
    /// 14:03:22 on 10 December 2026.
    fn with_screenshots() -> Fixture {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.screenshots = true;
        f.engine.session_mut().clock = || platform::LocalTime {
            year: 2026,
            month: 12,
            day: 10,
            hour: 14,
            minute: 3,
            second: 22,
        };
        f
    }

    fn shoot(f: &mut Fixture) {
        f.engine.act(Action::Screenshot, f.now, SystemTime::now());
    }

    fn names(f: &Fixture) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(&f.recordings)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_screenshot_is_a_png_in_the_recordings_folder_named_for_when_it_was_taken() {
        let mut f = with_screenshots();
        f.run(2);

        shoot(&mut f);
        f.run(1);

        let file = f.recordings.join("Screenshot 2026-12-10 14.03.22.png");
        assert_eq!(
            f.engine.take_screenshots(),
            [Screenshot {
                file,
                silent: false
            }]
        );
        assert_eq!(names(&f), ["Screenshot 2026-12-10 14.03.22.png"]);
        assert_eq!(f.engine.take_screenshots(), [], "handed over once");
        // Nothing was recording, and nothing was started for it.
        assert_eq!(f.calls(), []);
        assert_eq!(f.run(1).phase, Phase::Idle);
    }

    #[test]
    fn a_screenshot_is_named_after_the_game_that_runs_as_a_recording_by_hand_is() {
        let mut f = with_screenshots();
        f.running.set(true);
        f.run(4);

        shoot(&mut f);
        f.run(1);
        // The same second again: the first one keeps its name.
        shoot(&mut f);
        f.run(1);

        assert_eq!(
            names(&f),
            [
                "Deadlock 2026-12-10 14.03.22 (2).png",
                "Deadlock 2026-12-10 14.03.22.png"
            ]
        );
    }

    #[test]
    fn a_press_during_another_screenshot_is_ignored() {
        let mut f = with_screenshots();
        f.engine.recorder_mut().answers_screenshots = false;
        f.run(2);

        shoot(&mut f);
        assert!(f.engine.is_taking_screenshot());
        shoot(&mut f);
        f.now += Duration::from_millis(500);
        f.engine.step(f.now, SystemTime::now());
        shoot(&mut f);

        assert_eq!(f.engine.recorder().screenshots_asked.len(), 1);

        // Once it is there the next press takes another.
        f.engine.recorder_mut().answer_screenshot();
        f.run(1);
        assert!(!f.engine.is_taking_screenshot());
        shoot(&mut f);
        assert_eq!(f.engine.recorder().screenshots_asked.len(), 2);
    }

    #[test]
    fn a_screenshot_that_takes_over_two_seconds_is_given_up() {
        let mut f = with_screenshots();
        f.engine.recorder_mut().answers_screenshots = false;
        f.run(2);

        shoot(&mut f);
        f.run(1);
        assert!(
            f.engine.is_taking_screenshot(),
            "one second is not too long"
        );
        f.run(1);
        assert!(f.engine.is_taking_screenshot(), "nor are two");
        f.now += Duration::from_millis(100);
        f.engine.step(f.now, SystemTime::now());

        assert!(!f.engine.is_taking_screenshot());
        // Its answer, when it does come, is no screenshot taken: nothing
        // plays a sound for it.
        f.engine.recorder_mut().answer_screenshot();
        f.run(1);
        assert_eq!(f.engine.take_screenshots(), []);
        // And the key works again.
        f.engine.recorder_mut().answers_screenshots = true;
        shoot(&mut f);
        f.run(1);
        assert_eq!(f.engine.take_screenshots().len(), 1);
    }

    #[test]
    fn a_screenshot_that_fails_is_none_and_the_next_press_tries_again() {
        let mut f = with_screenshots();
        f.engine.recorder_mut().screenshot_failure = Some("there is no picture".into());
        f.run(2);

        shoot(&mut f);
        f.run(1);

        assert_eq!(f.engine.take_screenshots(), []);
        assert!(!f.engine.is_taking_screenshot());
        assert_eq!(names(&f), [] as [&str; 0]);
        f.engine.recorder_mut().screenshot_failure = None;
        shoot(&mut f);
        f.run(1);
        assert_eq!(f.engine.take_screenshots().len(), 1);
    }

    #[test]
    fn a_screenshot_during_a_recording_leaves_it_running_and_says_when_to_stay_silent() {
        let mut f = with_screenshots();
        f.engine.recorder_mut().silent_screenshots = true;
        f.engine.act(Action::Record, f.now, SystemTime::now());
        f.run(3);

        shoot(&mut f);
        let status = f.run(1);

        assert_eq!(status.phase, Phase::Recording);
        assert_eq!(f.calls(), [Call::Start]);
        assert!(f.engine.take_screenshots()[0].silent);
    }

    #[test]
    fn no_screenshot_is_asked_for_without_a_recordings_folder_or_a_recorder_that_takes_them() {
        let mut f = with_screenshots();
        f.change_settings(|s| s.recordings_folder = None);
        f.run(2);
        shoot(&mut f);
        assert_eq!(f.engine.recorder().screenshots_asked.len(), 0);

        let mut f = Fixture::new(true);
        f.run(2);
        shoot(&mut f);
        assert!(!f.engine.is_taking_screenshot());
        assert_eq!(f.engine.recorder().screenshots_asked.len(), 0);
    }

    #[test]
    fn with_a_folder_for_each_game_a_screenshot_goes_beside_the_game_s_recordings() {
        use crate::recording_name::testing::eighth_of_december;
        let mut f = with_screenshots();
        f.engine.recorder_mut().capabilities.game_folders = true;
        f.engine.session_mut().config.zone = jiff::tz::TimeZone::UTC;
        f.running.set(true);
        f.run(4);
        let at = eighth_of_december();

        f.engine.act(Action::Screenshot, f.now, at);
        f.run(1);
        // The same second again: the first one keeps its name.
        f.engine.act(Action::Screenshot, f.now, at);
        f.run(1);
        // And one with no game running.
        f.running.set(false);
        f.run(10);
        f.engine.act(Action::Screenshot, f.now, at);
        f.run(1);

        let taken: Vec<_> = f
            .engine
            .take_screenshots()
            .into_iter()
            .map(|shot| shot.file.strip_prefix(&f.recordings).unwrap().to_owned())
            .collect();
        assert_eq!(
            taken,
            [
                Path::new("Deadlock").join("Deadlock 2026-12-08 19-03-00.png"),
                Path::new("Deadlock").join("Deadlock 2026-12-08 19-03-00 (2).png"),
                Path::new("Desktop").join("Desktop 2026-12-08 19-03-00.png"),
            ]
        );
        assert!(f.recordings.join(&taken[2]).exists());
    }

    // Cloud folders (#47).

    use crate::cloud::testing::FakePc;
    use crate::cloud::{self, Provider};

    /// A fixture with game folders whose engine asks `pc` about cloud
    /// folders, and whose library is listed with what `pc` says of each
    /// file.
    fn with_cloud(pc: &FakePc) -> Fixture {
        let mut f = Fixture::with_game_folders();
        let index = f.index.clone();
        let asked = pc.clone();
        f.engine.manage_library(move |root| {
            let mut items = library::items(root, &mut index.borrow_mut()).ok()?;
            cloud::mark(&asked, root, &mut items);
            Some(items)
        });
        f.engine.manage_cloud(pc.clone());
        f
    }

    /// A fixture whose recordings folder is OneDrive's.
    fn in_onedrive() -> (Fixture, FakePc) {
        let pc = FakePc::new();
        let f = with_cloud(&pc);
        pc.set_variable("OneDrive", &f.recordings);
        pc.run(Provider::OneDrive, true);
        (f, pc)
    }

    fn lines_with(level: log::Level, part: &str) -> Vec<String> {
        test_log::lines(level)
            .into_iter()
            .filter(|line| line.contains(part))
            .collect()
    }

    #[test]
    fn in_onedrive_the_size_cap_frees_the_oldest_local_copy_and_deletes_nothing() {
        let (mut f, pc) = in_onedrive();
        f.run(1);
        // The cap is 1 GB.
        let old = f.recording_of("Hollow Mole", "Hollow Mole 2026-12-08 19-03-00.mp4", 1, 3);
        let new = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 1, 2);
        test_log::start();

        play_and_close(&mut f);

        assert_eq!(pc.freed(), std::slice::from_ref(&old));
        assert!(old.exists() && new.exists());
        assert_eq!(
            lines_with(log::Level::Info, "size cap"),
            [
                r#"size cap: freed the local copy of "Hollow Mole 2026-12-08 19-03-00.mp4" (1.00 GB)"#
            ]
        );

        // Online only now, it counts for nothing: the next run frees
        // nothing more.
        play_and_close(&mut f);
        assert_eq!(pc.freed(), [old]);
    }

    #[test]
    fn in_onedrive_fill_the_disk_frees_local_copies() {
        let (mut f, pc) = in_onedrive();
        let old = f.recording_of("Hollow Mole", "Hollow Mole 2026-12-08 19-03-00.mp4", 4, 3);
        let new = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 2, 2);
        // 6 GB of videos and 91 of other things leave 3 GB free of 5.
        f.fill_the_disk(5.0, 91);

        let storage = f.run(1).storage.unwrap();

        assert!(!storage.short);
        assert_eq!(pc.freed(), std::slice::from_ref(&old));
        assert!(old.exists() && new.exists());
    }

    #[test]
    fn in_google_drive_no_rule_does_anything() {
        let pc = FakePc::new();
        let mut f = with_cloud(&pc);
        // Google Drive's disk holds `My Drive`, and the recordings in it.
        let disk = f.recordings.clone();
        f.recordings = disk.join("My Drive");
        fs::create_dir(&f.recordings).unwrap();
        pc.add_drive(&disk, "Google Drive");
        pc.run(Provider::GoogleDrive, true);
        let folder = f.recordings.to_string_lossy().into_owned();
        f.change_settings(|s| s.recordings_folder = Some(folder));
        let old = f.recording_of("Deadlock", "Deadlock 2026-12-08 19-03-00.mp4", 4, 3);
        let new = f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 2, 2);
        test_log::start();

        play_and_close(&mut f);
        f.fill_the_disk(50.0, 91);
        let storage = f.run(1).storage.unwrap();

        assert!(old.exists() && new.exists());
        assert_eq!(pc.freed(), [] as [PathBuf; 0]);
        assert!(
            !storage.short,
            "nothing to warn about: the rule is off here"
        );
        assert_eq!(test_log::lines(log::Level::Warn), [] as [&str; 0]);
    }

    #[test]
    fn a_provider_signed_into_later_is_found_before_the_next_rule_runs() {
        let pc = FakePc::new();
        let mut f = with_cloud(&pc);
        f.run(1);
        let old = f.recording_of("Deadlock", "Deadlock 2026-12-08 19-03-00.mp4", 1, 3);
        f.recording_of("Deadlock", "Deadlock 2026-12-09 20-00-00.mp4", 1, 2);

        // The user signs into OneDrive, whose folder the recordings are in.
        pc.set_variable("OneDrive", &f.recordings);
        pc.run(Provider::OneDrive, true);
        play_and_close(&mut f);

        assert!(old.exists(), "never deleted from the cloud");
        assert_eq!(pc.freed(), [old]);
    }

    #[test]
    fn a_provider_that_is_not_running_is_warned_about_once() {
        let (mut f, pc) = in_onedrive();
        pc.run(Provider::OneDrive, false);
        test_log::start();
        let warnings = || lines_with(log::Level::Warn, "not running");

        play_and_close(&mut f);
        play_and_close(&mut f);
        assert_eq!(
            warnings(),
            ["OneDrive is not running, so recordings will not upload."]
        );

        // Started and stopped again: said again.
        pc.run(Provider::OneDrive, true);
        play_and_close(&mut f);
        pc.run(Provider::OneDrive, false);
        play_and_close(&mut f);
        assert_eq!(warnings().len(), 2);
    }

    // Instant replay (#81).

    /// A fixture whose recorder can keep instant replay, with a game in
    /// front that is not recorded by itself.
    fn replaying() -> Fixture {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;
        f.change_settings(|s| s.record_play_sessions = false);
        play(&f, 7, MOLE, Some("Hollow Mole"));
        f.run(4);
        f
    }

    fn lengths(seconds: u32, quick_seconds: Option<u32>) -> Option<ReplayLengths> {
        Some(ReplayLengths {
            seconds,
            quick_seconds,
        })
    }

    fn act(f: &mut Fixture, action: Action) {
        f.engine.act(action, f.now, SystemTime::now());
    }

    /// Why the last save came to nothing.
    fn not_saved(f: &mut Fixture) -> String {
        match f.engine.take_clip_news().pop() {
            Some(ClipNews::NotSaved { why }) => why,
            other => panic!("expected a save that came to nothing, got {other:?}"),
        }
    }

    /// The files in the game's folder, sorted.
    fn clips(f: &Fixture, game: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(f.recordings.join(game)) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_last_five_minutes_are_kept_while_a_game_is_in_front() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;
        f.run(5);
        assert_eq!(f.engine.recorder().keeping(), None);

        play(&f, 7, MOLE, Some("Hollow Mole"));
        f.run(4);

        assert_eq!(f.engine.recorder().keeping(), lengths(300, None));
    }

    #[test]
    fn instant_replay_stops_fifteen_seconds_after_the_game_left_the_front() {
        let mut f = replaying();

        put_in_front(&f, 9, BROWSER, None);
        f.run(12);
        assert_eq!(f.engine.recorder().keeping(), lengths(300, None));
        f.run(8);
        assert_eq!(f.engine.recorder().keeping(), None);

        put_in_front(&f, 7, MOLE, Some("Hollow Mole"));
        f.run(4);
        assert_eq!(f.engine.recorder().keeping(), lengths(300, None));
    }

    #[test]
    fn with_the_setting_off_instant_replay_runs_without_a_game() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;

        f.change_settings(|s| s.instant_replay.only_in_a_game = false);
        f.run(1);

        assert_eq!(f.engine.recorder().keeping(), lengths(300, None));
    }

    #[test]
    fn instant_replay_switched_off_keeps_nothing_and_a_save_says_so() {
        let mut f = replaying();

        f.change_settings(|s| s.instant_replay.on = false);
        f.run(1);
        assert_eq!(f.engine.recorder().keeping(), None);

        act(&mut f, Action::SaveClip);
        assert_eq!(not_saved(&mut f), "Instant replay is off.");
    }

    #[test]
    fn the_chosen_length_is_what_is_kept() {
        let mut f = replaying();

        f.change_settings(|s| s.instant_replay.seconds = 1200);
        f.run(1);

        assert_eq!(f.engine.recorder().keeping(), lengths(1200, None));
    }

    #[test]
    fn the_save_key_writes_a_clip_into_the_game_s_folder() {
        let mut f = replaying();
        f.engine.recorder_mut().slow_save = true;

        act(&mut f, Action::SaveClip);
        f.run(1);
        // Nothing the library would list until the clip is whole.
        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
        assert_eq!(f.engine.take_clip_news(), []);

        f.engine.recorder_mut().finish_save();
        f.run(1);

        let names = clips(&f, "Hollow Mole");
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(names[0].starts_with("Hollow Mole 2"), "{names:?}");
        assert!(names[0].ends_with(".mp4"), "{names:?}");
        let file = f.recordings.join("Hollow Mole").join(&names[0]);
        assert_eq!(fs::read(&file).unwrap(), f.engine.recorder().clip);
        let news = f.engine.take_clip_news();
        assert_eq!(news, [ClipNews::Saved { file }]);
        assert!(
            news[0]
                .confirmation()
                .starts_with("Clip saved: Hollow Mole 2")
        );
        assert_eq!(f.calls().last(), Some(&Call::Save(false)));
    }

    #[test]
    fn a_clip_being_written_has_a_name_the_library_does_not_list() {
        let mut f = replaying();
        f.engine.recorder_mut().slow_save = true;
        f.engine.recorder_mut().clip = Vec::new();
        act(&mut f, Action::SaveClip);
        // An empty file stands for the one the recorder is writing.
        f.engine.recorder_mut().finish_save();

        let names = clips(&f, "Hollow Mole");

        assert_eq!(names.len(), 1);
        assert!(names[0].starts_with('.'), "{names:?}");
        assert_eq!(crate::library::scan(&f.recordings).unwrap(), []);
    }

    #[test]
    fn saving_a_clip_does_not_interrupt_the_recording() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;
        play(&f, 7, MOLE, Some("Hollow Mole"));
        assert_eq!(f.run(4).phase, Phase::Recording);

        act(&mut f, Action::SaveClip);
        let status = f.run(2);

        assert_eq!(status.phase, Phase::Recording);
        assert_eq!(f.engine.recorder().stops(), 0);
        assert_eq!(clips(&f, "Hollow Mole").len(), 1);
        assert!(matches!(
            f.engine.take_clip_news()[..],
            [ClipNews::Saved { .. }]
        ));
    }

    #[test]
    fn a_save_with_no_game_in_front_is_refused() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;
        f.run(2);

        act(&mut f, Action::SaveClip);

        assert_eq!(not_saved(&mut f), "Instant replay is waiting for a game.");
        assert!(!f.calls().contains(&Call::Save(false)));
    }

    #[test]
    fn a_save_while_the_previous_clip_is_written_is_refused() {
        let mut f = replaying();
        f.engine.recorder_mut().slow_save = true;
        act(&mut f, Action::SaveClip);

        act(&mut f, Action::SaveClip);

        assert_eq!(not_saved(&mut f), "Still saving the previous clip.");
        f.engine.recorder_mut().finish_save();
        f.run(1);
        assert_eq!(clips(&f, "Hollow Mole").len(), 1);
    }

    #[test]
    fn a_save_is_refused_while_instant_replay_starts_or_is_behind() {
        let mut f = replaying();

        f.engine.recorder_mut().replay = ReplayState::Starting;
        act(&mut f, Action::SaveClip);
        assert_eq!(not_saved(&mut f), "Instant replay is still starting.");

        // Kept for one second so far.
        f.engine.recorder_mut().replay = ReplayState::Keeping {
            since: f.now - Duration::from_secs(1),
            kbps: 16_000,
        };
        act(&mut f, Action::SaveClip);
        assert_eq!(not_saved(&mut f), "Instant replay is still starting.");

        f.engine.recorder_mut().replay = ReplayState::Behind;
        act(&mut f, Action::SaveClip);
        assert_eq!(
            not_saved(&mut f),
            "The recorder is behind: no new picture is coming."
        );
    }

    #[test]
    fn a_save_is_refused_when_the_disk_has_no_room_for_the_clip() {
        let mut f = replaying();
        // 500 MB free: five minutes at 16 Mbps need 607 MB and 300 more.
        f.disk.set(Some((GIB, GIB / 2)));

        act(&mut f, Action::SaveClip);

        assert_eq!(not_saved(&mut f), "The disk has no room for the clip.");
    }

    #[test]
    fn a_save_is_refused_without_a_folder_to_write_to() {
        let mut f = replaying();
        f.change_settings(|s| s.recordings_folder = None);
        f.run(1);

        act(&mut f, Action::SaveClip);

        assert_eq!(
            not_saved(&mut f),
            "The recordings folder cannot be written to."
        );
    }

    #[test]
    fn a_save_is_refused_while_the_recording_is_paused() {
        let mut f = replaying();
        f.engine.recorder_mut().capabilities.pause = true;
        act(&mut f, Action::Record);
        f.run(3);
        act(&mut f, Action::PauseRecording);

        act(&mut f, Action::SaveClip);

        assert_eq!(not_saved(&mut f), "Instant replay is paused.");
    }

    #[test]
    fn a_save_the_recorder_cannot_do_says_why() {
        let mut f = replaying();
        f.engine.recorder_mut().save_failure = Some("The clip could not be written.".into());

        act(&mut f, Action::SaveClip);
        f.run(1);

        assert_eq!(not_saved(&mut f), "The clip could not be written.");
        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
    }

    #[test]
    fn a_clip_that_comes_out_empty_is_a_failed_save() {
        let mut f = replaying();
        f.engine.recorder_mut().clip = Vec::new();

        act(&mut f, Action::SaveClip);
        f.run(1);

        assert_eq!(not_saved(&mut f), "The clip came out empty.");
        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
    }

    #[test]
    fn a_clip_that_leaves_the_disk_under_64_mb_is_a_failed_save() {
        let mut f = replaying();
        f.engine.recorder_mut().slow_save = true;
        act(&mut f, Action::SaveClip);
        // Something else filled the disk while the clip was written.
        f.disk.set(Some((GIB, GIB - 1024 * 1024)));
        f.engine.recorder_mut().finish_save();

        f.run(1);

        assert_eq!(
            not_saved(&mut f),
            "The disk filled up while the clip was saved."
        );
        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
    }

    #[test]
    fn the_quick_clip_has_its_own_key_and_is_off_until_switched_on() {
        let mut f = replaying();

        act(&mut f, Action::QuickClip);
        assert_eq!(not_saved(&mut f), "The quick clip is off.");

        f.change_settings(|s| s.instant_replay.quick = true);
        f.run(1);
        assert_eq!(f.engine.recorder().keeping(), lengths(300, Some(30)));
        act(&mut f, Action::QuickClip);
        f.run(1);

        assert_eq!(f.calls().last(), Some(&Call::Save(true)));
        assert_eq!(clips(&f, "Hollow Mole").len(), 1);
    }

    #[test]
    fn two_clips_saved_in_the_same_second_keep_both() {
        let mut f = replaying();

        for _ in 0..2 {
            act(&mut f, Action::SaveClip);
            f.engine.keep_replay(f.now);
        }

        assert_eq!(clips(&f, "Hollow Mole").len(), 2);
    }

    /// `f`'s session clock set to 14:03:22 on 10 December 2026.
    fn at_a_fixed_time(f: &mut Fixture) {
        f.engine.session_mut().clock = || platform::LocalTime {
            year: 2026,
            month: 12,
            day: 10,
            hour: 14,
            minute: 3,
            second: 22,
        };
    }

    #[test]
    fn a_clip_is_named_on_the_session_s_clock() {
        let mut f = replaying();
        at_a_fixed_time(&mut f);

        act(&mut f, Action::SaveClip);
        f.run(1);

        assert_eq!(
            clips(&f, "Hollow Mole"),
            ["Hollow Mole 2026-12-10 14-03-22.mp4"]
        );
    }

    #[test]
    fn a_file_that_took_the_clip_s_name_meanwhile_is_not_replaced() {
        let mut f = replaying();
        at_a_fixed_time(&mut f);
        f.engine.recorder_mut().slow_save = true;
        act(&mut f, Action::SaveClip);
        let taken = f
            .recordings
            .join("Hollow Mole")
            .join("Hollow Mole 2026-12-10 14-03-22.mp4");
        fs::write(&taken, b"another file").unwrap();

        f.engine.recorder_mut().finish_save();
        f.run(1);

        assert_eq!(fs::read(&taken).unwrap(), b"another file");
        let clip = taken.with_file_name("Hollow Mole 2026-12-10 14-03-22 (2).mp4");
        assert_eq!(fs::read(&clip).unwrap(), f.engine.recorder().clip);
        assert_eq!(f.engine.take_clip_news(), [ClipNews::Saved { file: clip }]);
    }

    #[test]
    fn a_save_that_fails_leaves_no_unfinished_clip_behind() {
        let mut f = replaying();
        f.engine.recorder_mut().save_failure = Some("The encoder stopped.".into());

        act(&mut f, Action::SaveClip);
        f.run(1);

        assert_eq!(not_saved(&mut f), "The encoder stopped.");
        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
    }

    #[test]
    fn a_clip_still_unfinished_when_the_app_quits_is_removed() {
        let mut f = replaying();
        f.engine.recorder_mut().slow_save = true;
        f.engine.recorder_mut().clip = b"half a clip".to_vec();
        act(&mut f, Action::SaveClip);
        // The recorder wrote part of it and never finished.
        f.engine.recorder_mut().finish_save();
        f.engine.recorder_mut().forget_save();
        f.engine.clip_wait_on_quit = Duration::ZERO;

        f.engine.quit();

        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
    }

    #[test]
    fn unfinished_clips_left_by_an_earlier_run_are_removed_at_start() {
        let mut f = replaying();
        let other = f.recordings.parent().unwrap().join("other videos");
        let game = other.join("Hollow Mole");
        fs::create_dir_all(&game).unwrap();
        for name in [".clip-1796756580-0.mp4", "kept.mp4", ".hidden.mp4"] {
            fs::write(game.join(name), b"x").unwrap();
        }
        fs::write(other.join(".clip-1796756580-1.mp4"), b"x").unwrap();

        f.change_settings(|s| s.recordings_folder = Some(other.to_string_lossy().into()));
        f.run(1);

        let mut left: Vec<String> = fs::read_dir(&game)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, [".hidden.mp4", "kept.mp4"]);
        assert!(!other.join(".clip-1796756580-1.mp4").exists());
    }

    #[test]
    fn instant_replay_starts_afresh_after_a_save_when_asked_to() {
        let mut f = replaying();
        f.change_settings(|s| s.instant_replay.fresh_after_save = true);

        act(&mut f, Action::SaveClip);
        f.run(3);

        let kept: Vec<_> = f
            .calls()
            .into_iter()
            .filter(|call| matches!(call, Call::Keep(_)))
            .collect();
        assert_eq!(
            kept,
            [
                Call::Keep(lengths(300, None)),
                Call::Keep(None),
                Call::Keep(lengths(300, None)),
            ]
        );
    }

    #[test]
    fn instant_replay_goes_on_after_a_save_unless_asked_to_start_afresh() {
        let mut f = replaying();

        act(&mut f, Action::SaveClip);
        f.run(3);

        assert!(!f.calls().contains(&Call::Keep(None)));
    }

    #[test]
    fn the_pause_key_stops_instant_replay_until_it_is_pressed_again() {
        let mut f = replaying();

        act(&mut f, Action::PauseInstantReplay);
        f.run(1);
        assert_eq!(f.engine.recorder().keeping(), None);
        assert!(f.engine.is_replay_paused());
        act(&mut f, Action::SaveClip);
        assert_eq!(not_saved(&mut f), "Instant replay is paused.");

        act(&mut f, Action::PauseInstantReplay);
        f.run(1);
        assert_eq!(f.engine.recorder().keeping(), lengths(300, None));
    }

    #[test]
    fn a_clip_saved_from_the_desktop_goes_to_the_game_that_was_just_in_front() {
        let mut f = replaying();
        f.change_settings(|s| {
            s.instant_replay.only_in_a_game = false;
            s.instant_replay.quick = true;
        });
        put_in_front(&f, 9, BROWSER, None);
        f.run(60);

        // A minute ago is within five minutes, and not within 30 s.
        act(&mut f, Action::SaveClip);
        f.run(1);
        act(&mut f, Action::QuickClip);
        f.run(1);

        assert_eq!(clips(&f, "Hollow Mole").len(), 1);
        assert_eq!(clips(&f, "Desktop").len(), 1);
    }

    #[test]
    fn a_recorder_without_instant_replay_is_never_asked_for_one() {
        let mut f = Fixture::new(true);
        play(&f, 7, MOLE, Some("Hollow Mole"));
        f.change_settings(|s| s.record_play_sessions = false);
        f.run(4);

        act(&mut f, Action::SaveClip);

        assert_eq!(f.calls(), []);
        assert_eq!(not_saved(&mut f), "Instant replay is off.");
    }

    // Look back (#89).

    use crate::look_back::{self as rules, News, Shown};

    /// A fixture whose recorder writes a file that can be read as it
    /// grows, recording a game by hand since four seconds.
    fn recording_by_hand() -> Fixture {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;
        f.change_settings(|s| s.instant_replay.on = false);
        f.run(1);
        act(&mut f, Action::Record);
        assert_eq!(f.run(3).phase, Phase::Recording);
        f
    }

    /// What the window was last told to show.
    fn shown(f: &mut Fixture) -> Shown {
        match f.engine.take_look_back_news().pop() {
            Some(News::Show(shown)) => shown,
            other => panic!("expected something to show, got {other:?}"),
        }
    }

    #[test]
    fn the_look_back_key_shows_the_recording_in_progress() {
        let mut f = recording_by_hand();

        act(&mut f, Action::LookBack);

        let file = f.recordings.join(FakeRecorder::IN_PROGRESS);
        assert_eq!(
            f.engine.take_look_back_news(),
            [News::Show(Shown::Recording { file, heard: true })]
        );
        assert!(f.engine.is_looking_back());
    }

    #[test]
    fn the_recording_goes_on_untouched_while_it_is_looked_at() {
        let mut f = recording_by_hand();
        let before = f.calls();

        act(&mut f, Action::LookBack);
        let status = f.run(30);
        act(&mut f, Action::LookBack);
        let after = f.run(5);

        // Nothing was asked of the recorder: no stop, no pause, no save.
        assert_eq!(f.calls(), before);
        assert_eq!(status.phase, Phase::Recording);
        assert_eq!(after.phase, Phase::Recording);
        assert!(!f.engine.recorder().paused);
    }

    #[test]
    fn a_second_press_closes_the_window() {
        let mut f = recording_by_hand();
        act(&mut f, Action::LookBack);
        f.engine.take_look_back_news();

        act(&mut f, Action::LookBack);

        assert_eq!(f.engine.take_look_back_news(), [News::Close]);
        assert!(!f.engine.is_looking_back());
    }

    #[test]
    fn a_window_the_player_closed_is_opened_again_by_the_next_press() {
        let mut f = recording_by_hand();
        act(&mut f, Action::LookBack);
        f.engine.take_look_back_news();

        f.engine.look_back_closed();
        assert_eq!(f.engine.take_look_back_news(), []);
        act(&mut f, Action::LookBack);

        assert!(matches!(shown(&mut f), Shown::Recording { .. }));
    }

    #[test]
    fn look_back_is_silent_while_the_app_s_own_sounds_are_recorded() {
        let mut f = recording_by_hand();
        f.engine.recorder_mut().hears_the_app = true;

        act(&mut f, Action::LookBack);

        assert!(matches!(
            shown(&mut f),
            Shown::Recording { heard: false, .. }
        ));
    }

    #[test]
    fn with_no_recording_the_window_shows_what_instant_replay_holds() {
        let mut f = replaying();
        let fetched = f.recordings.parent().unwrap().join("look-back");
        f.engine.look_back_in(fetched.clone());
        f.engine.recorder_mut().slow_save = true;

        act(&mut f, Action::LookBack);
        assert_eq!(shown(&mut f), Shown::Fetching);
        assert!(f.engine.is_fetching_look_back());
        f.run(1);
        assert_eq!(f.engine.take_look_back_news(), [], "still being written");

        f.engine.recorder_mut().finish_save();
        f.run(1);

        let Shown::InstantReplay { file, heard } = shown(&mut f) else {
            panic!("expected what instant replay holds");
        };
        assert!(heard);
        assert_eq!(file.parent(), Some(fetched.as_path()));
        assert_eq!(fs::read(&file).unwrap(), f.engine.recorder().clip);
        // All of it, not the quick clip, and no clip was made of it.
        assert!(f.calls().contains(&Call::Save(false)));
        assert_eq!(f.engine.take_clip_news(), []);
        assert_eq!(clips(&f, "Hollow Mole"), [] as [String; 0]);
        // Instant replay goes on.
        assert_eq!(f.engine.recorder().keeping(), lengths(300, None));
    }

    #[test]
    fn what_was_fetched_from_instant_replay_is_deleted_after_the_window_closes() {
        let mut f = replaying();
        let fetched = f.recordings.parent().unwrap().join("look-back");
        f.engine.look_back_in(fetched.clone());
        act(&mut f, Action::LookBack);
        f.run(1);
        assert_eq!(fs::read_dir(&fetched).unwrap().count(), 1);

        act(&mut f, Action::LookBack);
        f.run(1);

        assert_eq!(fs::read_dir(&fetched).unwrap().count(), 0);
    }

    #[test]
    fn a_window_closed_before_instant_replay_was_fetched_leaves_no_file() {
        let mut f = replaying();
        let fetched = f.recordings.parent().unwrap().join("look-back");
        f.engine.look_back_in(fetched.clone());
        f.engine.recorder_mut().slow_save = true;
        act(&mut f, Action::LookBack);

        f.engine.look_back_closed();
        f.engine.recorder_mut().finish_save();
        f.run(2);

        assert_eq!(
            f.engine.take_look_back_news(),
            [News::Show(Shown::Fetching)]
        );
        assert_eq!(fs::read_dir(&fetched).unwrap().count(), 0);
        // The save key works again.
        f.engine.recorder_mut().slow_save = false;
        act(&mut f, Action::SaveClip);
        f.run(1);
        assert!(matches!(
            f.engine.take_clip_news()[..],
            [ClipNews::Saved { .. }]
        ));
    }

    #[test]
    fn with_neither_a_recording_nor_instant_replay_the_window_says_nothing_is_kept() {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;
        f.change_settings(|s| s.instant_replay.on = false);
        f.run(2);

        act(&mut f, Action::LookBack);

        assert_eq!(
            shown(&mut f),
            Shown::Nothing {
                why: rules::NOTHING_KEPT.into()
            }
        );
        assert_eq!(f.calls(), [], "the recorder was asked nothing");
    }

    #[test]
    fn instant_replay_that_cannot_be_fetched_says_why() {
        let mut f = replaying();

        f.engine.recorder_mut().replay = ReplayState::Starting;
        act(&mut f, Action::LookBack);
        let starting = shown(&mut f);
        act(&mut f, Action::LookBack);
        f.engine.take_look_back_news();

        f.engine.recorder_mut().replay = ReplayState::Keeping {
            since: Duration::ZERO,
            kbps: 16_000,
        };
        act(&mut f, Action::PauseInstantReplay);
        act(&mut f, Action::LookBack);
        let paused = shown(&mut f);

        let why = |why: &str| Shown::Nothing { why: why.into() };
        assert_eq!(starting, why("Instant replay is still starting."));
        assert_eq!(paused, why("Instant replay is paused."));
        assert!(!f.calls().contains(&Call::Save(false)));
    }

    #[test]
    fn a_recording_that_cannot_be_read_while_it_is_written_is_not_shown() {
        // ShadowPlay's file cannot be read while it is written, and it
        // keeps no instant replay for the app.
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().readable_while_recording = false;
        f.run(1);
        act(&mut f, Action::Record);
        assert_eq!(f.run(3).phase, Phase::Recording);

        act(&mut f, Action::LookBack);

        assert_eq!(
            shown(&mut f),
            Shown::Nothing {
                why: rules::NOTHING_KEPT.into()
            }
        );
    }

    #[test]
    fn over_a_game_in_exclusive_full_screen_the_player_is_told_to_use_borderless() {
        let mut f = recording_by_hand();
        let exclusive = Rc::new(Cell::new(true));
        f.engine.look_back_over({
            let exclusive = exclusive.clone();
            move || exclusive.get()
        });

        act(&mut f, Action::LookBack);

        let [News::CannotShow { why }] = &f.engine.take_look_back_news()[..] else {
            panic!("expected to be told why");
        };
        assert!(why.contains("borderless"), "{why}");
        assert!(!f.engine.is_looking_back());

        // Borderless now: the same key opens the window.
        exclusive.set(false);
        act(&mut f, Action::LookBack);
        assert!(matches!(shown(&mut f), Shown::Recording { .. }));
    }

    #[test]
    fn the_window_is_told_when_the_recording_it_shows_has_ended() {
        let mut f = recording_by_hand();
        act(&mut f, Action::LookBack);
        f.engine.take_look_back_news();

        act(&mut f, Action::Record);
        f.run(1);

        assert_eq!(
            shown(&mut f),
            Shown::Nothing {
                why: rules::RECORDING_ENDED.into()
            }
        );
        assert!(f.engine.is_looking_back(), "the window stays until closed");
    }

    #[test]
    fn quitting_closes_the_look_back_window() {
        let mut f = recording_by_hand();
        act(&mut f, Action::LookBack);
        f.engine.take_look_back_news();

        f.engine.quit();

        assert_eq!(f.engine.take_look_back_news(), [News::Close]);
    }

    #[test]
    fn instant_replay_goes_on_while_the_look_back_window_is_in_front_of_the_game() {
        let mut f = replaying();
        act(&mut f, Action::LookBack);

        // The window is the app's own, so the game is no longer in front.
        put_in_front(&f, 9, BROWSER, None);
        f.run(30);

        assert_eq!(f.engine.recorder().keeping(), lengths(300, None));

        // Closed, with the player gone elsewhere: it stops as it always did.
        f.engine.look_back_closed();
        f.run(20);
        assert_eq!(f.engine.recorder().keeping(), None);
    }

    // Instant replay on disk (#82).

    use crate::recorder::LeftoverReplay;
    use crate::replay_disk::Journal;

    /// The time of day of the fixture's steps, in seconds since 1970.
    fn wall_now() -> u64 {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn journal_file(f: &Fixture) -> PathBuf {
        f.recordings.parent().unwrap().join("replay-journal.json")
    }

    /// A fixture that keeps the journal, as the new app does.
    fn journaling() -> Fixture {
        let mut f = Fixture::new(true);
        f.engine.recorder_mut().capabilities.instant_replay = true;
        f.change_settings(|s| s.record_play_sessions = false);
        f.engine.session_mut().config.zone = jiff::tz::TimeZone::UTC;
        f.engine.keep_replay_journal_in(journal_file(&f));
        f
    }

    fn leftover(stopped_at: u64) -> LeftoverReplay {
        LeftoverReplay {
            ring: "replay-1-0.ring".into(),
            stopped_at,
            seconds: 300,
        }
    }

    #[test]
    fn the_game_in_front_is_noted_in_the_journal() {
        let mut f = journaling();
        f.run(3);
        assert_eq!(Journal::read(&journal_file(&f)), None);

        play(&f, 7, MOLE, Some("Hollow Mole"));
        f.run(4);

        let noted = Journal::read(&journal_file(&f)).expect("a journal");
        assert_eq!(noted.game, "Hollow Mole");
        assert!(noted.at.abs_diff(wall_now()) <= 2);
    }

    #[test]
    fn nothing_is_noted_while_instant_replay_is_off() {
        let mut f = journaling();
        f.change_settings(|s| s.instant_replay.on = false);

        play(&f, 7, MOLE, Some("Hollow Mole"));
        f.run(4);

        assert_eq!(Journal::read(&journal_file(&f)), None);
    }

    #[test]
    fn after_a_crash_in_a_game_a_clip_is_recovered_into_the_game_s_folder() {
        let mut f = journaling();
        // The run that crashed: Hollow Mole in front at the 17th of
        // January 2027, 10:00:00, and the ring stopped 20 s later.
        let crashed_at = 1_800_180_000;
        Journal {
            game: "Hollow Mole".into(),
            at: crashed_at,
        }
        .write(&journal_file(&f))
        .unwrap();
        f.engine.recorder_mut().leftovers = vec![leftover(crashed_at + 20)];

        f.run(3);

        let names = clips(&f, "Hollow Mole");
        assert_eq!(names, ["Hollow Mole 2027-01-17 10-00-20.mp4"]);
        let file = f.recordings.join("Hollow Mole").join(&names[0]);
        assert_eq!(fs::read(&file).unwrap(), f.engine.recorder().clip);
        let news = f.engine.take_clip_news();
        assert_eq!(news, [ClipNews::Recovered { file }]);
        assert_eq!(
            news[0].confirmation(),
            "Clip recovered: Hollow Mole 2027-01-17 10-00-20"
        );
        assert_eq!(f.engine.recorder().discarded, []);
    }

    #[test]
    fn a_ring_left_with_no_game_in_front_within_its_length_is_removed() {
        let mut f = journaling();
        let crashed_at = 1_800_180_000;
        Journal {
            game: "Hollow Mole".into(),
            at: crashed_at - 301,
        }
        .write(&journal_file(&f))
        .unwrap();
        f.engine.recorder_mut().leftovers = vec![leftover(crashed_at)];

        f.run(3);

        assert_eq!(f.engine.recorder().discarded, [leftover(crashed_at)]);
        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
        assert_eq!(f.engine.take_clip_news(), []);
    }

    #[test]
    fn a_ring_left_is_judged_by_the_journal_as_the_crash_left_it() {
        // A game is in front again when the app starts after the crash:
        // what it notes now says nothing about the ring from before.
        let mut f = journaling();
        f.engine.recorder_mut().leftovers = vec![leftover(1_800_180_000)];
        play(&f, 7, MOLE, Some("Hollow Mole"));

        f.run(4);

        assert_eq!(f.engine.recorder().discarded.len(), 1);
        assert_eq!(f.engine.take_clip_news(), []);
    }

    #[test]
    fn a_recovery_that_fails_tells_the_activity_and_no_one_else() {
        let mut f = journaling();
        Journal {
            game: "Hollow Mole".into(),
            at: 1_800_180_000,
        }
        .write(&journal_file(&f))
        .unwrap();
        f.engine.recorder_mut().leftovers = vec![leftover(1_800_180_000)];
        f.engine.recorder_mut().recovery_failure = Some("the ring file cannot be read".into());

        f.run(3);

        assert_eq!(clips(&f, "Hollow Mole"), [] as [&str; 0]);
        assert_eq!(f.engine.take_clip_news(), []);
    }

    #[test]
    fn two_rings_left_are_recovered_one_after_the_other() {
        let mut f = journaling();
        Journal {
            game: "Hollow Mole".into(),
            at: 1_800_180_000,
        }
        .write(&journal_file(&f))
        .unwrap();
        f.engine.recorder_mut().leftovers = vec![leftover(1_800_180_000), leftover(1_800_180_010)];

        f.run(4);

        assert_eq!(
            clips(&f, "Hollow Mole"),
            [
                "Hollow Mole 2027-01-17 10-00-00.mp4",
                "Hollow Mole 2027-01-17 10-00-10.mp4"
            ]
        );
        assert_eq!(f.engine.take_clip_news().len(), 2);
    }

    #[test]
    fn without_a_journal_nothing_is_asked_of_the_recorder() {
        let mut f = replaying();
        f.engine.recorder_mut().leftovers = vec![leftover(1_800_180_000)];

        f.run(3);

        // Today's app: the leftovers are not even taken.
        assert_eq!(f.engine.recorder().leftovers.len(), 1);
    }
}
