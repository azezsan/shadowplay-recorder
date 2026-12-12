//! The player as a person uses it: opened from outside, driven by clicks,
//! keys and the wheel, and read from what the window shows. The videos are
//! made when the tests run.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use async_channel::Sender;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{MouseButton, ScrollDelta, TestAppContext, point, px};
use recorder_media::testing::{TestCodec, TestFile, TestVideo};

use super::*;
use crate::app::AppEvent;
use crate::app::tests::{click, send, shown, start_app, try_shown};

pub(super) fn in_window<R>(
    cx: &mut TestAppContext,
    act: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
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

pub(super) fn press(key: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| window.press(key, cx));
}

pub(super) fn is_shown(id: &'static str, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| {
        window.try_find(id).is_some_and(|element| element.visible())
    })
}

/// The name a button goes by, which says what a press of it does.
pub(super) fn name(id: &'static str, cx: &mut TestAppContext) -> String {
    in_window(cx, |window, _| {
        window.find(id).label().unwrap_or_default().to_string()
    })
}

pub(super) fn is_disabled(id: &'static str, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| window.find(id).disabled() == Some(true))
}

fn is_full_screen(cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| window.is_fullscreen())
}

/// Draws the window until `done`. The decoder works on its own thread in
/// real time, which the test clock knows nothing about.
pub(super) fn until(
    what: &str,
    cx: &mut TestAppContext,
    mut done: impl FnMut(&mut TestAppContext) -> bool,
) {
    let started = Instant::now();
    while !done(cx) {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
}

/// Lets the time the controls stay up go by without the mouse moving.
pub(super) fn rest(cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(CONTROLS_STAY + Duration::from_millis(100));
    cx.run_until_parked();
}

pub(super) fn play(file: &TestFile, events: &Sender<AppEvent>, cx: &mut TestAppContext) {
    send(events, AppEvent::PlayVideo(file.path().to_path_buf()), cx);
    until("showed the first picture", cx, |cx| is_shown(PICTURE, cx));
}

/// The app with the player open on a two-second test video.
pub(super) fn playing_a_test_video(cx: &mut TestAppContext) -> TestFile {
    let events = start_app(false, cx);
    let file = TestVideo::new(TestCodec::H264).make();
    play(&file, &events, cx);
    file
}

/// The app with the player open on a twelve-second video, paused at its
/// start so that the time shown is where the keys put it.
pub(super) fn paused_on_a_long_video(cx: &mut TestAppContext) -> TestFile {
    let events = start_app(false, cx);
    let file = TestVideo {
        seconds: 12,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    play(&file, &events, cx);
    press("space", cx);
    press("home", cx);
    assert_eq!(name(PLAY, cx), "Play");
    file
}

/// The seconds in a time as the player shows it, `m:ss`.
fn seconds(time: &str) -> u64 {
    let (minutes, seconds) = time.split_once(':').unwrap();
    minutes.parse::<u64>().unwrap() * 60 + seconds.parse::<u64>().unwrap()
}

pub(super) fn time(cx: &mut TestAppContext) -> String {
    let time = shown(TIME, cx);
    time.split(" / ").next().unwrap().to_string()
}

fn shown_count(cx: &mut TestAppContext) -> u64 {
    let readout = shown(READOUT, cx);
    let count = readout
        .strip_prefix("Shown ")
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_else(|| panic!("no shown count in {readout:?}"));
    count.parse().unwrap()
}

#[gpui_kit::test]
fn the_top_bar_names_the_video_and_says_when_how_big_and_what_picture(cx: &mut TestAppContext) {
    let file = playing_a_test_video(cx);

    let title = file.path().file_stem().unwrap().to_string_lossy();
    assert_eq!(shown(TITLE, cx), title);
    let details = shown(DETAILS, cx);
    let parts: Vec<&str> = details.split(" · ").collect();
    let size = std::fs::metadata(file.path()).unwrap().len();
    assert_eq!(parts.len(), 3, "{details}");
    assert_eq!(parts[0], made_text(std::time::SystemTime::now()));
    assert_eq!(parts[1], size_text(size));
    assert_eq!(parts[2], "240p30");
    assert_eq!(name(BACK, cx), "Back");
    assert_eq!(name(SHOW_IN_FOLDER, cx), "Show in folder");
}

#[gpui_kit::test]
fn edit_and_share_are_there_to_press(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    assert_eq!(name(SHARE, cx), "Share");
    assert_eq!(name(EDIT, cx), "Edit");
    assert!(!is_disabled(SHARE, cx));
    assert!(!is_disabled(EDIT, cx));
    assert!(!is_disabled(SHOW_IN_FOLDER, cx));
}

#[gpui_kit::test]
fn the_floating_bar_has_every_control(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    assert_eq!(name(PLAY, cx), "Pause");
    assert!(shown(TIME, cx).ends_with(" / 0:02"));
    assert_eq!(name(MUTE, cx), "Mute");
    assert_eq!(shown(VOLUME, cx), "100%");
    assert_eq!(name(SPEED, cx), "Speed 1×");
    assert_eq!(name(FULL_SCREEN, cx), "Full screen");
    in_window(cx, |window, _| {
        assert!(window.try_find_by_label("Seek").is_some());
        assert!(window.try_find_by_label("Volume").is_some());
    });
}

#[gpui_kit::test]
fn back_closes_the_player_and_the_library_is_there_again(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);
    assert!(is_shown(PLAYER, cx));

    click(BACK, cx);

    assert!(!is_shown(PLAYER, cx));
    assert!(try_shown(crate::pages::library::MESSAGE, cx).is_some());
}

#[gpui_kit::test]
fn a_click_outside_the_player_closes_it(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    // The dimmed edge of the window, above and left of the player.
    in_window(cx, |window, cx| {
        let edge = point(px(5.), px(5.));
        window.pointer_down(edge, MouseButton::Left, cx);
        window.pointer_up(edge, MouseButton::Left, cx);
    });

    assert!(!is_shown(PLAYER, cx));
}

#[gpui_kit::test]
fn space_k_the_button_and_a_click_on_the_picture_each_pause_and_play(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);
    press("i", cx);
    until("played ten pictures", cx, |cx| shown_count(cx) >= 10);

    press("space", cx);

    assert_eq!(name(PLAY, cx), "Play");
    let paused_on = shown_count(cx);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(shown_count(cx), paused_on);

    press("k", cx);
    assert_eq!(name(PLAY, cx), "Pause");
    until("played on", cx, |cx| shown_count(cx) > paused_on);

    click(PLAY, cx);
    assert_eq!(name(PLAY, cx), "Play");
    click(SCREEN, cx);
    assert_eq!(name(PLAY, cx), "Pause");
    click(SCREEN, cx);
    assert_eq!(name(PLAY, cx), "Play");
}

#[gpui_kit::test]
fn space_after_a_click_on_a_button_plays_or_pauses_once(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    // The button now has the keyboard, and Space would press it too.
    click(PLAY, cx);
    assert_eq!(name(PLAY, cx), "Play");
    press("space", cx);

    assert_eq!(name(PLAY, cx), "Pause");
}

#[gpui_kit::test]
fn the_keys_move_through_the_video(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);
    assert_eq!(shown(TIME, cx), "0:00 / 0:12");

    // Each key, and where it leaves a twelve-second video.
    let keys = [
        ("right", "0:05"),
        ("l", "0:12"),
        ("left", "0:07"),
        ("j", "0:00"),
        ("l", "0:10"),
        ("j", "0:00"),
        ("5", "0:06"),
        ("left", "0:01"),
        ("left", "0:00"),
        ("end", "0:12"),
        ("home", "0:00"),
        ("9", "0:10"),
        ("1", "0:01"),
        ("0", "0:00"),
    ];
    for (key, at) in keys {
        press(key, cx);
        assert_eq!(time(cx), at, "after {key}");
        assert_eq!(name(PLAY, cx), "Play", "{key} must not start the video");
    }
}

#[gpui_kit::test]
fn a_key_that_moves_shows_the_picture_at_that_time(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);
    press("i", cx);
    let before = shown_count(cx);

    press("5", cx);

    until("showed the picture there", cx, |cx| {
        shown_count(cx) == before + 1
    });
}

#[gpui_kit::test]
fn comma_and_period_show_one_picture_each_and_pause(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);
    press("i", cx);
    until("played five pictures", cx, |cx| shown_count(cx) >= 5);

    press(".", cx);

    assert_eq!(name(PLAY, cx), "Play");
    // The picture that was due when it paused, and then the step's.
    until("showed the step's picture", cx, |cx| {
        std::thread::sleep(Duration::from_millis(50));
        let count = shown_count(cx);
        std::thread::sleep(Duration::from_millis(50));
        count == shown_count(cx)
    });
    let paused_on = shown_count(cx);

    for (pictures, key) in [(1, "."), (2, "."), (3, ","), (4, ",")] {
        press(key, cx);
        until("showed one more picture", cx, |cx| {
            shown_count(cx) == paused_on + pictures
        });
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(shown_count(cx), paused_on + pictures, "after {key}");
        assert_eq!(name(PLAY, cx), "Play");
    }
}

#[gpui_kit::test]
fn f_and_the_button_go_to_full_screen_and_escape_leaves_it_then_closes(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    press("f", cx);
    assert!(is_full_screen(cx));
    assert_eq!(name(FULL_SCREEN, cx), "Leave full screen");

    press("f", cx);
    assert!(!is_full_screen(cx));

    click(FULL_SCREEN, cx);
    assert!(is_full_screen(cx));

    press("escape", cx);
    assert!(!is_full_screen(cx));
    assert!(is_shown(PLAYER, cx));

    press("escape", cx);
    assert!(!is_shown(PLAYER, cx));
}

#[gpui_kit::test]
fn a_double_click_on_the_picture_goes_to_full_screen(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    in_window(cx, |window, cx| window.double_click(SCREEN, cx));
    assert!(is_full_screen(cx));

    in_window(cx, |window, cx| window.double_click(SCREEN, cx));
    assert!(!is_full_screen(cx));
}

#[gpui_kit::test]
fn closing_the_player_in_full_screen_leaves_full_screen(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);
    press("f", cx);

    click(BACK, cx);

    assert!(!is_shown(PLAYER, cx));
    assert!(!is_full_screen(cx));
}

#[gpui_kit::test]
fn up_down_m_and_the_wheel_change_the_volume(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);
    assert_eq!(shown(VOLUME, cx), "100%");

    press("down", cx);
    press("down", cx);
    assert_eq!(shown(VOLUME, cx), "90%");
    press("up", cx);
    assert_eq!(shown(VOLUME, cx), "95%");

    let wheel = |lines: f32, cx: &mut TestAppContext| {
        in_window(cx, |window, cx| {
            window.scroll(SCREEN, ScrollDelta::Lines(point(0., lines)), cx);
        });
    };
    // One notch is one step, however many lines the system scrolls.
    wheel(-3., cx);
    assert_eq!(shown(VOLUME, cx), "90%");
    wheel(1., cx);
    assert_eq!(shown(VOLUME, cx), "95%");

    press("m", cx);
    assert_eq!(shown(VOLUME, cx), "0%");
    assert_eq!(name(MUTE, cx), "Unmute");
    press("m", cx);
    assert_eq!(shown(VOLUME, cx), "95%");
    assert_eq!(name(MUTE, cx), "Mute");

    click(MUTE, cx);
    assert_eq!(name(MUTE, cx), "Unmute");
    // Turning it up is asking to hear it.
    press("up", cx);
    assert_eq!(shown(VOLUME, cx), "100%");
    assert_eq!(name(MUTE, cx), "Mute");
}

#[gpui_kit::test]
fn volume_and_mute_are_remembered_for_the_next_video_and_the_next_run(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let remembered: PathBuf = folder.path().join("player.json");
    let events = start_app(false, cx);
    cx.update(|cx| sound::remember_in(remembered.clone(), cx));
    let first = TestVideo::new(TestCodec::H264).make();
    let second = TestVideo::new(TestCodec::H264).make();
    play(&first, &events, cx);

    for _ in 0..4 {
        press("down", cx);
    }
    press("m", cx);
    click(BACK, cx);
    play(&second, &events, cx);

    assert_eq!(name(MUTE, cx), "Unmute");
    press("m", cx);
    assert_eq!(shown(VOLUME, cx), "80%");

    // The next run starts with what the file holds.
    press("m", cx);
    click(BACK, cx);
    cx.update(|cx| sound::remember_in(remembered.clone(), cx));
    play(&first, &events, cx);

    assert_eq!(name(MUTE, cx), "Unmute");
    press("m", cx);
    assert_eq!(shown(VOLUME, cx), "80%");
}

/// Opens the menu of speeds and chooses the entry labelled `choice`.
fn choose_speed(choice: &str, cx: &mut TestAppContext) {
    click(SPEED, cx);
    in_window(cx, |window, cx| {
        let middle = window.find_by_label(choice).bounds().center();
        window.pointer_down(middle, MouseButton::Left, cx);
        window.pointer_up(middle, MouseButton::Left, cx);
    });
}

#[gpui_kit::test]
fn the_menu_offers_six_speeds_and_a_loop(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    click(SPEED, cx);

    in_window(cx, |window, _| {
        for entry in ["2×", "1.5×", "1×", "0.75×", "0.5×", "0.25×", LOOP] {
            assert!(window.try_find_by_label(entry).is_some(), "no {entry}");
        }
    });
}

#[gpui_kit::test]
fn a_chosen_speed_is_how_fast_the_video_plays(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);

    choose_speed("0.25×", cx);
    assert_eq!(name(SPEED, cx), "Speed 0.25×");
    // The keys still work after the menu.
    press("space", cx);
    assert_eq!(name(PLAY, cx), "Pause");
    std::thread::sleep(Duration::from_millis(1200));
    press("space", cx);
    // A quarter of 1.2 seconds, give or take a slow machine.
    assert_eq!(time(cx), "0:00");

    press("home", cx);
    choose_speed("2×", cx);
    assert_eq!(name(SPEED, cx), "Speed 2×");
    press("space", cx);
    // Timed from when the video is moving: starting again after Home can
    // take a busy machine longer than the time this measures.
    until("started to move", cx, |cx| time(cx) != "0:00");
    let from = seconds(&time(cx));
    std::thread::sleep(Duration::from_millis(2500));
    press("space", cx);
    // Two and a half seconds at 2× is five seconds of video: at least
    // four whole ones on, as the time shows whole seconds. At 1× it would
    // be three at most. A sleep that overshoots only goes further.
    let on = seconds(&time(cx)) - from;
    assert!((4..=8).contains(&on), "{on} seconds on from {from}");
}

#[gpui_kit::test]
fn the_speed_is_kept_for_the_next_video(cx: &mut TestAppContext) {
    let events = start_app(false, cx);
    let first = TestVideo::new(TestCodec::H264).make();
    let second = TestVideo::new(TestCodec::H264).make();
    play(&first, &events, cx);

    choose_speed("1.5×", cx);
    click(BACK, cx);
    play(&second, &events, cx);

    assert_eq!(name(SPEED, cx), "Speed 1.5×");
}

#[gpui_kit::test]
fn a_looping_video_starts_over_instead_of_stopping(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    choose_speed(LOOP, cx);
    choose_speed("2×", cx);

    until("reached the second second", cx, |cx| time(cx) == "0:01");
    until("started over", cx, |cx| time(cx) == "0:00");
    assert_eq!(name(PLAY, cx), "Pause");
}

#[gpui_kit::test]
fn a_video_plays_to_its_end_and_stops_there(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);

    until("reached the end", cx, |cx| shown(TIME, cx) == "0:02 / 0:02");

    // The time reads the end a moment before the last picture has had its
    // turn, which is when the player stops.
    until("stopped", cx, |cx| name(PLAY, cx) == "Play");
    assert_eq!(shown(TIME, cx), "0:02 / 0:02");
}

#[gpui_kit::test]
fn the_floating_bar_hides_when_the_mouse_rests_while_playing(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);
    press("space", cx);
    assert!(is_shown(CONTROLS, cx));

    rest(cx);

    assert!(!is_shown(CONTROLS, cx));
    // Outside full screen the top bar stays.
    assert!(is_shown(BACK, cx));

    in_window(cx, |window, cx| {
        window.pointer_move(point(px(300.), px(300.)), None, cx);
    });
    assert!(is_shown(CONTROLS, cx));

    // A pointer that is where it was has not moved.
    rest(cx);
    in_window(cx, |window, cx| {
        window.pointer_move(point(px(300.), px(300.)), None, cx);
    });
    assert!(!is_shown(CONTROLS, cx));
}

#[gpui_kit::test]
fn the_floating_bar_stays_while_the_video_is_paused(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);

    rest(cx);

    assert!(is_shown(CONTROLS, cx));
}

#[gpui_kit::test]
fn in_full_screen_the_top_bar_hides_with_the_floating_bar(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);
    press("f", cx);
    press("space", cx);
    assert!(is_shown(BACK, cx));

    rest(cx);

    assert!(!is_shown(CONTROLS, cx));
    assert!(!is_shown(BACK, cx));

    // A key brings both back, as the mouse does.
    press("space", cx);
    assert!(is_shown(CONTROLS, cx));
    assert!(is_shown(BACK, cx));
}

#[gpui_kit::test]
fn h264_hevc_and_av1_videos_each_play(cx: &mut TestAppContext) {
    let events = start_app(false, cx);

    for codec in [TestCodec::H264, TestCodec::Hevc, TestCodec::Av1] {
        let file = TestVideo::new(codec).make();
        play(&file, &events, cx);
        press("i", cx);

        until("played ten pictures", cx, |cx| shown_count(cx) >= 10);
        assert!(try_shown(ERROR, cx).is_none(), "{codec:?}");

        press("i", cx);
        click(BACK, cx);
    }
}

#[gpui_kit::test]
fn the_readout_is_off_until_asked_for(cx: &mut TestAppContext) {
    let _file = playing_a_test_video(cx);
    assert!(!is_shown(READOUT, cx));

    press("i", cx);

    let readout = shown(READOUT, cx);
    assert!(readout.starts_with("Shown "), "{readout}");
    assert!(readout.contains(" · Dropped "), "{readout}");
    assert!(readout.contains(" · Memory "), "{readout}");
    assert!(readout.contains(" · Decoded by "), "{readout}");
}

#[gpui_kit::test]
fn a_video_asked_for_while_the_window_is_closed_plays_when_it_opens(cx: &mut TestAppContext) {
    let events = start_app(true, cx);
    let file = TestVideo::new(TestCodec::H264).make();

    send(&events, AppEvent::PlayVideo(file.path().to_path_buf()), cx);

    assert_eq!(cx.windows().len(), 1);
    until("showed the first picture", cx, |cx| is_shown(PICTURE, cx));
}

#[gpui_kit::test]
fn closing_the_window_stops_the_video(cx: &mut TestAppContext) {
    let events = start_app(false, cx);
    let file = TestVideo::new(TestCodec::H264).make();
    play(&file, &events, cx);

    let window = cx.windows()[0];
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    send(&events, AppEvent::ShowWindow, cx);

    // The new window opens on the library, with no player over it.
    assert_eq!(cx.windows().len(), 1);
    assert!(!is_shown(PLAYER, cx));
}

#[gpui_kit::test]
fn a_file_that_is_not_a_video_says_so_and_back_still_closes(cx: &mut TestAppContext) {
    let events = start_app(false, cx);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("not a video.mp4");
    std::fs::write(&path, b"not a video").unwrap();

    send(&events, AppEvent::PlayVideo(path), cx);

    assert!(shown(ERROR, cx).starts_with("could not open the video"));
    assert_eq!(shown(TITLE, cx), "not a video");
    assert!(!is_shown(PICTURE, cx));
    assert!(!is_shown(CONTROLS, cx));
    // The keys that move a video do nothing, and the rest still work.
    press("space", cx);
    press("escape", cx);
    assert!(!is_shown(PLAYER, cx));
}
