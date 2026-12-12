//! The tray icon and its menu. A left click opens the window; the menu
//! opens the window, starts, pauses or stops a recording, takes a
//! screenshot, shares the newest video, saves a clip or pauses instant
//! replay, opens the look-back window, opens the recordings folder, or quits.
//!
//! GPUI has no tray, so this uses the `tray-icon` crate, which must be
//! created on the main thread once GPUI's event loop runs.

use std::error::Error;

use recorder_core::engine::Status;
use recorder_core::hotkeys::Action;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::window::TITLE;

const OPEN: &str = "open";
const OPEN_RECORDINGS: &str = "open-recordings";
const QUIT: &str = "quit";
const RECORD: &str = "record";
const PAUSE_RECORDING: &str = "pause-recording";
const SCREENSHOT: &str = "screenshot";
const SHARE_LAST: &str = "share-last";
// Instant replay (#81).
const SAVE_CLIP: &str = "save-clip";
const PAUSE_INSTANT_REPLAY: &str = "pause-instant-replay";
// Look back (#89).
const LOOK_BACK: &str = "look-back";

/// What the player chose on the tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenWindow,
    OpenRecordingsFolder,
    Quit,
    /// Do what a hotkey would: the tray's items for recording by hand.
    Act(Action),
    /// Open the share panel on the newest video.
    ShareLast,
}

/// The tray icon. Dropping it removes the icon.
pub struct Tray {
    icon: TrayIcon,
}

/// Adds the tray icon. `on_action` runs on the main thread, inside the
/// OS's event handling, so it should only pass the action on.
pub fn install(
    status: &Status,
    on_action: impl Fn(TrayAction) + Send + Sync + Clone + 'static,
) -> Result<Tray, Box<dyn Error>> {
    let menu = Menu::with_items(&[
        &MenuItem::with_id(OPEN, "Open", true, None),
        &PredefinedMenuItem::separator(),
        // The same words as the Hotkeys page: one item starts and stops,
        // so the menu need not follow what is recording.
        &MenuItem::with_id(RECORD, Action::Record.name(), true, None),
        &MenuItem::with_id(PAUSE_RECORDING, Action::PauseRecording.name(), true, None),
        &MenuItem::with_id(SCREENSHOT, Action::Screenshot.name(), true, None),
        // Instant replay (#81).
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(SAVE_CLIP, Action::SaveClip.name(), true, None),
        &MenuItem::with_id(
            PAUSE_INSTANT_REPLAY,
            Action::PauseInstantReplay.name(),
            true,
            None,
        ),
        // Look back (#89).
        &MenuItem::with_id(LOOK_BACK, Action::LookBack.name(), true, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(SHARE_LAST, "Share last", true, None),
        &MenuItem::with_id(OPEN_RECORDINGS, "Open recordings folder", true, None),
        &MenuItem::with_id(QUIT, "Quit", true, None),
    ])?;
    let icon = TrayIconBuilder::new()
        .with_tooltip(recorder_core::tray::tooltip(TITLE, status))
        .with_icon(icon()?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;

    let on_menu = on_action.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| match event.id().as_ref() {
        OPEN => on_menu(TrayAction::OpenWindow),
        OPEN_RECORDINGS => on_menu(TrayAction::OpenRecordingsFolder),
        QUIT => on_menu(TrayAction::Quit),
        RECORD => on_menu(TrayAction::Act(Action::Record)),
        PAUSE_RECORDING => on_menu(TrayAction::Act(Action::PauseRecording)),
        SCREENSHOT => on_menu(TrayAction::Act(Action::Screenshot)),
        SHARE_LAST => on_menu(TrayAction::ShareLast),
        SAVE_CLIP => on_menu(TrayAction::Act(Action::SaveClip)),
        PAUSE_INSTANT_REPLAY => on_menu(TrayAction::Act(Action::PauseInstantReplay)),
        LOOK_BACK => on_menu(TrayAction::Act(Action::LookBack)),
        _ => {}
    }));
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            on_action(TrayAction::OpenWindow);
        }
    }));
    Ok(Tray { icon })
}

impl Tray {
    /// Makes the tooltip follow the status.
    pub fn show_status(&self, status: &Status) {
        let _ = self
            .icon
            .set_tooltip(Some(recorder_core::tray::tooltip(TITLE, status)));
    }
}

fn icon() -> Result<Icon, Box<dyn Error>> {
    let image = image::load_from_memory(include_bytes!("../assets/tray.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    Ok(Icon::from_rgba(image.into_raw(), width, height)?)
}
