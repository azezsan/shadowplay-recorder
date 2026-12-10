//! The tray icon and its menu. A left click opens the window; the menu
//! opens the window, opens the recordings folder, or quits.
//!
//! GPUI has no tray, so this uses the `tray-icon` crate, which must be
//! created on the main thread once GPUI's event loop runs.

use std::error::Error;

use recorder_core::engine::Status;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const OPEN: &str = "open";
const OPEN_RECORDINGS: &str = "open-recordings";
const QUIT: &str = "quit";

/// What the player chose on the tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenWindow,
    OpenRecordingsFolder,
    Quit,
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
        &MenuItem::with_id(OPEN_RECORDINGS, "Open recordings folder", true, None),
        &MenuItem::with_id(QUIT, "Quit", true, None),
    ])?;
    let icon = TrayIconBuilder::new()
        .with_tooltip(recorder_core::tray::tooltip(status))
        .with_icon(icon()?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;

    let on_menu = on_action.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| match event.id().as_ref() {
        OPEN => on_menu(TrayAction::OpenWindow),
        OPEN_RECORDINGS => on_menu(TrayAction::OpenRecordingsFolder),
        QUIT => on_menu(TrayAction::Quit),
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
            .set_tooltip(Some(recorder_core::tray::tooltip(status)));
    }
}

fn icon() -> Result<Icon, Box<dyn Error>> {
    let image = image::load_from_memory(include_bytes!("../assets/tray.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    Ok(Icon::from_rgba(image.into_raw(), width, height)?)
}
