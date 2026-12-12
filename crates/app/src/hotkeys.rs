//! The hotkeys thread: hears the hotkeys and the controller combinations for
//! the life of the app and hands each press to the engine thread, which does what the action is.
//!
//! The rules (which keys, heard how, counted once) are the core's
//! (`recorder_core::hotkeys`); the keyboard is the core's too
//! (`recorder_core::platform::Keys`), as the controllers are
//! (`recorder_core::controller`, `recorder_core::platform::Controllers`). This module only starts the thread and
//! lets the window talk to it ([`HotkeyListener`]): new keys after a change on the Hotkeys page,
//! and a stop to all hearing while one of that page's boxes has focus.

use std::sync::mpsc::{self, Sender};
use std::thread;

use gpui_kit::{App, Global};
use recorder_core::controller::Combinations;
use recorder_core::hotkeys::{self, Control, Hotkeys};
use recorder_core::platform::{Controllers, Keys};

use crate::app::AppEvent;
use crate::engine::EngineRequest;

/// How the window reaches whatever hears the hotkeys. Without one, as in
/// most tests, nothing hears them.
pub struct HotkeyListener(pub Sender<Control>);

impl Global for HotkeyListener {}

/// Starts the hotkeys thread with the saved keys and controller
/// combinations. A combination pressed while a box of the Hotkeys page
/// waits reaches the window as [`AppEvent::ControllerButtons`].
pub fn start(
    hotkeys: Hotkeys,
    combinations: Combinations,
    engine: Sender<EngineRequest>,
    events: async_channel::Sender<AppEvent>,
    cx: &mut App,
) {
    let (control, controls) = mpsc::channel();
    let started = thread::Builder::new()
        .name("hotkeys".into())
        .spawn(move || {
            hotkeys::run(
                Keys::default,
                Controllers::default,
                (&hotkeys, &combinations),
                &controls,
                |action| {
                    // The engine thread is gone only while the app quits.
                    let _ = engine.send(EngineRequest::Act(action));
                },
                |combination| {
                    let _ = events.send_blocking(AppEvent::ControllerButtons(combination));
                },
            );
        });
    match started {
        Ok(_) => cx.set_global(HotkeyListener(control)),
        Err(e) => log::error!("could not start hearing the hotkeys: {e}"),
    }
}
