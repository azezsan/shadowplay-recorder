//! The test recording: a button under the setup checklist that records
//! the screen for a few seconds with the app's recorder and shows what the
//! file turned out to be.
//!
//! What records is a [`TestRecorder`] global, which `main` installs: it
//! asks the engine thread, so the test uses the same recorder process that
//! records matches and never runs during one. With none installed nothing
//! is shown.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Global, SharedString, Window};
use recorder_core::recorder_process::ShortRecording;
use recorder_core::test_recording::TestRecordingError;

use crate::engine::EngineRequest;

/// The element id of the button.
pub const RECORD: &str = "make-test-recording";
/// The element id of the line that says how it went.
pub const RESULT: &str = "test-recording-result";
/// Shown while the test records.
pub const RECORDING: &str = "Recording the screen for a few seconds…";
const CLOSING: &str = "The app is closing.";

/// Makes one test recording and returns what it was, or a sentence saying
/// why there is none. Called off the main thread; it takes as long as the
/// recording does.
#[derive(Clone)]
pub struct TestRecorder(Arc<dyn Fn() -> Result<ShortRecording, String> + Send + Sync>);

impl Global for TestRecorder {}

impl TestRecorder {
    pub fn new(
        record: impl Fn() -> Result<ShortRecording, String> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(record))
    }
}

/// Installs the real test recorder: the engine thread, which records with
/// the app's own recorder between two steps.
pub fn install(engine: mpsc::Sender<EngineRequest>, cx: &mut App) {
    cx.set_global(TestRecorder::new(move || {
        let (answer, answered) = mpsc::channel();
        engine
            .send(EngineRequest::TestRecording(answer))
            .map_err(|_| CLOSING.to_string())?;
        answered.recv().map_err(|_| CLOSING.to_string())?
    }));
}

/// Why a test recording was refused or failed, as a sentence.
pub fn explain(error: &TestRecordingError) -> String {
    match error {
        TestRecordingError::Busy { .. } => {
            "A match is in progress, so the test was not run. Try again once it is over.".into()
        }
        TestRecordingError::NoRecordingsFolder => {
            "No recordings folder is set. Choose one in Settings, then test again.".into()
        }
        TestRecordingError::RecorderFailed { detail } => detail.clone(),
        // ShadowPlay's failures, which this app's recorder never has.
        other => format!("The test recording failed: {other:?}"),
    }
}

enum State {
    NotRun,
    Recording,
    Done(Result<ShortRecording, String>),
}

pub struct TestRecordingPage {
    state: State,
}

impl TestRecordingPage {
    pub fn new() -> Self {
        Self {
            state: State::NotRun,
        }
    }

    fn record(&mut self, cx: &mut Context<Self>) {
        let Some(recorder) = cx.try_global::<TestRecorder>().cloned() else {
            return;
        };
        if matches!(self.state, State::Recording) {
            return;
        }
        self.state = State::Recording;
        cx.notify();
        let recording = cx.background_spawn(async move { (recorder.0)() });
        cx.spawn(async move |page, cx| {
            let result = recording.await;
            if let Err(reason) = &result {
                log::warn!("the test recording failed: {reason}");
            }
            let _ = page.update(cx, |page, cx| {
                page.state = State::Done(result);
                cx.notify();
            });
        })
        .detach();
    }
}

/// A test recording in words: its length, picture, size, form, encoder and
/// sound, then where it is.
pub fn describe(recording: &ShortRecording) -> String {
    let facts = &recording.facts;
    let length = match facts.duration {
        Some(length) => format!("{:.1} s", length.as_secs_f64()),
        None => "unknown length".into(),
    };
    let megabytes = facts.bytes as f64 / 1_000_000.;
    let form = match facts.fragmented {
        true => "still fragmented",
        false => "normal MP4",
    };
    let encoded_by = match recording.hardware {
        true => "graphics card",
        false => "processor",
    };
    let sound = match facts.audio_tracks {
        0 => "no sound".to_string(),
        1 => "1 sound track".to_string(),
        tracks => format!("{tracks} sound tracks"),
    };
    format!(
        "{length} · {}×{} · {megabytes:.1} MB · {form} · {} ({encoded_by}) · {sound}\n{}",
        facts.width,
        facts.height,
        recording.encoder,
        PathBuf::from(&recording.file).display()
    )
}

impl Render for TestRecordingPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx.try_global::<TestRecorder>().is_none() {
            return v_flex();
        }
        let recording = matches!(self.state, State::Recording);
        let (result, failed): (SharedString, bool) = match &self.state {
            State::NotRun => ("".into(), false),
            State::Recording => (RECORDING.into(), false),
            State::Done(Ok(recording)) => (describe(recording).into(), false),
            State::Done(Err(reason)) => (reason.clone().into(), true),
        };
        let colour = match failed {
            true => cx.theme().danger,
            false => cx.theme().muted_foreground,
        };
        v_flex()
            .gap_2()
            .child(
                Button::new(RECORD)
                    .label("Make a test recording")
                    .outline()
                    .loading(recording)
                    .disabled(recording)
                    .on_click(cx.listener(|page, _, _, cx| page.record(cx))),
            )
            .child(Label::new(result).id(RESULT).text_sm().text_color(colour))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowOptions};
    use recorder_core::mp4::Mp4Facts;
    use recorder_core::session::Phase;

    use super::*;

    /// Opens a window showing the page alone, with `recorder` as what
    /// records.
    fn open_page(recorder: Option<TestRecorder>, cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            if let Some(recorder) = recorder {
                cx.set_global(recorder);
            }
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| TestRecordingPage::new())
            })
            .detach();
        });
        cx.run_until_parked();
    }

    fn shown(id: &'static str, cx: &mut TestAppContext) -> Option<String> {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id)?.value().map(str::to_string)
        })
        .unwrap()
    }

    /// Clicks the button and returns what the window says straight after,
    /// before the recording has had time to run.
    fn click_record(cx: &mut TestAppContext) -> Option<String> {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(RECORD, cx);
            window.render_frame(cx);
            window.find(RESULT).value().map(str::to_string)
        })
        .unwrap()
    }

    fn ten_seconds() -> ShortRecording {
        ShortRecording {
            file: "C:/Temp/test-recording-1.mp4".into(),
            encoder: "obs_nvenc_h264_tex".into(),
            hardware: true,
            facts: Mp4Facts {
                bytes: 20_480_000,
                duration: Some(Duration::from_millis(10_033)),
                width: 2560,
                height: 1440,
                video_tracks: 1,
                audio_tracks: 1,
                fragmented: false,
            },
        }
    }

    #[gpui_kit::test]
    fn the_button_records_and_then_shows_the_file_s_facts(cx: &mut TestAppContext) {
        open_page(Some(TestRecorder::new(|| Ok(ten_seconds()))), cx);
        assert_eq!(shown(RESULT, cx), None);

        let meanwhile = click_record(cx);
        cx.run_until_parked();

        assert_eq!(meanwhile.as_deref(), Some(RECORDING));
        assert_eq!(
            shown(RESULT, cx).unwrap(),
            "10.0 s · 2560×1440 · 20.5 MB · normal MP4 · obs_nvenc_h264_tex (graphics card) \
             · 1 sound track\nC:/Temp/test-recording-1.mp4"
        );
    }

    #[gpui_kit::test]
    fn a_recording_that_fails_shows_why(cx: &mut TestAppContext) {
        let reason = "The recording did not start: no encoder started";
        open_page(Some(TestRecorder::new(move || Err(reason.into()))), cx);

        click_record(cx);
        cx.run_until_parked();

        assert_eq!(shown(RESULT, cx).as_deref(), Some(reason));
    }

    #[gpui_kit::test]
    fn the_button_can_be_used_again_after_a_recording(cx: &mut TestAppContext) {
        let runs = Arc::new(Mutex::new(0));
        let counted = runs.clone();
        let recorder = TestRecorder::new(move || {
            let mut runs = counted.lock().unwrap();
            *runs += 1;
            Err(format!("run {runs}"))
        });
        open_page(Some(recorder), cx);

        click_record(cx);
        cx.run_until_parked();
        click_record(cx);
        cx.run_until_parked();

        assert_eq!(shown(RESULT, cx).as_deref(), Some("run 2"));
    }

    #[gpui_kit::test]
    fn a_click_while_recording_does_not_start_a_second_one(cx: &mut TestAppContext) {
        let runs = Arc::new(Mutex::new(0));
        let counted = runs.clone();
        let recorder = TestRecorder::new(move || {
            *counted.lock().unwrap() += 1;
            Ok(ten_seconds())
        });
        open_page(Some(recorder), cx);

        click_record(cx);
        click_record(cx);
        cx.run_until_parked();

        assert_eq!(*runs.lock().unwrap(), 1);
    }

    #[gpui_kit::test]
    fn with_nothing_to_record_with_there_is_no_button(cx: &mut TestAppContext) {
        open_page(None, cx);

        let window = cx.windows()[0];
        let button = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(RECORD).is_some()
            })
            .unwrap();

        assert!(!button);
    }

    #[gpui_kit::test]
    fn the_installed_recorder_asks_the_engine_thread(cx: &mut TestAppContext) {
        let (requests, received) = mpsc::channel();
        // An engine thread that answers one request with a failure.
        let engine = std::thread::spawn(move || match received.recv() {
            Ok(EngineRequest::TestRecording(answer)) => {
                answer.send(Err("from the engine thread".into())).unwrap();
            }
            _ => panic!("expected a test recording to be asked for"),
        });
        cx.update(|cx| install(requests, cx));
        let recorder = cx.update(|cx| cx.global::<TestRecorder>().clone());

        let result = (recorder.0)();

        engine.join().unwrap();
        assert_eq!(result.unwrap_err(), "from the engine thread");
    }

    #[test]
    fn a_refused_or_failed_test_is_put_into_a_sentence() {
        assert_eq!(
            explain(&TestRecordingError::Busy {
                phase: Phase::Recording
            }),
            "A match is in progress, so the test was not run. Try again once it is over."
        );
        assert_eq!(
            explain(&TestRecordingError::NoRecordingsFolder),
            "No recordings folder is set. Choose one in Settings, then test again."
        );
        assert_eq!(
            explain(&TestRecordingError::RecorderFailed {
                detail: "The recorder found no video encoder.".into()
            }),
            "The recorder found no video encoder."
        );
    }

    #[test]
    fn a_processor_encoded_file_with_no_sound_is_described_as_such() {
        let mut recording = ten_seconds();
        recording.encoder = "obs_x264".into();
        recording.hardware = false;
        recording.facts.audio_tracks = 0;
        recording.facts.fragmented = true;
        recording.facts.duration = None;

        assert_eq!(
            describe(&recording),
            "unknown length · 2560×1440 · 20.5 MB · still fragmented · obs_x264 (processor) \
             · no sound\nC:/Temp/test-recording-1.mp4"
        );
    }
}
