//! The look-back window as a person meets it: opened by what the engine
//! says, driven by keys and clicks, and read from what it shows. The
//! recording is a test video written piece by piece while the window reads
//! it, and the screen is a fake.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use async_channel::Sender;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, PlatformInput, TestAppContext, point};
use recorder_core::look_back::{NEEDS_BORDERLESS, NOTHING_KEPT};
use recorder_media::testing::{BeingWritten, TestCodec, TestFile, TestVideo};

use super::*;
use crate::app::AppEvent;
use crate::app::tests::{click, send, shown, start_app, try_shown};
use crate::pages::instant_replay::CONFIRMATION;

/// The window that was in front before the look-back window opened.
const THE_GAME: ScreenWindow = ScreenWindow(81);

#[derive(Default)]
struct FakeScreen {
    hidden_from_capture: Cell<u32>,
    brought_to_front: RefCell<Vec<ScreenWindow>>,
}

impl Screen for FakeScreen {
    fn in_front(&self) -> Option<ScreenWindow> {
        Some(THE_GAME)
    }

    fn hide_from_capture(&self, _window: &Window) -> io::Result<()> {
        self.hidden_from_capture
            .set(self.hidden_from_capture.get() + 1);
        Ok(())
    }

    fn bring_to_front(&self, window: ScreenWindow) {
        self.brought_to_front.borrow_mut().push(window);
    }
}

/// The app with no window open, as it is while a game is played.
struct Fixture {
    events: Sender<AppEvent>,
    screen: Rc<FakeScreen>,
    /// How often the engine was told that the player closed the window.
    told_closed: Rc<Cell<u32>>,
}

fn over_a_game(cx: &mut TestAppContext) -> Fixture {
    let events = start_app(true, cx);
    let screen = Rc::new(FakeScreen::default());
    let told_closed = Rc::new(Cell::new(0));
    cx.update(|cx| {
        let told = told_closed.clone();
        install_on(screen.clone(), move || told.set(told.get() + 1), cx);
    });
    Fixture {
        events,
        screen,
        told_closed,
    }
}

impl Fixture {
    fn tell(&self, news: News, cx: &mut TestAppContext) {
        send(&self.events, AppEvent::LookBack(news), cx);
    }

    /// Opens the window on `recording` and waits for its first picture.
    fn look_at(&self, recording: &BeingWritten, heard: bool, cx: &mut TestAppContext) {
        let file = recording.path().to_path_buf();
        self.tell(News::Show(Shown::Recording { file, heard }), cx);
        until("showed a picture", cx, |cx| is_shown(PICTURE, cx));
    }
}

/// A recording of `seconds` seconds, one piece a second, of which the
/// first `written` are on disk.
fn recording(seconds: u32, written: usize) -> (BeingWritten, TestFile) {
    let video = TestVideo {
        seconds,
        in_pieces: true,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let mut recording = BeingWritten::of(&video);
    recording.write_up_to(written);
    (recording, video)
}

fn in_window<R>(cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    let window = cx.windows()[0];
    let result = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    result
}

fn press(key: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| window.press(key, cx));
}

fn is_shown(id: &'static str, cx: &mut TestAppContext) -> bool {
    !cx.windows().is_empty() && in_window(cx, |window, _| window.try_find(id).is_some())
}

/// The name a button goes by, which says what a press of it does.
fn name(id: &'static str, cx: &mut TestAppContext) -> String {
    in_window(cx, |window, _| {
        window.find(id).label().unwrap_or_default().to_string()
    })
}

/// Lets time pass until `done`: the decoder works on its own thread in
/// real time, and the window looks at the recording on the test's clock.
fn until(what: &str, cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let started = Instant::now();
    while !done(cx) {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }
}

/// Where playback is and how much is written, in whole seconds.
fn time(cx: &mut TestAppContext) -> (u64, u64) {
    let time = shown(TIME, cx);
    let seconds = |text: &str| {
        let (minutes, seconds) = text.split_once(':').expect("a time");
        minutes.parse::<u64>().unwrap() * 60 + seconds.parse::<u64>().unwrap()
    };
    let (at, of) = time.split_once(" / ").expect("a time and a length");
    (seconds(at), seconds(of))
}

#[gpui_kit::test]
fn the_window_opens_on_the_recording_in_progress_a_little_behind_live(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(6, 4);

    app.look_at(&recording, true, cx);

    assert_eq!(cx.windows().len(), 1);
    assert_eq!(shown(TITLE, cx), "Look back");
    let (at, written) = time(cx);
    assert_eq!(written, 4);
    // Two seconds behind the end of what is written, and playing on.
    assert!((2..=4).contains(&at), "at {at} s");
    assert_eq!(shown(STATE, cx), IS_LIVE);
    assert_eq!(name(PLAY, cx), "Pause");
    assert_eq!(try_shown(SILENT, cx), None);
}

#[gpui_kit::test]
fn the_window_is_a_pop_up_over_everything_with_no_title_bar(cx: &mut TestAppContext) {
    let options = cx.update(|cx| options(cx));

    assert!(matches!(options.kind, WindowKind::PopUp));
    assert!(options.titlebar.is_none());
    assert!(options.focus && options.show);
}

#[gpui_kit::test]
fn the_window_is_kept_out_of_captures_as_it_opens(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(3, 3);

    app.look_at(&recording, true, cx);

    assert_eq!(app.screen.hidden_from_capture.get(), 1);
}

#[gpui_kit::test]
fn the_length_shown_follows_the_recording_as_it_is_written(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (mut recording, _video) = recording(6, 3);
    app.look_at(&recording, true, cx);
    press("space", cx);
    assert_eq!(time(cx).1, 3);

    recording.write_up_to(6);

    until("showed six seconds written", cx, |cx| time(cx).1 == 6);
    // Paused where it was, which is no longer live.
    assert_eq!(name(PLAY, cx), "Play");
    assert!(time(cx).0 <= 3);
}

#[gpui_kit::test]
fn the_player_s_keys_pause_play_and_move_through_the_recording(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(12, 12);
    app.look_at(&recording, true, cx);

    press("space", cx);
    assert_eq!(name(PLAY, cx), "Play");
    press("home", cx);
    until("went to the start", cx, |cx| time(cx).0 == 0);
    assert_eq!(shown(STATE, cx), IS_BEHIND);

    // A step of one picture leaves it paused, in the same second.
    press(".", cx);
    press(",", cx);
    assert_eq!(name(PLAY, cx), "Play");
    assert_eq!(time(cx).0, 0);

    press("l", cx);
    until("jumped ten seconds on", cx, |cx| time(cx).0 == 10);
    press("left", cx);
    until("jumped five seconds back", cx, |cx| time(cx).0 == 5);

    press("k", cx);
    assert_eq!(name(PLAY, cx), "Pause");
}

#[gpui_kit::test]
fn the_seek_bar_scrubs_back_through_what_is_written(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(12, 12);
    app.look_at(&recording, true, cx);
    press("space", cx);

    // A press a quarter of the way along the bar, then its release: two
    // events of the mouse, each handled whole before the window is drawn
    // again, as the real window does.
    let place = in_window(cx, |window, cx| {
        let bar = window.find_by_label("Seek").bounds();
        let place = point(
            bar.origin.x + bar.size.width * 0.25,
            bar.origin.y + bar.size.height * 0.5,
        );
        let press = MouseDownEvent {
            button: MouseButton::Left,
            position: place,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        window.dispatch_event(PlatformInput::MouseDown(press), cx);
        place
    });
    in_window(cx, |window, cx| {
        window.pointer_up(place, MouseButton::Left, cx);
    });

    until("went a quarter of the way in", cx, |cx| time(cx).0 == 3);
    assert_eq!(shown(STATE, cx), IS_BEHIND);
}

#[gpui_kit::test]
fn go_to_live_and_the_end_key_return_to_the_end_of_what_is_written(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(12, 12);
    app.look_at(&recording, true, cx);
    press("space", cx);
    press("home", cx);
    until("went to the start", cx, |cx| time(cx).0 == 0);

    click(LIVE, cx);

    until("was live again", cx, |cx| shown(STATE, cx) == IS_LIVE);
    assert!(time(cx).0 >= 10);
    assert_eq!(name(PLAY, cx), "Pause");

    press("home", cx);
    until("went to the start", cx, |cx| time(cx).0 == 0);
    press("end", cx);
    until("was live again", cx, |cx| shown(STATE, cx) == IS_LIVE);
}

#[gpui_kit::test]
fn esc_closes_the_window_hands_the_keys_back_and_tells_the_engine(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(3, 3);
    app.look_at(&recording, true, cx);

    press("escape", cx);

    assert!(cx.windows().is_empty());
    assert_eq!(*app.screen.brought_to_front.borrow(), [THE_GAME]);
    assert_eq!(app.told_closed.get(), 1);
}

#[gpui_kit::test]
fn the_close_button_closes_the_window_as_esc_does(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(3, 3);
    app.look_at(&recording, true, cx);

    click(CLOSE, cx);

    assert!(cx.windows().is_empty());
    assert_eq!(*app.screen.brought_to_front.borrow(), [THE_GAME]);
    assert_eq!(app.told_closed.get(), 1);
}

#[gpui_kit::test]
fn the_hotkey_closes_the_window_and_hands_the_keys_back(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(3, 3);
    app.look_at(&recording, true, cx);

    // The engine heard the key and says so; it need not be told.
    app.tell(News::Close, cx);

    assert!(cx.windows().is_empty());
    assert_eq!(*app.screen.brought_to_front.borrow(), [THE_GAME]);
    assert_eq!(app.told_closed.get(), 0);

    // And the key opens it again.
    app.look_at(&recording, true, cx);
    assert_eq!(cx.windows().len(), 1);
    assert_eq!(app.screen.hidden_from_capture.get(), 2);
}

#[gpui_kit::test]
fn a_recording_with_no_piece_yet_is_waited_for(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (mut recording, _video) = recording(3, 0);
    let file = recording.path().to_path_buf();

    app.tell(News::Show(Shown::Recording { file, heard: true }), cx);

    assert_eq!(shown(MESSAGE, cx), WAITING);

    recording.write_up_to(2);

    until("showed a picture", cx, |cx| is_shown(PICTURE, cx));
    assert_eq!(time(cx).1, 2);
}

#[gpui_kit::test]
fn with_no_recording_the_window_shows_what_instant_replay_holds_in_memory(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let held = TestVideo {
        seconds: 20,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();

    app.tell(News::Show(Shown::Fetching), cx);

    assert_eq!(shown(MESSAGE, cx), FETCHING);

    let file = held.path().to_path_buf();
    app.tell(News::Show(Shown::InstantReplay { file, heard: true }), cx);

    until("showed a picture", cx, |cx| is_shown(PICTURE, cx));
    assert_eq!(cx.windows().len(), 1);
    assert_eq!(try_shown(MESSAGE, cx), None);
    let (at, held) = time(cx);
    assert_eq!(held, 20);
    // Fifteen seconds before its end, and playing.
    assert!((5..=7).contains(&at), "at {at} s");
    // What was held has an end, and no live to go to.
    assert_eq!(try_shown(STATE, cx), None);
    assert!(!is_shown(LIVE, cx));
}

// Instant replay on disk (#82): what the window is handed is then a
// video the app itself wrote from the ring file's packets.
#[gpui_kit::test]
fn what_instant_replay_holds_on_disk_is_shown_as_what_it_holds_in_memory_is(
    cx: &mut TestAppContext,
) {
    use recorder_core::replay_ring::{self, testing::FakeGuard};

    let app = over_a_game(cx);
    let folder = tempfile::TempDir::new().unwrap();
    let (ring, _) = crate::replay_disk::tests::ring_of_a_video(folder.path(), 20);
    let file = folder.path().join("look-back-1-1.mp4");
    let guard = FakeGuard::default();
    replay_ring::clip(&ring, None, &guard, &crate::replay_disk::MediaClips, &file).unwrap();

    app.tell(News::Show(Shown::InstantReplay { file, heard: true }), cx);

    until("showed a picture", cx, |cx| is_shown(PICTURE, cx));
    let (at, held) = time(cx);
    assert!((19..=20).contains(&held), "{held} s held");
    assert!((4..=7).contains(&at), "at {at} s");
    assert_eq!(name(PLAY, cx), "Pause");
    assert_eq!(try_shown(STATE, cx), None);
}

#[gpui_kit::test]
fn with_nothing_kept_the_window_says_so(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let why = NOTHING_KEPT.to_string();

    app.tell(News::Show(Shown::Nothing { why }), cx);

    assert_eq!(cx.windows().len(), 1);
    assert_eq!(shown(MESSAGE, cx), NOTHING_KEPT);
    assert!(!is_shown(PICTURE, cx));
    assert!(!is_shown(PLAY, cx));

    press("escape", cx);
    assert!(cx.windows().is_empty());
}

#[gpui_kit::test]
fn a_recording_that_ends_stays_on_show_with_a_note(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(3, 3);
    app.look_at(&recording, true, cx);
    let why = RECORDING_ENDED.to_string();

    app.tell(News::Show(Shown::Nothing { why }), cx);

    assert_eq!(shown(NOTE, cx), RECORDING_ENDED);
    assert!(is_shown(PICTURE, cx));
    assert_eq!(time(cx).1, 3);
}

#[gpui_kit::test]
fn a_video_that_may_not_be_heard_says_it_plays_without_sound(cx: &mut TestAppContext) {
    let app = over_a_game(cx);
    let (recording, _video) = recording(3, 3);

    app.look_at(&recording, false, cx);

    assert_eq!(shown(SILENT, cx), PLAYS_SILENT);
}

#[gpui_kit::test]
fn over_exclusive_full_screen_no_window_opens_and_the_app_says_why(cx: &mut TestAppContext) {
    // With the app's window open, where the sentence shows.
    let events = start_app(false, cx);
    let why = NEEDS_BORDERLESS.to_string();

    send(&events, AppEvent::LookBack(News::CannotShow { why }), cx);

    assert_eq!(cx.windows().len(), 1);
    assert_eq!(shown(CONFIRMATION, cx), NEEDS_BORDERLESS);
}
