//! The engine thread: steps `recorder-core`'s engine once a second for the
//! life of the app and sends each new status to the main thread. It also
//! checks the setup checklist every few seconds and sends it when it changes.
//! After every step it works out the one notice the Status page shows, from
//! what the recorder lists and the other recorders found running, and sends
//! it when it changes.
//! It also notes each recording the engine saved in the library's index as
//! one the app made, and gives the engine the library's items for its
//! retention rule to work on.
//! In a OneDrive or Dropbox folder, with "Free up space" on, each file it
//! saved is handed to the provider to free once its thumbnail is cached.
//!
//! A screenshot that was taken is answered here with the shutter sound.
//! While one is being taken the engine is stepped many times a second, so
//! the sound follows the press and not the next whole second.
//!
//! The thread owns the recorder, and with it the recorder process. Both end
//! with the thread, after a recording in progress was saved.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
use recorder_core::built_in::BuiltInRecorder;
use recorder_core::engine::{ClipNews, Engine, Host, STEP_INTERVAL, Status, SystemHost};
use recorder_core::game::{DEADLOCK, KNOWN_GAMES};
use recorder_core::hotkeys::Action;
use recorder_core::library::Kind;
use recorder_core::notices::{self, OtherRecorders};
use recorder_core::platform::ProcessWindow;
use recorder_core::recorder::Recorder;
use recorder_core::recorder_process::ShortRecording;
use recorder_core::session::GameWindow;
use recorder_core::session::Phase;
use recorder_core::session::Saved;
use recorder_core::settings::Settings;
use recorder_core::setup;

use crate::app::AppEvent;
use crate::library::LibraryFiles;
use crate::pages::test_recording;

/// How often the setup checklist is checked again. A check reads Steam's
/// files, so it does not run on every step.
const SETUP_RECHECK_INTERVAL: Duration = Duration::from_secs(3);
/// How often other recorders are looked for. A look lists every process.
const OTHER_RECORDERS_INTERVAL: Duration = Duration::from_secs(30);
/// How often the engine is stepped while a screenshot is being taken.
const SCREENSHOT_STEP: Duration = Duration::from_millis(50);
/// Look back (#89): how often the engine is stepped while what instant
/// replay holds is fetched for the look-back window, which is open and
/// waiting.
const LOOK_BACK_STEP: Duration = Duration::from_millis(50);

/// What the engine thread is asked to do between steps.
// The settings are far larger than the other requests, and a request is
// rare and read once, so they are not boxed.
#[allow(clippy::large_enum_variant)]
pub enum EngineRequest {
    /// Take these settings into use before the next step.
    ApplySettings(Settings),
    /// Make the setup checklist's test recording and answer with what it
    /// was, or a sentence saying why there is none. No step runs meanwhile.
    TestRecording(mpsc::Sender<Result<ShortRecording, String>>),
    /// Stop or save what is in progress, then send [`AppEvent::Quit`].
    Quit,

    /// Do what a hotkey or the tray asked for.
    Act(Action),

    // Look back (#89).
    /// The player closed the look-back window in the window itself.
    LookBackClosed,
}

/// Starts the engine thread. It sends a status only when it differs from
/// the last one sent, starting from [`Status::idle`]. `told_file` is where
/// it remembers which other recorders the user was told about.
pub fn spawn(
    settings: Settings,
    told_file: Option<PathBuf>,
    // Where the recorder keeps what it learns about video encoders that
    // fail; without one that is forgotten at exit.
    encoder_memory: Option<PathBuf>,
    // Look back (#89): where what instant replay holds is fetched to.
    look_back_folder: Option<PathBuf>,
    library: LibraryFiles,
    events: Sender<AppEvent>,
) -> mpsc::Sender<EngineRequest> {
    let (requests, received) = mpsc::channel();
    thread::Builder::new()
        .name("engine".into())
        .spawn(move || {
            run(
                settings,
                told_file.as_deref(),
                encoder_memory,
                look_back_folder,
                &library,
                &events,
                &received,
            )
        })
        .expect("failed to start the engine thread");
    requests
}

fn run(
    mut settings: Settings,
    told_file: Option<&Path>,
    encoder_memory: Option<PathBuf>,
    look_back_folder: Option<PathBuf>,
    library: &LibraryFiles,
    events: &Sender<AppEvent>,
    requests: &Receiver<EngineRequest>,
) {
    // The one place that decides which recorder this app records with: the
    // built-in one, whose recorder process ships beside this exe.
    let mut recorder = BuiltInRecorder::beside_current_exe();
    if let Some(file) = encoder_memory {
        recorder = recorder.with_memory(file);
    }
    // Instant replay on disk (#82): its ring lives under the app's local
    // data folder or beside it on another disk, never in the library.
    let data_folder = dirs::data_local_dir().map(|folder| folder.join(crate::DATA_FOLDER));
    if let Some(folder) = &data_folder {
        crate::replay_disk::allow(&mut recorder, folder, library.cloud.clone());
    }
    let recorder_checks = recorder.setup_checks();
    let mut engine = Engine::new(KNOWN_GAMES, recorder, ProcessWindow::default(), SystemHost);
    engine.apply_settings(settings.clone());
    if let Some(folder) = &data_folder {
        engine.keep_replay_journal_in(crate::replay_disk::journal(folder));
    }
    // The retention rule works on what the library's index says the app
    // made and the user has not kept.
    engine.manage_library({
        let library = library.clone();
        move |root| library.items(root)
    });
    // In a cloud folder the rule frees local copies or does nothing.
    engine.manage_cloud(library.cloud.clone());
    // Look back (#89): what instant replay holds is fetched into the app's
    // own folder, and the window does not open over exclusive full screen.
    if let Some(folder) = look_back_folder {
        engine.look_back_in(folder);
    }
    engine.look_back_over(recorder_core::platform::exclusive_full_screen);
    let videos = dirs::video_dir();
    let started = Instant::now();
    let mut sent = Status::idle();
    let mut checklist = None;
    let mut setup_checked: Option<Instant> = None;
    let mut others = told_file.map_or_else(OtherRecorders::default, OtherRecorders::load);
    let mut others_looked: Option<Instant> = None;
    let mut notice = None;
    let mut capture_notice: Option<String> = None;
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
        for screenshot in engine.take_screenshots() {
            library.index(|index| index.made(&screenshot.file, Kind::Screenshot));
            free_up(&settings, library, &screenshot.file);
            // Kept out of a recording: the recorder process records no
            // sound of the app's, and says when it cannot help it.
            if !screenshot.silent {
                recorder_media::shutter::play();
            }
        }
        if engine.take_window_request() {
            let _ = events.send_blocking(AppEvent::ShowWindow);
        }
        note_saved(&mut engine, library, &settings);
        if others_looked.is_none_or(|at| at.elapsed() >= OTHER_RECORDERS_INTERVAL) {
            others_looked = Some(Instant::now());
            let game_running = sent.phase != Phase::Idle;
            let told = others.look(&notices::running_on_this_pc(), game_running);
            if let (true, Some(file)) = (told, told_file)
                && let Err(e) = others.save(file)
            {
                log::warn!("could not remember which other recorders were told: {e}");
            }
        }
        let holding = engine.recorder().notices().into_iter();
        let now = notices::most_important(holding.chain(others.notices()));
        if now != notice {
            notice = now.clone();
            let _ = events.send_blocking(AppEvent::Notice(now));
        }
        let seen = engine.take_seen_games();
        if !seen.is_empty() {
            let _ = events.send_blocking(AppEvent::GamesSeen(seen));
        }
        if engine.recorder().capture_notice() != capture_notice.as_deref() {
            capture_notice = engine.recorder().capture_notice().map(str::to_string);
            let _ = events.send_blocking(AppEvent::CaptureNotice(capture_notice.clone()));
        }
        // Instant replay (#81).
        note_clips(engine.take_clip_news(), library, events);
        // Look back (#89).
        tell_look_back(engine.take_look_back_news(), events);
        // Wait for the next step, or for a request, whichever is first.
        let wait = match engine.is_taking_screenshot() {
            true => SCREENSHOT_STEP,
            false if engine.is_fetching_look_back() => LOOK_BACK_STEP,
            false => STEP_INTERVAL,
        };
        match requests.recv_timeout(wait) {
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
                note_saved(&mut engine, library, &settings);
                // A clip the app waited for on its way out.
                note_clips(engine.take_clip_news(), library, events);
                tell_look_back(engine.take_look_back_news(), events);
                // Ends the recorder process before the app goes.
                drop(engine);
                let _ = events.send_blocking(AppEvent::Quit);
                return;
            }
            // The step that follows shows what it did.
            Ok(EngineRequest::Act(action)) => {
                engine.act(action, started.elapsed(), SystemTime::now());
                // Look back (#89): the window opens or closes at the
                // press, not at the next step.
                tell_look_back(engine.take_look_back_news(), events);
            }
            Ok(EngineRequest::LookBackClosed) => engine.look_back_closed(),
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
    settings: &Settings,
) {
    for saved in engine.take_saved_recordings() {
        note_recording(&saved, library);
        free_up(settings, library, &saved.file);
    }
}

/// Notes in the library's index that the app made `saved`, with its marks
/// and the match it is of.
fn note_recording(saved: &Saved, library: &LibraryFiles) {
    library.index(|index| {
        index.made(&saved.file, Kind::Recording);
        index.mark(&saved.file, &saved.marks);
    });
    note_match(saved, library);
}

/// "Free up space" for a file the app has just saved (#47): in a OneDrive
/// or Dropbox folder its thumbnail is cached and the provider is asked to
/// free its local copy. Does nothing with the setting off or anywhere
/// else.
fn free_up(settings: &Settings, library: &LibraryFiles, file: &Path) {
    if let Some(root) = settings.recordings_folder.as_deref()
        && settings.free_up_space
    {
        crate::library::free_up_saved(library, Path::new(root), file);
    }
}

/// Instant replay (#81): notes the clips the engine has just saved in the
/// library's index, and tells the window what became of each save.
fn note_clips(clips: Vec<ClipNews>, library: &LibraryFiles, events: &Sender<AppEvent>) {
    for news in clips {
        // A recovered clip (#82) is the app's too.
        if let ClipNews::Saved { file } | ClipNews::Recovered { file } = &news {
            library.index(|index| index.made(file, Kind::Clip));
        }
        let _ = events.send_blocking(AppEvent::Clip(news));
    }
}

/// Look back (#89): hands what the engine said about the look-back window
/// to the main thread, which owns the window.
fn tell_look_back(news: Vec<recorder_core::look_back::News>, events: &Sender<AppEvent>) {
    for news in news {
        let _ = events.send_blocking(AppEvent::LookBack(news));
    }
}

/// Notes a match recording's match id in the library's index (#44). The
/// file's name carries it too, unless the recording could not be named.
fn note_match(saved: &Saved, library: &LibraryFiles) {
    if let Some(match_id) = &saved.match_id {
        library.index(|index| index.of_match(&saved.file, match_id));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_saved_match_recording_s_match_id_goes_into_the_library_s_index() {
        let folder = tempfile::TempDir::new().unwrap();
        // A recording that could not be named stays as the recorder wrote it.
        let file = folder.path().join("recording-1796756580.mp4");
        fs::write(&file, b"video").unwrap();
        let library = LibraryFiles::in_memory();
        let saved = Saved {
            file: file.clone(),
            marks: Vec::new(),
            game: Some("Deadlock".into()),
            started: SystemTime::now(),
            match_id: Some("81038409".into()),
        };

        note_match(&saved, &library);
        note_match(
            &Saved {
                file: folder.path().join("by hand.mp4"),
                match_id: None,
                ..saved
            },
            &library,
        );

        let noted = |name: &str| library.index(|index| index.match_id(&folder.path().join(name)));
        assert_eq!(
            noted("recording-1796756580.mp4").as_deref(),
            Some("81038409")
        );
        assert_eq!(noted("by hand.mp4"), None);
    }

    #[test]
    fn a_saved_recording_is_noted_with_its_marks() {
        let folder = tempfile::TempDir::new().unwrap();
        let file = folder.path().join("Deadlock 2026-12-10 21-03-11.mp4");
        fs::write(&file, b"video").unwrap();
        let library = LibraryFiles::in_memory();
        let marks = vec![Duration::from_secs(10), Duration::from_secs(95)];

        note_recording(
            &Saved {
                file: file.clone(),
                marks: marks.clone(),
                game: Some("Deadlock".into()),
                started: SystemTime::now(),
                match_id: None,
            },
            &library,
        );

        library.index(|index| {
            assert_eq!(index.made_as(&file), Some(Kind::Recording));
            assert_eq!(index.marks(&file), marks);
        });
    }

    // Cloud folders (#47).

    use recorder_core::cloud::Presence;
    use recorder_core::cloud::testing::FakePc;

    /// A screenshot saved in a game's folder under `root`.
    fn saved_picture(root: &Path) -> PathBuf {
        let file = root
            .join("Deadlock")
            .join("Deadlock 2026-12-10 21-03-11.png");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        image::RgbImage::new(64, 36).save(&file).unwrap();
        file
    }

    fn settings_in(root: &Path) -> Settings {
        Settings {
            recordings_folder: Some(root.to_string_lossy().into_owned()),
            ..Settings::default()
        }
    }

    #[test]
    fn a_file_saved_in_onedrive_has_its_thumbnail_cached_and_is_then_freed() {
        let root = tempfile::TempDir::new().unwrap();
        let data = tempfile::TempDir::new().unwrap();
        let pc = FakePc::with_onedrive(root.path());
        let library = LibraryFiles::in_folder(data.path()).with_pc(pc.clone());
        let file = saved_picture(root.path());

        free_up(&settings_in(root.path()), &library, &file);

        assert_eq!(pc.freed(), std::slice::from_ref(&file));
        let items = library.items(root.path()).unwrap();
        assert_eq!(items[0].presence, Presence::OnlineOnly);
        assert!(library.thumbnails.file(&items[0]).exists());
        assert_eq!(items[0].facts.unwrap().picture, Some((64, 36)));
        // What the library page shows of it comes from the cache alone.
        assert!(
            crate::library::thumbnail(&items[0], &library)
                .picture
                .is_some()
        );
    }

    #[test]
    fn a_saved_file_is_freed_only_with_free_up_space_on_and_where_the_provider_frees() {
        let root = tempfile::TempDir::new().unwrap();
        let file = saved_picture(root.path());
        let on = settings_in(root.path());
        let off = Settings {
            free_up_space: false,
            ..on.clone()
        };

        // Switched off, in OneDrive.
        let pc = FakePc::with_onedrive(root.path());
        let library = LibraryFiles::in_memory().with_pc(pc.clone());
        free_up(&off, &library, &file);
        assert_eq!(pc.freed(), [] as [PathBuf; 0]);

        // No cloud folder.
        let pc = FakePc::new();
        let library = LibraryFiles::in_memory().with_pc(pc.clone());
        free_up(&on, &library, &file);
        assert_eq!(pc.freed(), [] as [PathBuf; 0]);

        // Google Drive, whose disk holds `My Drive`.
        let disk = tempfile::TempDir::new().unwrap();
        let my_drive = disk.path().join("My Drive");
        let file = saved_picture(&my_drive);
        let pc = FakePc::with_google_drive(disk.path());
        let library = LibraryFiles::in_memory().with_pc(pc.clone());
        free_up(&settings_in(&my_drive), &library, &file);
        assert_eq!(pc.freed(), [] as [PathBuf; 0]);
    }

    // Instant replay (#81).
    #[test]
    fn a_saved_clip_is_noted_as_a_clip_and_every_save_is_told() {
        let folder = tempfile::TempDir::new().unwrap();
        let file = folder.path().join("Hollow Mole 2026-12-10 21-04-09.mp4");
        fs::write(&file, b"video").unwrap();
        let library = LibraryFiles::in_memory();
        let (events, told) = async_channel::unbounded();
        let refused = ClipNews::NotSaved {
            why: "Instant replay is off.".into(),
        };

        note_clips(
            vec![ClipNews::Saved { file: file.clone() }, refused.clone()],
            &library,
            &events,
        );

        assert_eq!(
            library.index(|index| index.made_as(&file)),
            Some(Kind::Clip)
        );
        let told: Vec<_> = std::iter::from_fn(|| told.try_recv().ok())
            .map(|event| match event {
                AppEvent::Clip(news) => news,
                other => panic!("told {other:?}"),
            })
            .collect();
        assert_eq!(told, [ClipNews::Saved { file }, refused]);
    }

    // Instant replay on disk (#82).
    #[test]
    fn a_recovered_clip_is_noted_as_a_clip_and_told() {
        let folder = tempfile::TempDir::new().unwrap();
        let file = folder.path().join("Hollow Mole 2026-12-10 21-04-09.mp4");
        fs::write(&file, b"video").unwrap();
        let library = LibraryFiles::in_memory();
        let (events, told) = async_channel::unbounded();

        note_clips(
            vec![ClipNews::Recovered { file: file.clone() }],
            &library,
            &events,
        );

        assert_eq!(
            library.index(|index| index.made_as(&file)),
            Some(Kind::Clip)
        );
        assert!(matches!(
            told.try_recv(),
            Ok(AppEvent::Clip(ClipNews::Recovered { .. }))
        ));
    }
}
