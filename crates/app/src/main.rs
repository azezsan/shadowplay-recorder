//! The new app: a GPUI window and a tray icon around `recorder-core`. It is
//! built beside the Tauri app (`src-tauri`) until it does everything that
//! one does.
//!
//! One process holds three things, joined by one channel of [`AppEvent`]s:
//!
//! - the engine thread (`engine`), which steps the core once a second and
//!   sends each new status;
//! - the tray icon (`tray`), which sends what the player chose in its menu;
//! - the app state and its window (`app`), which receive the events on the
//!   main thread. The window is built from pages (`pages`).
//!
//! The settings in use live in `settings`. This app keeps its own settings
//! file, `<config>/Valet/settings.json`; saving in the window writes
//! it and hands the new settings to the engine thread.
//!
//! The activity's logger (`activity`) sends into the same channel.
//!
//! The library's index and thumbnail cache live in the app's data folder
//! (`library`); the library page works on them.
//!
//! A fourth thread hears the hotkeys (`hotkeys`) and hands each press to
//! the engine thread, as the tray does for its recording items.
//!
//! A site's own page opens in a window apart from that one (`site_window`).
//!
//! Nothing here may call Windows directly: that belongs in the core's
//! `platform` module. This crate must build and run on macOS, where the
//! engine stays idle.

// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod app;
mod engine;
mod hotkeys;
mod library;
mod pages;
mod player;
mod settings;
mod share;
mod site_window;
mod tray;
mod update;
// The picture viewer (#41).
mod viewer;
mod window;
// The editor (#61).
mod editor;
// Instant replay on disk (#82).
mod replay_disk;

// The renderer (#60).
mod renderer;

// Look back (#89).
mod look_back;

// Posting to sites and their accounts (#53).
mod posting;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::SystemTime;

use async_channel::Sender;
use gpui_kit::QuitMode;
use recorder_core::engine::Status;
use recorder_core::game::{DEADLOCK, KNOWN_GAMES};
use recorder_core::platform;
use recorder_core::report::ReportSource;
use recorder_core::settings::{RootChange, Settings};
use recorder_core::setup::default_recordings_folder;
use recorder_core::single_instance::{self, Claim};
use recorder_core::start_with_windows::LoginEntry;
use recorder_core::tray::starts_hidden;
use recorder_core::update::take_relaunch_mark;
use recorder_site_window::Placement;

use crate::app::AppEvent;
use crate::engine::EngineRequest;
use crate::library::LibraryFiles;
use crate::pages::activity::Report;
use crate::settings::SettingsStore;
use crate::tray::TrayAction;

/// The app's own folder name inside the OS data folders: its name (#23). It
/// must differ from the installer's pack id (`PACKAGE.id` in
/// scripts/app-package.ts), whose folder uninstalling removes.
const DATA_FOLDER: &str = "Valet";
/// How loud videos play, kept in the data folder between runs.
const LOUDNESS_FILE: &str = "player.json";
/// The size last chosen for a copy to share.
const SHARE_FILE: &str = "share.json";
/// The folder inside the app's own that holds the activity's log files.
const LOG_FOLDER: &str = "logs";
/// The file in the data folder that remembers which other recorders the
/// user was told about, so each is told once ever.
const TOLD_FILE: &str = "other-recorders-told.txt";
/// The Tauri app's folder inside the OS config folder. Its settings file is
/// read once, on this app's first launch, and never written.
const TAURI_APP_FOLDER: &str = "com.swarlet.shadowplay-recorder";
const SETTINGS_FILE: &str = "settings.json";
/// What the recorder remembers about video encoders that fail, in the
/// app's local data folder: it is about this PC's graphics card.
const ENCODER_MEMORY_FILE: &str = "encoders.json";
/// Look back (#89): the folder in the local data folder that holds what
/// instant replay held while the look-back window shows it.
const LOOK_BACK_FOLDER: &str = "look-back";

/// Where the app keeps its own files on this PC: the one place that
/// works the folders out. A PC without a local data folder has none, and
/// the app then runs without remembering.
#[derive(Clone, Debug)]
pub struct AppFiles {
    /// The app's folder in the local data folder.
    data: Option<PathBuf>,
    /// The settings file, in the config folder.
    settings: Option<PathBuf>,
}

impl AppFiles {
    fn of_this_pc() -> Self {
        Self {
            data: dirs::data_local_dir().map(|folder| folder.join(DATA_FOLDER)),
            settings: dirs::config_dir().map(|folder| folder.join(DATA_FOLDER).join(SETTINGS_FILE)),
        }
    }

    /// The app's folder in the local data folder.
    pub fn data(&self) -> Option<&Path> {
        self.data.as_deref()
    }

    /// The file or folder `name` in the app's local data folder.
    pub fn in_data(&self, name: &str) -> Option<PathBuf> {
        self.data.as_ref().map(|folder| folder.join(name))
    }

    /// Which other recorders the user was told about.
    pub fn told(&self) -> Option<PathBuf> {
        self.in_data(TOLD_FILE)
    }

    /// What the recorder learns about video encoders that fail.
    pub fn encoder_memory(&self) -> Option<PathBuf> {
        self.in_data(ENCODER_MEMORY_FILE)
    }

    /// Look back (#89): where what instant replay holds is fetched to.
    pub fn look_back(&self) -> Option<PathBuf> {
        self.in_data(LOOK_BACK_FOLDER)
    }
}

fn main() -> ExitCode {
    // First: the Setup and the updater start the app only to have it exit.
    update::startup();
    // Exports and copies for sharing open FFmpeg's Media Foundation
    // encoders at once; it must never shut down between them.
    recorder_media::encoders::before_media_foundation(platform::hold_media_foundation);
    let files = AppFiles::of_this_pc();
    let (events, received) = async_channel::unbounded();
    let activity = activity::install(events.clone());
    let log_folder = files.in_data(LOG_FOLDER);
    if let Some(folder) = &log_folder {
        activity.write_to(folder);
    }

    // Before anything else starts, so a second launch only hands over.
    let _first_copy = match claim_single_instance(files.data(), &events) {
        Some(Claim::AlreadyRunning) => return ExitCode::SUCCESS,
        Some(Claim::First(first_copy)) => Some(first_copy),
        None => None,
    };

    let settings_path = files.settings.clone();
    let (settings, root_change) = settings_path
        .as_deref()
        .map(load_settings)
        .unwrap_or_else(|| (Settings::default(), RootChange::None));
    let report = Report::new(
        ReportSource {
            log_folder: log_folder.unwrap_or_default(),
            settings_file: settings_path.clone().unwrap_or_default(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            system_version: platform::system_version(),
            profile_folder: dirs::home_dir(),
        },
        dirs::desktop_dir(),
    );
    let relaunch_marker = files.in_data(update::RELAUNCH_MARKER);
    let after_update = relaunch_marker
        .as_deref()
        .is_some_and(|marker| take_relaunch_mark(marker, SystemTime::now()));
    let hidden = starts_hidden(std::env::args(), false, after_update);
    // `--play <video>` plays a video file at start.
    if let Some(video) = std::env::args().skip_while(|arg| arg != "--play").nth(1) {
        let _ = events.send_blocking(AppEvent::PlayVideo(video.into()));
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        // Closing the window must leave the tray and the engine running.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            let status = Status::idle();
            let library = match files.data() {
                Some(folder) => LibraryFiles::in_folder(folder),
                None => LibraryFiles::in_memory(),
            };
            // The folder today's app recorded in has just become a game's
            // folder: its match recordings stay the retention rule's to
            // delete.
            if let RootChange::MovedUp { from, .. } = &root_change {
                let adopted = library.index(|index| {
                    recorder_core::retention::adopt_todays_recordings(Path::new(from), index)
                });
                if adopted > 0 {
                    log::info!(
                        "{adopted} match recordings from before are counted by the retention rule"
                    );
                }
            }
            // Marks are in the library's index; an earlier version kept
            // them in a file of their own.
            if let Some(marks_file) = files.in_data(recorder_core::marks::FILE) {
                library.index(|index| recorder_core::marks::move_into(&marks_file, index));
            }
            let engine = engine::spawn(
                settings.clone(),
                files.clone(),
                library.clone(),
                events.clone(),
            );
            // Look back (#89): a close made in the window is the engine's
            // to know.
            look_back::install(
                {
                    let engine = engine.clone();
                    move || {
                        let _ = engine.send(EngineRequest::LookBackClosed);
                    }
                },
                cx,
            );
            hotkeys::start(
                settings.hotkeys.clone(),
                settings.controller_buttons.clone(),
                engine.clone(),
                events.clone(),
                cx,
            );
            pages::test_recording::install(engine.clone(), cx);
            pages::capture::install(cx);
            update::start(engine.clone(), events.clone(), relaunch_marker, cx);
            let settings = SettingsStore {
                saved: settings,
                path: settings_path,
                engine: Some(engine.clone()),
                disk_total: |folder| platform::disk_space(folder).map(|space| space.total),
                start_with_windows: Rc::new(LoginEntry::for_running_app(DATA_FOLDER)),
                screen: platform::main_screen,
            };
            let tray = tray::install(&status, move |action| {
                let event = match action {
                    TrayAction::OpenWindow => AppEvent::ShowWindow,
                    TrayAction::OpenRecordingsFolder => AppEvent::OpenRecordingsFolder,
                    TrayAction::ShareLast => AppEvent::ShareLast,
                    // The engine stops or saves a recording in progress,
                    // then sends `AppEvent::Quit` itself. If its thread is
                    // gone nothing can be recording.
                    TrayAction::Quit => match engine.send(EngineRequest::Quit) {
                        Ok(()) => return,
                        Err(_) => AppEvent::Quit,
                    },
                    TrayAction::Act(action) => {
                        let _ = engine.send(EngineRequest::Act(action));
                        return;
                    }
                };
                let _ = events.send_blocking(event);
            })
            .inspect_err(|e| log::error!("could not add the tray icon: {e}"))
            .ok();
            if let Some(folder) = files.data() {
                player::sound::remember_in(folder.join(LOUDNESS_FILE), cx);
                share::remember_in(folder.join(SHARE_FILE), cx);
                // Posting (#53): what it remembers and the copies it makes.
                // Before the window, which holds on to it.
                posting::init(folder, cx);
            }
            app::start(
                status, received, tray, settings, library, report, hidden, cx,
            );
            if let Some(folder) = files.data() {
                site_window::init(folder.to_path_buf(), cx);
                if let Some((site, address)) = site_window::asked_for(std::env::args()) {
                    site_window::open(&site, Some(&address), Placement::OnScreen, cx);
                }
            }
        });
    ExitCode::SUCCESS
}

/// The app's own settings. On its first launch they start from the Tauri
/// app's, or from ShadowPlay's usual folder when there are none. Either
/// names one game's folder, where this app's recordings folder holds every
/// game's, so the first launch moves the setting up to that folder's
/// parent and says so in the activity.
fn load_settings(path: &Path) -> (Settings, RootChange) {
    let replaced = path
        .parent()
        .and_then(Path::parent)
        .map(|config| config.join(TAURI_APP_FOLDER).join(SETTINGS_FILE));
    let mut settings = Settings::load_or_import(path, replaced.as_deref(), || {
        default_recordings_folder(&DEADLOCK)
    });
    let change = settings.take_library_root(KNOWN_GAMES);
    if change != RootChange::None
        && let Err(e) = settings.save(path)
    {
        log::warn!("could not save the settings file: {e}");
    }
    (settings, change)
}

/// `None` if the claim could not be made at all; the app then runs without
/// the guarantee rather than not at all.
fn claim_single_instance(folder: Option<&Path>, events: &Sender<AppEvent>) -> Option<Claim> {
    let events = events.clone();
    single_instance::claim(folder?, move || {
        let _ = events.send_blocking(AppEvent::ShowWindow);
    })
    .inspect_err(|e| log::warn!("could not check for another copy: {e}"))
    .ok()
}
