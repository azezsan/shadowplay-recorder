//! The engine thread: steps `recorder-core`'s engine once a second for the
//! life of the app and sends each new status to the main thread. It also
//! checks the setup checklist every few seconds and sends it when it changes,
//! and notes each recording the engine saved in the library's index as one
//! the app made.
//!
//! The thread owns the recorder, and with it the recorder process. Both end
//! with the thread, after a recording in progress was saved.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
use recorder_core::built_in::BuiltInRecorder;
use recorder_core::engine::{Engine, Host, STEP_INTERVAL, Status, SystemHost};
use recorder_core::game::{DEADLOCK, KNOWN_GAMES};
use recorder_core::library::Kind;
use recorder_core::platform::ProcessWindow;
use recorder_core::recorder::Recorder;
use recorder_core::recorder_process::ShortRecording;
use recorder_core::settings::Settings;
use recorder_core::session::GameWindow;
use recorder_core::setup;

use crate::app::AppEvent;
use crate::library::LibraryFiles;
use crate::pages::test_recording;

/// How often the setup checklist is checked again. A check reads Steam's
/// files, so it does not run on every step.
const SETUP_RECHECK_INTERVAL: Duration = Duration::from_secs(3);

/// What the engine thread is asked to do between steps.
pub enum EngineRequest {
    /// Take these settings into use before the next step.
    ApplySettings(Settings),
    /// Make the setup checklist's test recording and answer with what it
    /// was, or a sentence saying why there is none. No step runs meanwhile.
    TestRecording(mpsc::Sender<Result<ShortRecording, String>>),
    /// Stop or save what is in progress, then send [`AppEvent::Quit`].
    Quit,
}

/// Starts the engine thread. It sends a status only when it differs from
/// the last one sent, starting from [`Status::idle`].
pub fn spawn(
    settings: Settings,
    library: LibraryFiles,
    events: Sender<AppEvent>,
) -> mpsc::Sender<EngineRequest> {
    let (requests, received) = mpsc::channel();
    thread::Builder::new()
        .name("engine".into())
        .spawn(move || run(settings, &library, &events, &received))
        .expect("failed to start the engine thread");
    requests
}

fn run(
    mut settings: Settings,
    library: &LibraryFiles,
    events: &Sender<AppEvent>,
    requests: &Receiver<EngineRequest>,
) {
    // The one place that decides which recorder this app records with: the
    // built-in one, whose recorder process ships beside this exe.
    let recorder = BuiltInRecorder::beside_current_exe();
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
            let checks = setup::checklist(
                &settings,
                &DEADLOCK,
                recorder_checks,
                &engine.recorder().readiness(),
                videos.as_deref(),
            );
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
        note_saved(&mut engine, library);
        let seen = engine.take_seen_games();
        if !seen.is_empty() {
            let _ = events.send_blocking(AppEvent::GamesSeen(seen));
        }
        // Wait for the next step, or for a request, whichever is first.
        match requests.recv_timeout(STEP_INTERVAL) {
            Ok(EngineRequest::ApplySettings(saved)) => {
                engine.apply_settings(saved.clone());
                settings = saved;
                // Step and check the setup checklist again now, so the
                // window shows the change's effect without a wait.
                setup_checked = None;
            }
            Ok(EngineRequest::TestRecording(answer)) => {
                let tested = engine.test_recording(|status| {
                    let _ = events.send_blocking(AppEvent::Status(status.clone()));
                });
                sent = engine.status();
                let recording = match tested {
                    Ok(_) => engine
                        .recorder()
                        .last_test_recording()
                        .cloned()
                        .ok_or_else(|| "The test recording left no file.".to_string()),
                    Err(e) => Err(test_recording::explain(&e)),
                };
                // Nobody is waiting if the app is closing.
                let _ = answer.send(recording);
            }
            Ok(EngineRequest::Quit) => {
                engine.quit();
                note_saved(&mut engine, library);
                // Ends the recorder process before the app goes.
                drop(engine);
                let _ = events.send_blocking(AppEvent::Quit);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
            // Nobody is left to ask for anything; keep stepping.
            Err(RecvTimeoutError::Disconnected) => thread::sleep(STEP_INTERVAL),
        }
    }
}

/// Notes the recordings the engine has just saved in the library's index,
/// so the library knows the app made them.
fn note_saved<R: Recorder, W: GameWindow, H: Host>(
    engine: &mut Engine<R, W, H>,
    library: &LibraryFiles,
) {
    for saved in engine.take_saved_recordings() {
        library.index(|index| index.made(&saved.path, Kind::Recording));
    }
}
