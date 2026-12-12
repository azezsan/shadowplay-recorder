//! The ShadowPlay recorder: starts and stops a ShadowPlay recording with
//! record commands sent through the overlay.
//!
//! A recording counts as started only once a new video file appears in the
//! recordings folder: the overlay's reply is not trusted as proof. A command
//! that was sent but not acknowledged is treated as sent for the same reason.
//!
//! Rules it enforces:
//! - The start command is re-sent on an interval until a recording file
//!   appears or the start window runs out.
//! - Before each send the game is brought to the foreground, because
//!   ShadowPlay only records the game it considers active.
//! - A stop is never sent unless a recording file exists, because a stop
//!   with nothing recording would start a recording instead.
//! - After the stop, the file is handed over once it has stopped growing.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::game::GameIdentity;
use crate::overlay::{OverlayError, RecordChannel, RecordCommand};
use crate::recorder::{
    Capabilities, RECORDING_EXTENSIONS, Recorder, RecorderCheck, StartState, has_extension,
};
use crate::session::GameWindow;
use crate::settings::Settings;
use crate::test_recording::{self, TestRecordingError, TestRecordingTiming};

/// Pause between focusing the game and sending the record command, so the
/// overlay notices which game is active.
pub const FOCUS_SETTLE: Duration = Duration::from_millis(1500);

/// When the start command is sent and re-sent.
#[derive(Debug, Clone, Copy)]
pub struct StartTiming {
    /// Wait after the recording is asked for before the first start
    /// command, so the fullscreen load settles.
    pub delay: Duration,
    /// The start window: keep retrying the start for this long.
    pub window: Duration,
    /// Gap between start commands. Must exceed ShadowPlay's file-creation
    /// latency, or a retry would toggle off a recording that just started.
    pub attempt_interval: Duration,
}

impl Default for StartTiming {
    fn default() -> Self {
        Self {
            delay: Duration::from_secs(4),
            window: Duration::from_secs(120),
            attempt_interval: Duration::from_secs(15),
        }
    }
}

/// How long `finished_file` waits for the file to settle.
#[derive(Debug, Clone, Copy)]
pub struct FinishTiming {
    pub stable_for: Duration,
    pub poll: Duration,
    pub give_up_after: Duration,
}

impl Default for FinishTiming {
    fn default() -> Self {
        Self {
            stable_for: Duration::from_secs(1),
            poll: Duration::from_millis(500),
            give_up_after: Duration::from_secs(30),
        }
    }
}

struct StartAttempt {
    deadline: Duration,
    next_send_at: Duration,
    sends: u32,
    /// The current send was deferred once to let focus settle.
    focus_settling: bool,
}

pub struct ShadowPlayRecorder<C: RecordChannel, W: GameWindow> {
    folder: PathBuf,
    channel: C,
    /// The game's window, focused before each start command.
    window: W,
    focus_before_start: bool,
    start_timing: StartTiming,
    finish_timing: FinishTiming,
    test_recording_timing: TestRecordingTiming,
    /// Since when a recording file counts as the current recording's; set
    /// from `start` until `stop`.
    since: Option<SystemTime>,
    start: Option<StartAttempt>,
    /// A recording file was seen for the current recording.
    confirmed: bool,
    /// Since when the file of the recording just stopped was written.
    stopped_since: Option<SystemTime>,
}

impl<C: RecordChannel, W: GameWindow> ShadowPlayRecorder<C, W> {
    pub fn new(channel: C, window: W) -> Self {
        Self {
            folder: PathBuf::new(),
            channel,
            window,
            focus_before_start: true,
            start_timing: StartTiming::default(),
            finish_timing: FinishTiming::default(),
            test_recording_timing: TestRecordingTiming::default(),
            since: None,
            start: None,
            confirmed: false,
            stopped_since: None,
        }
    }

    pub fn with_start_timing(mut self, timing: StartTiming) -> Self {
        self.start_timing = timing;
        self
    }

    pub fn with_finish_timing(mut self, timing: FinishTiming) -> Self {
        self.finish_timing = timing;
        self
    }

    /// Replaces how long a test recording runs and waits; tests shorten it.
    pub fn with_test_recording_timing(mut self, timing: TestRecordingTiming) -> Self {
        self.test_recording_timing = timing;
        self
    }

    pub fn channel(&self) -> &C {
        &self.channel
    }

    pub fn channel_mut(&mut self) -> &mut C {
        &mut self.channel
    }

    fn wait_until_stable(&self, since: SystemTime) -> Option<PathBuf> {
        let timing = self.finish_timing;
        let deadline = Instant::now() + timing.give_up_after;
        let mut last: Option<(PathBuf, u64, Instant)> = None;
        while Instant::now() < deadline {
            if let Some(path) = newest_recording_since(&self.folder, since) {
                let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(u64::MAX);
                match &last {
                    Some((p, s, unchanged_since)) if *p == path && *s == size => {
                        if unchanged_since.elapsed() >= timing.stable_for {
                            return Some(path);
                        }
                    }
                    _ => last = Some((path, size, Instant::now())),
                }
            }
            thread::sleep(timing.poll);
        }
        None
    }
}

impl<C: RecordChannel, W: GameWindow> Recorder for ShadowPlayRecorder<C, W> {
    /// ShadowPlay can do all three, but not through record commands.
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn setup_checks(&self) -> &'static [RecorderCheck] {
        &[RecorderCheck::Overlay]
    }

    fn apply_settings(&mut self, settings: &Settings) {
        self.focus_before_start = settings.focus_on_match_start;
    }

    /// ShadowPlay records whichever game is in the foreground, so all there
    /// is to follow is the game's window.
    fn follow(&mut self, game: &GameIdentity) {
        self.window.follow(game);
    }

    /// ShadowPlay saves where the NVIDIA App is set to; this is where its
    /// files are looked for.
    fn set_recordings_folder(&mut self, folder: &Path) {
        self.folder = folder.to_path_buf();
    }

    /// Sends nothing yet: `start_state` sends the start command and re-sends
    /// it through the start window.
    fn start(&mut self, since: SystemTime, now: Duration) {
        self.since = Some(since);
        self.confirmed = false;
        self.start = Some(StartAttempt {
            deadline: now + self.start_timing.window,
            next_send_at: now + self.start_timing.delay,
            sends: 0,
            focus_settling: false,
        });
    }

    fn start_state(&mut self, now: Duration) -> StartState {
        if self.confirmed {
            return StartState::Started;
        }
        let (Some(attempt), Some(since)) = (&mut self.start, self.since) else {
            return StartState::Failed;
        };

        if newest_recording_since(&self.folder, since).is_some() {
            log::info!("recording confirmed after {} send(s)", attempt.sends);
            self.confirmed = true;
            self.start = None;
            return StartState::Started;
        }
        if now >= attempt.deadline {
            log::warn!(
                "no recording appeared within {:?} after {} send(s); this match is not recorded",
                self.start_timing.window,
                attempt.sends
            );
            self.start = None;
            return StartState::Failed;
        }
        if now < attempt.next_send_at {
            return StartState::Starting;
        }

        // The player may have switched away since the last attempt. Focus the
        // game, defer this send once so the overlay notices, then send whether
        // or not the focus took.
        if self.focus_before_start && !attempt.focus_settling && !self.window.is_foreground() {
            log::info!("the game is not in the foreground; focusing it before the record command");
            self.window.focus();
            attempt.focus_settling = true;
            attempt.next_send_at = now + FOCUS_SETTLE;
            return StartState::Starting;
        }

        attempt.focus_settling = false;
        let _ = send(&mut self.channel, RecordCommand::Start);
        attempt.sends += 1;
        attempt.next_send_at = now + self.start_timing.attempt_interval;
        log::info!(
            "start command #{} sent; waiting for a recording file",
            attempt.sends
        );
        StartState::Starting
    }

    /// When no recording was confirmed the folder is checked for one that
    /// started late or was started by hand, so a stop is never sent blind.
    fn stop(&mut self) -> bool {
        self.start = None;
        let confirmed = std::mem::take(&mut self.confirmed);
        let Some(since) = self.since.take() else {
            return false;
        };
        if !confirmed {
            match newest_recording_since(&self.folder, since) {
                Some(path) => log::info!("found a manually started recording ({path:?})"),
                None => {
                    log::info!("no recording in progress; nothing to stop");
                    return false;
                }
            }
        }
        let _ = send(&mut self.channel, RecordCommand::Stop);
        self.stopped_since = Some(since);
        true
    }

    /// Waits for the newest recording to stop growing.
    fn finished_file(&mut self) -> Option<PathBuf> {
        let since = self.stopped_since.take()?;
        let recording = self.wait_until_stable(since);
        if recording.is_none() {
            log::warn!(
                "no finished recording appeared in {:?} within {:?}",
                self.folder,
                self.finish_timing.give_up_after
            );
        }
        recording
    }

    fn test_recording(&mut self) -> Result<PathBuf, TestRecordingError> {
        test_recording::run(&mut self.channel, &self.folder, self.test_recording_timing)
    }
}

/// Sends a record command. One sent without a reply counts as sent, because
/// the overlay's reply is not trusted either way: the file is the proof.
pub(crate) fn send(
    channel: &mut impl RecordChannel,
    command: RecordCommand,
) -> Result<(), OverlayError> {
    match channel.send(command) {
        Ok(()) => {
            log::info!("{command:?} command accepted by the overlay");
            Ok(())
        }
        Err(OverlayError::NoAck(e)) => {
            log::info!("{command:?} command sent, no reply ({e})");
            Ok(())
        }
        Err(e) => {
            log::warn!("{command:?} command failed: {e}");
            Err(e)
        }
    }
}

/// Newest recording in `folder` modified at or after `since`.
pub fn newest_recording_since(folder: &Path, since: SystemTime) -> Option<PathBuf> {
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|e| has_extension(&e.path(), &RECORDING_EXTENSIONS))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let modified = meta.modified().ok()?;
            (meta.is_file() && modified >= since).then(|| (modified, e.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;
    use crate::session::testing::FakeWindow;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Ok,
        Fail,
        NoAck,
        /// The overlay answers and refuses every command.
        Reject,
    }

    /// Stands in for the overlay. A start that takes effect creates a
    /// recording file the way ShadowPlay would, so file confirmation works.
    struct FakeChannel {
        sent: Vec<RecordCommand>,
        folder: Option<PathBuf>,
        mode: Mode,
        /// The first N start commands fail, to exercise the resend loop.
        fail_first: usize,
        /// A start's file appears this long after the command, as when
        /// ShadowPlay is slow to create it.
        late_by: Option<Duration>,
    }

    impl FakeChannel {
        fn new(folder: Option<&Path>, mode: Mode) -> Self {
            Self {
                sent: Vec::new(),
                folder: folder.map(Path::to_path_buf),
                mode,
                fail_first: 0,
                late_by: None,
            }
        }

        fn stops(&self) -> usize {
            self.sent
                .iter()
                .filter(|c| **c == RecordCommand::Stop)
                .count()
        }

        fn create_recording(&self) {
            let Some(folder) = &self.folder else { return };
            let path = folder.join(IN_PROGRESS);
            let write = move || {
                if !path.exists() {
                    fs::write(&path, vec![b'x'; 1024]).unwrap();
                    let file = File::options().write(true).open(&path).unwrap();
                    file.set_modified(SystemTime::now() + Duration::from_secs(5))
                        .unwrap();
                }
            };
            match self.late_by {
                Some(delay) => {
                    thread::spawn(move || {
                        thread::sleep(delay);
                        write();
                    });
                }
                None => write(),
            }
        }
    }

    impl RecordChannel for FakeChannel {
        fn send(&mut self, command: RecordCommand) -> Result<(), OverlayError> {
            self.sent.push(command);
            let is_start = command == RecordCommand::Start;
            let starts = self.sent.len() - self.stops();
            if is_start && starts <= self.fail_first {
                return Err(OverlayError::Unavailable("overlay busy (test)".into()));
            }
            match self.mode {
                Mode::Fail => Err(OverlayError::Unavailable("unreachable (test)".into())),
                Mode::Reject => Err(OverlayError::Rejected("busy (test)".into())),
                Mode::NoAck => {
                    if is_start {
                        self.create_recording();
                    }
                    Err(OverlayError::NoAck("no ack (test)".into()))
                }
                Mode::Ok => {
                    if is_start {
                        self.create_recording();
                    }
                    Ok(())
                }
            }
        }
    }

    type TestRecorder = ShadowPlayRecorder<FakeChannel, FakeWindow>;

    const IN_PROGRESS: &str = "DefaultShadowPlay.mp4";

    /// A recorder that starts at once, retries every 5 seconds and waits
    /// only briefly for files.
    fn recorder(folder: &Path, channel: FakeChannel, window: FakeWindow) -> TestRecorder {
        let mut recorder = ShadowPlayRecorder::new(channel, window)
            .with_start_timing(StartTiming {
                delay: Duration::ZERO,
                window: Duration::from_secs(120),
                attempt_interval: Duration::from_secs(5),
            })
            .with_finish_timing(FinishTiming {
                stable_for: Duration::from_millis(20),
                poll: Duration::from_millis(10),
                give_up_after: Duration::from_millis(500),
            })
            .with_test_recording_timing(TestRecordingTiming {
                length: Duration::ZERO,
                late_file_grace: Duration::from_millis(300),
                poll: Duration::from_millis(10),
            });
        recorder.set_recordings_folder(folder);
        recorder
    }

    /// A recorder whose overlay records into `folder`.
    fn working(folder: &Path) -> TestRecorder {
        let channel = FakeChannel::new(Some(folder), Mode::Ok);
        recorder(folder, channel, FakeWindow::in_front())
    }

    /// A recorder whose overlay cannot be reached.
    fn unreachable(folder: &Path, window: FakeWindow) -> TestRecorder {
        recorder(folder, FakeChannel::new(None, Mode::Fail), window)
    }

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    fn sent(recorder: &TestRecorder) -> &[RecordCommand] {
        &recorder.channel().sent
    }

    #[test]
    fn finds_only_recordings_newer_than_the_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let before = SystemTime::now() - Duration::from_secs(1);
        fs::write(dir.path().join("rec.MP4"), b"x").unwrap();
        fs::write(dir.path().join("notes.txt"), b"x").unwrap();

        let found = newest_recording_since(dir.path(), before).unwrap();
        assert_eq!(found.file_name().unwrap(), "rec.MP4");
        let later = SystemTime::now() + Duration::from_secs(100);
        assert_eq!(newest_recording_since(dir.path(), later), None);
        assert_eq!(
            newest_recording_since(&dir.path().join("gone"), before),
            None
        );
    }

    #[test]
    fn a_start_is_confirmed_by_the_recording_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = working(dir.path());
        assert_eq!(r.start_state(secs(99.0)), StartState::Failed, "not asked");

        r.start(SystemTime::now(), secs(100.0));
        assert!(sent(&r).is_empty(), "nothing is sent until the first poll");
        assert_eq!(r.start_state(secs(100.0)), StartState::Starting);
        assert_eq!(sent(&r), [RecordCommand::Start]);
        assert_eq!(
            r.start_state(secs(101.0)),
            StartState::Started,
            "confirmed once the file appears"
        );
        assert_eq!(r.start_state(secs(200.0)), StartState::Started);
        assert_eq!(sent(&r), [RecordCommand::Start]);

        assert!(r.stop());
        assert_eq!(sent(&r), [RecordCommand::Start, RecordCommand::Stop]);
        assert_eq!(r.finished_file(), Some(dir.path().join(IN_PROGRESS)));
        assert_eq!(r.start_state(secs(201.0)), StartState::Failed);
    }

    #[test]
    fn waits_out_the_start_delay_before_the_first_start_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = working(dir.path()).with_start_timing(StartTiming::default());
        r.start(SystemTime::now(), secs(100.0));
        assert_eq!(r.start_state(secs(103.0)), StartState::Starting);
        assert!(sent(&r).is_empty());
        r.start_state(secs(104.0));
        assert_eq!(sent(&r), [RecordCommand::Start]);
    }

    #[test]
    fn retries_the_start_until_a_recording_appears() {
        let dir = tempfile::tempdir().unwrap();
        let mut channel = FakeChannel::new(Some(dir.path()), Mode::Ok);
        channel.fail_first = 2;
        let mut r = recorder(dir.path(), channel, FakeWindow::in_front());

        r.start(SystemTime::now(), secs(100.0));
        r.start_state(secs(100.0));
        assert_eq!(sent(&r).len(), 1);
        r.start_state(secs(101.0));
        assert_eq!(sent(&r).len(), 1, "no send before the interval elapses");
        assert_eq!(r.start_state(secs(105.0)), StartState::Starting);
        assert_eq!(sent(&r).len(), 2);
        r.start_state(secs(110.0));
        assert_eq!(sent(&r).len(), 3);
        assert_eq!(r.start_state(secs(111.0)), StartState::Started);
    }

    #[test]
    fn gives_up_after_the_start_window_and_never_stops_blind() {
        let dir = tempfile::tempdir().unwrap();
        let mut r =
            unreachable(dir.path(), FakeWindow::in_front()).with_start_timing(StartTiming {
                delay: Duration::ZERO,
                window: Duration::from_secs(10),
                attempt_interval: Duration::from_secs(5),
            });

        r.start(SystemTime::now(), secs(100.0));
        assert_eq!(r.start_state(secs(100.0)), StartState::Starting);
        assert_eq!(r.start_state(secs(105.0)), StartState::Starting);
        assert_eq!(r.start_state(secs(110.0)), StartState::Failed);
        assert_eq!(r.start_state(secs(115.0)), StartState::Failed);
        assert_eq!(sent(&r).len(), 2, "no send after giving up");

        assert!(!r.stop());
        assert_eq!(r.channel().stops(), 0);
        assert_eq!(r.finished_file(), None);
    }

    #[test]
    fn a_start_without_a_reply_is_confirmed_by_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let channel = FakeChannel::new(Some(dir.path()), Mode::NoAck);
        let mut r = recorder(dir.path(), channel, FakeWindow::in_front());
        r.start(SystemTime::now(), secs(100.0));
        r.start_state(secs(100.0));
        assert_eq!(r.start_state(secs(101.0)), StartState::Started);
        assert_eq!(sent(&r), [RecordCommand::Start]);
    }

    #[test]
    fn stopping_ends_the_start_retries() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = unreachable(dir.path(), FakeWindow::in_front());
        r.start(SystemTime::now(), secs(100.0));
        r.start_state(secs(100.0));
        assert!(!r.stop());
        assert_eq!(r.start_state(secs(105.0)), StartState::Failed);
        assert_eq!(sent(&r), [RecordCommand::Start]);
    }

    #[test]
    fn never_stops_when_nothing_was_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("someone-elses.mp4"), b"x").unwrap();
        let mut r = working(dir.path());
        assert!(!r.stop());
        assert_eq!(r.channel().stops(), 0);
    }

    #[test]
    fn stops_a_manually_started_recording() {
        let dir = tempfile::tempdir().unwrap();
        let since = SystemTime::now() - Duration::from_secs(1);
        let mut r = unreachable(dir.path(), FakeWindow::in_front());
        r.channel_mut().mode = Mode::Ok;
        r.start(since, secs(100.0));
        // The player pressed Record themselves before the first command.
        let manual = dir.path().join("manual.mp4");
        fs::write(&manual, b"x").unwrap();

        assert!(r.stop());
        assert_eq!(sent(&r), [RecordCommand::Stop]);
        assert_eq!(r.finished_file(), Some(manual));
    }

    #[test]
    fn gives_up_on_a_finished_file_that_never_settles() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = working(dir.path());
        r.start(SystemTime::now(), secs(100.0));
        r.start_state(secs(100.0));
        assert!(r.stop());
        fs::remove_file(dir.path().join(IN_PROGRESS)).unwrap();
        assert_eq!(r.finished_file(), None);
    }

    #[test]
    fn never_focuses_when_the_setting_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let window = FakeWindow::behind();
        let focuses = window.focuses.clone();
        let mut r = unreachable(dir.path(), window);
        r.apply_settings(&Settings {
            focus_on_match_start: false,
            ..Settings::default()
        });

        r.start(SystemTime::now(), secs(100.0));
        r.start_state(secs(100.0));
        assert_eq!(focuses.get(), 0);
        assert_eq!(sent(&r).len(), 1);
    }

    #[test]
    fn refocuses_before_each_start_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let window = FakeWindow::behind();
        let focuses = window.focuses.clone();
        let mut r = unreachable(dir.path(), window).with_start_timing(StartTiming {
            delay: Duration::ZERO,
            window: Duration::from_secs(60),
            attempt_interval: Duration::from_secs(15),
        });
        let settle = FOCUS_SETTLE.as_secs_f64();

        r.start(SystemTime::now(), secs(100.0));
        r.start_state(secs(100.0));
        assert_eq!(
            (focuses.get(), sent(&r).len()),
            (1, 0),
            "focus, not a blind send"
        );
        r.start_state(secs(100.0 + settle));
        assert_eq!(
            (focuses.get(), sent(&r).len()),
            (1, 1),
            "sent once focus settled"
        );
        r.start_state(secs(100.0 + settle + 15.0));
        assert_eq!(
            (focuses.get(), sent(&r).len()),
            (2, 1),
            "each retry refocuses"
        );
        r.start_state(secs(100.0 + settle * 2.0 + 15.0));
        assert_eq!(sent(&r).len(), 2);
    }

    #[test]
    fn a_refused_focus_does_not_stall_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let window = FakeWindow {
            focus_works: false,
            ..FakeWindow::behind()
        };
        let mut r = unreachable(dir.path(), window);
        r.start(SystemTime::now(), secs(100.0));
        r.start_state(secs(100.0));
        r.start_state(secs(100.0) + FOCUS_SETTLE);
        assert_eq!(sent(&r).len(), 1);
    }

    #[test]
    fn needs_the_overlay_check_and_offers_nothing_but_recording() {
        let dir = tempfile::tempdir().unwrap();
        let r = working(dir.path());
        assert_eq!(r.setup_checks(), [RecorderCheck::Overlay]);
        assert_eq!(r.capabilities(), Capabilities::default());
    }

    #[test]
    fn a_test_recording_names_the_file_it_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = working(dir.path());
        assert_eq!(r.test_recording(), Ok(dir.path().join(IN_PROGRESS)));
        assert_eq!(sent(&r), [RecordCommand::Start, RecordCommand::Stop]);
    }

    #[test]
    fn a_test_recording_reports_an_unreachable_overlay() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = unreachable(dir.path(), FakeWindow::in_front());
        assert!(matches!(
            r.test_recording(),
            Err(TestRecordingError::OverlayUnreachable { .. })
        ));
        assert_eq!(sent(&r), [RecordCommand::Start]);
    }

    #[test]
    fn a_test_recording_reports_a_rejected_command() {
        let dir = tempfile::tempdir().unwrap();
        let channel = FakeChannel::new(Some(dir.path()), Mode::Reject);
        let mut r = recorder(dir.path(), channel, FakeWindow::in_front());
        assert!(matches!(
            r.test_recording(),
            Err(TestRecordingError::StartRejected { detail }) if detail.contains("busy")
        ));
        assert_eq!(sent(&r), [RecordCommand::Start]);
    }

    #[test]
    fn a_test_recording_without_a_file_never_sends_the_stop() {
        let dir = tempfile::tempdir().unwrap();
        // ShadowPlay saves somewhere other than the recordings folder.
        let channel = FakeChannel::new(None, Mode::Ok);
        let mut r = recorder(dir.path(), channel, FakeWindow::in_front());
        assert_eq!(
            r.test_recording(),
            Err(TestRecordingError::NoRecordingAppeared {
                folder: dir.path().to_string_lossy().into_owned()
            })
        );
        assert_eq!(sent(&r), [RecordCommand::Start]);
    }

    #[test]
    fn a_test_recording_stops_a_recording_whose_file_appears_late() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = working(dir.path());
        // ShadowPlay creates the file only after the test's few seconds.
        r.channel_mut().late_by = Some(Duration::from_millis(100));
        assert_eq!(r.test_recording(), Ok(dir.path().join(IN_PROGRESS)));
        assert_eq!(sent(&r), [RecordCommand::Start, RecordCommand::Stop]);
    }

    #[test]
    fn a_test_recording_counts_a_command_without_a_reply_as_sent() {
        let dir = tempfile::tempdir().unwrap();
        let channel = FakeChannel::new(Some(dir.path()), Mode::NoAck);
        let mut r = recorder(dir.path(), channel, FakeWindow::in_front());
        assert!(r.test_recording().is_ok());
        assert_eq!(sent(&r), [RecordCommand::Start, RecordCommand::Stop]);
    }
}
