//! The engine thread: steps `recorder-core`'s engine once a second for the
//! life of the app and sends each new status to the main thread.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Instant, SystemTime};

use async_channel::Sender;
use recorder_core::engine::{Engine, STEP_INTERVAL, Status, SystemHost};
use recorder_core::game::KNOWN_GAMES;
use recorder_core::overlay::Overlay;
use recorder_core::platform::ProcessWindow;
use recorder_core::settings::Settings;
use recorder_core::shadowplay::ShadowPlayRecorder;

use crate::app::AppEvent;

/// What the engine thread is asked to do between steps.
pub enum EngineRequest {
    /// Take these settings into use before the next step.
    ApplySettings(Settings),
    /// Stop or save what is in progress, then send [`AppEvent::Quit`].
    Quit,
}

/// Starts the engine thread. It sends a status only when it differs from
/// the last one sent, starting from [`Status::idle`].
pub fn spawn(settings: Settings, events: Sender<AppEvent>) -> mpsc::Sender<EngineRequest> {
    let (requests, received) = mpsc::channel();
    thread::Builder::new()
        .name("engine".into())
        .spawn(move || run(settings, &events, &received))
        .expect("failed to start the engine thread");
    requests
}

fn run(settings: Settings, events: &Sender<AppEvent>, requests: &Receiver<EngineRequest>) {
    // The one place that decides which recorder this app records with.
    let recorder = ShadowPlayRecorder::new(Overlay::default(), ProcessWindow::default());
    let mut engine = Engine::new(KNOWN_GAMES, recorder, ProcessWindow::default(), SystemHost);
    engine.apply_settings(settings);
    let started = Instant::now();
    let mut sent = Status::idle();
    loop {
        let status = engine.step(started.elapsed(), SystemTime::now());
        if status != sent {
            sent = status.clone();
            let _ = events.send_blocking(AppEvent::Status(status));
        }
        if engine.take_window_request() {
            let _ = events.send_blocking(AppEvent::ShowWindow);
        }
        // Wait for the next step, serving requests as they come.
        let next_step = Instant::now() + STEP_INTERVAL;
        loop {
            let wait = next_step.saturating_duration_since(Instant::now());
            match requests.recv_timeout(wait) {
                Ok(EngineRequest::ApplySettings(settings)) => engine.apply_settings(settings),
                Ok(EngineRequest::Quit) => {
                    engine.quit();
                    let _ = events.send_blocking(AppEvent::Quit);
                    return;
                }
                Err(RecvTimeoutError::Timeout) => break,
                // Nobody is left to ask for anything; keep stepping.
                Err(RecvTimeoutError::Disconnected) => {
                    thread::sleep(wait);
                    break;
                }
            }
        }
    }
}
