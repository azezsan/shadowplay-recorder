//! The engine thread: steps `recorder-core`'s engine once a second for the
//! life of the app and sends each new status to the main thread. It also
//! checks the setup checklist every few seconds and sends it when it changes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
use recorder_core::engine::{Engine, STEP_INTERVAL, Status, SystemHost};
use recorder_core::game::{DEADLOCK, KNOWN_GAMES};
use recorder_core::overlay::Overlay;
use recorder_core::platform::ProcessWindow;
use recorder_core::recorder::Recorder;
use recorder_core::settings::Settings;
use recorder_core::setup;
use recorder_core::shadowplay::ShadowPlayRecorder;

use crate::app::AppEvent;

/// How often the setup checklist is checked again. A check reads Steam's
/// files, so it does not run on every step.
const SETUP_RECHECK_INTERVAL: Duration = Duration::from_secs(3);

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

fn run(mut settings: Settings, events: &Sender<AppEvent>, requests: &Receiver<EngineRequest>) {
    // The one place that decides which recorder this app records with.
    let recorder = ShadowPlayRecorder::new(Overlay::default(), ProcessWindow::default());
    let recorder_checks = recorder.setup_checks();
    let mut engine = Engine::new(KNOWN_GAMES, recorder, ProcessWindow::default(), SystemHost);
    engine.apply_settings(settings.clone());
    let videos = dirs::video_dir();
    let started = Instant::now();
    let mut sent = Status::idle();
    let mut checklist = None;
    let mut setup_checked: Option<Instant> = None;
    loop {
        if setup_checked.is_none_or(|at| at.elapsed() >= SETUP_RECHECK_INTERVAL) {
            setup_checked = Some(Instant::now());
            // The console log is Deadlock's; no other game has a check yet.
            let checks = setup::checklist(&settings, &DEADLOCK, recorder_checks, videos.as_deref());
            if checklist.as_ref() != Some(&checks) {
                checklist = Some(checks.clone());
                let _ = events.send_blocking(AppEvent::Setup(checks));
            }
        }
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
                Ok(EngineRequest::ApplySettings(saved)) => {
                    engine.apply_settings(saved.clone());
                    settings = saved;
                    // Step and check the setup checklist again now, so the
                    // window shows the change's effect without a wait.
                    setup_checked = None;
                    break;
                }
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
