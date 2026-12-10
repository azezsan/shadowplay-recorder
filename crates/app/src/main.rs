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
//! The activity's logger (`activity`) sends into the same channel.
//!
//! Nothing here may call Windows directly: that belongs in the core's
//! `platform` module. This crate must build and run on macOS, where the
//! engine stays idle.

// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod app;
mod engine;
mod pages;
mod tray;
mod update;
mod window;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use async_channel::Sender;
use gpui_kit::QuitMode;
use recorder_core::engine::Status;
use recorder_core::platform;
use recorder_core::report::ReportSource;
use recorder_core::settings::Settings;
use recorder_core::single_instance::{self, Claim};
use recorder_core::tray::starts_hidden;
use recorder_core::update::take_relaunch_mark;

use crate::app::AppEvent;
use crate::engine::EngineRequest;
use crate::pages::activity::Report;
use crate::tray::TrayAction;

/// The app's own folder name inside the OS data folders. The app's name is
/// not chosen yet, so nothing else may depend on this.
const DATA_FOLDER: &str = "recorder-app";
/// The folder inside the app's own that holds the activity's log files.
const LOG_FOLDER: &str = "logs";
/// The Tauri app's folder inside the OS config folder. Its settings file is
/// read, never written, until this app has settings of its own.
const TAURI_APP_FOLDER: &str = "com.swarlet.shadowplay-recorder";

fn main() -> ExitCode {
    // First: the Setup and the updater start the app only to have it exit.
    update::startup();
    let (events, received) = async_channel::unbounded();
    let activity = activity::install(events.clone());
    let data_folder = dirs::data_local_dir().map(|folder| folder.join(DATA_FOLDER));
    let log_folder = data_folder.map(|folder| folder.join(LOG_FOLDER));
    if let Some(folder) = &log_folder {
        activity.write_to(folder);
    }

    // Before anything else starts, so a second launch only hands over.
    let _first_copy = match claim_single_instance(&events) {
        Some(Claim::AlreadyRunning) => return ExitCode::SUCCESS,
        Some(Claim::First(first_copy)) => Some(first_copy),
        None => None,
    };

    let settings_file = dirs::config_dir()
        .map(|folder| folder.join(TAURI_APP_FOLDER).join("settings.json"))
        .unwrap_or_default();
    let settings = Settings::load(&settings_file);
    let report = Report::new(
        ReportSource {
            log_folder: log_folder.unwrap_or_default(),
            settings_file,
            app_version: env!("CARGO_PKG_VERSION").into(),
            system_version: platform::system_version(),
            profile_folder: dirs::home_dir(),
        },
        dirs::desktop_dir(),
    );
    let recordings_folder = settings.recordings_folder.clone().map(PathBuf::from);
    let relaunch_marker =
        dirs::data_local_dir().map(|folder| folder.join(DATA_FOLDER).join(update::RELAUNCH_MARKER));
    let after_update = relaunch_marker
        .as_deref()
        .is_some_and(|marker| take_relaunch_mark(marker, SystemTime::now()));
    let hidden = starts_hidden(std::env::args(), false, after_update);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        // Closing the window must leave the tray and the engine running.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            pages::test_recording::install(cx);
            let status = Status::idle();
            let engine = engine::spawn(settings, events.clone());
            update::start(engine.clone(), events.clone(), relaunch_marker, cx);
            let tray = tray::install(&status, move |action| {
                let event = match action {
                    TrayAction::OpenWindow => AppEvent::ShowWindow,
                    TrayAction::OpenRecordingsFolder => AppEvent::OpenRecordingsFolder,
                    // The engine stops or saves a recording in progress,
                    // then sends `AppEvent::Quit` itself. If its thread is
                    // gone nothing can be recording.
                    TrayAction::Quit => match engine.send(EngineRequest::Quit) {
                        Ok(()) => return,
                        Err(_) => AppEvent::Quit,
                    },
                };
                let _ = events.send_blocking(event);
            })
            .inspect_err(|e| log::error!("could not add the tray icon: {e}"))
            .ok();
            app::start(
                status,
                received,
                tray,
                recordings_folder,
                report,
                hidden,
                cx,
            );
        });
    ExitCode::SUCCESS
}

/// `None` if the claim could not be made at all; the app then runs without
/// the guarantee rather than not at all.
fn claim_single_instance(events: &Sender<AppEvent>) -> Option<Claim> {
    let folder = dirs::data_local_dir()?.join(DATA_FOLDER);
    let events = events.clone();
    single_instance::claim(&folder, move || {
        let _ = events.send_blocking(AppEvent::ShowWindow);
    })
    .inspect_err(|e| log::warn!("could not check for another copy: {e}"))
    .ok()
}
