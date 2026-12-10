//! The test recording: a button that records the main screen for ten
//! seconds with the built-in recorder and shows what the file turned out to
//! be. It is how the owner tries the recorder process on a real PC before
//! matches are recorded with it.
//!
//! What records is a [`TestRecorder`] global, which `main` installs. With
//! none installed the page shows nothing.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Global, SharedString, Window};
use recorder_core::recorder_process::protocol::VideoSettings;
use recorder_core::recorder_process::{RecorderProcess, ShortRecording};

/// The page's name, shown on its tab.
pub const PAGE: &str = "Recorder";
/// The element id of the button.
pub const RECORD: &str = "record-ten-seconds";
/// The element id of the line that says how it went.
pub const RESULT: &str = "test-recording-result";
/// Shown while the ten seconds run.
pub const RECORDING: &str = "Recording the screen for ten seconds…";

/// How long the button records.
const LENGTH: Duration = Duration::from_secs(10);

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

/// Installs the real test recorder: the recorder process beside the app's
/// exe, started on the first recording and kept for the next ones.
pub fn install(cx: &mut App) {
    let process = Mutex::new(RecorderProcess::beside_current_exe());
    cx.set_global(TestRecorder::new(move || {
        let mut process = process.lock().unwrap_or_else(|e| e.into_inner());
        let process = process
            .as_mut()
            .map_err(|e| format!("The app cannot tell where it is installed: {e}"))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let file = std::env::temp_dir().join(format!("test-recording-{stamp}.mp4"));
        process.record_for(file, VideoSettings::default(), LENGTH)
    }));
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
            .p_6()
            .child(
                Button::new(RECORD)
                    .label("Record ten seconds")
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
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowOptions};
    use recorder_core::mp4::Mp4Facts;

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
