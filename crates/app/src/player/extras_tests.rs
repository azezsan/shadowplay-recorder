//! The player's smaller controls as a person uses them: the sound menu,
//! the seek bar's preview and ticks, and "Save this picture". What the
//! star, the bin and the previous and next buttons do to the library's
//! items is tested with the library page, which owns the items.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{MouseButton, TestAppContext};
use recorder_media::testing::{TestCodec, TestVideo};

use super::tests::{in_window, is_shown, name, paused_on_a_long_video, play, press, time, until};
use super::*;
use crate::app::AppEvent;
use crate::app::tests::{click, send, shown, start_app, start_app_with, try_shown};
use crate::library::LibraryFiles;
use crate::settings::SettingsStore;

/// Opens the menu of sound tracks and chooses the entry `choice`.
fn choose_sound(choice: &str, cx: &mut TestAppContext) {
    click(SOUND, cx);
    in_window(cx, |window, cx| {
        let middle = window.find_by_label(choice).bounds().center();
        window.pointer_down(middle, MouseButton::Left, cx);
        window.pointer_up(middle, MouseButton::Left, cx);
    });
}

#[gpui_kit::test]
fn the_bars_have_the_smaller_controls(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);

    assert_eq!(name(KEEP, cx), "Keep");
    assert_eq!(name(RECYCLE, cx), "Move to Recycle Bin");
    assert_eq!(name(PREVIOUS, cx), "Previous");
    assert_eq!(name(NEXT, cx), "Next");
    assert_eq!(name(SAVE_PICTURE, cx), "Save this picture");
}

#[gpui_kit::test]
fn a_video_with_one_sound_track_has_no_sound_menu(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);

    assert!(is_shown(SPEED, cx));
    assert!(!is_shown(SOUND, cx));
}

#[gpui_kit::test]
fn a_video_with_several_sound_tracks_offers_all_sounds_or_one_named_track(cx: &mut TestAppContext) {
    let events = start_app(false, cx);
    let file = TestVideo {
        seconds: 12,
        sound_tracks: 3,
        sound_track_titles: vec!["Full mix".into(), "Microphone".into(), "Game".into()],
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    play(&file, &events, cx);
    press("space", cx);
    press("6", cx);
    until("moved", cx, |cx| time(cx) == "0:07");
    assert_eq!(name(SOUND, cx), "Sound All sounds");

    click(SOUND, cx);
    in_window(cx, |window, _| {
        for entry in ["All sounds", "Microphone", "Game"] {
            assert!(window.try_find_by_label(entry).is_some(), "no {entry}");
        }
        assert!(window.try_find_by_label("Full mix").is_none());
    });
    press("escape", cx);

    choose_sound("Microphone", cx);

    assert_eq!(name(SOUND, cx), "Sound Microphone");
    // The video is where it was, paused as it was, with its picture.
    assert_eq!(time(cx), "0:07");
    assert_eq!(name(PLAY, cx), "Play");
    assert!(is_shown(PICTURE, cx));
    // The keys still work after the menu.
    press("space", cx);
    assert_eq!(name(PLAY, cx), "Pause");
}

#[gpui_kit::test]
fn the_pointer_over_the_seek_bar_shows_the_time_and_a_picture_from_there(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);
    assert!(!is_shown(SEEK_PREVIEW, cx));

    // The middle of the bar of a twelve-second video.
    in_window(cx, |window, cx| window.hover(SEEK, cx));

    assert_eq!(shown(SEEK_PREVIEW_TIME, cx), "0:06");
    until("showed the small picture", cx, |cx| {
        is_shown(SEEK_PREVIEW_PICTURE, cx)
    });
    // The video itself has not moved.
    assert_eq!(time(cx), "0:00");

    in_window(cx, |window, cx| window.hover(SCREEN, cx));
    assert!(!is_shown(SEEK_PREVIEW, cx));
}

#[gpui_kit::test]
fn marked_moments_are_ticks_on_the_seek_bar(cx: &mut TestAppContext) {
    let file = TestVideo {
        seconds: 12,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let library = LibraryFiles::in_memory();
    let marked = [Duration::from_secs(3), Duration::from_secs(9)];
    library.index(|index| index.mark(file.path(), &marked));
    let settings = SettingsStore::detached(Default::default());
    let events = start_app_with(settings, library, None, false, cx);

    play(&file, &events, cx);
    press("space", cx);

    // Drawn twice: the ticks are placed by the bar's own width.
    in_window(cx, |_, _| ());
    let places: Vec<f32> = in_window(cx, |window, _| {
        let bar = window.find(SEEK).bounds();
        [0, 1]
            .map(|number| {
                let tick = window.find(mark_id(number)).bounds();
                (tick.origin.x - bar.origin.x) / bar.size.width
            })
            .to_vec()
    });
    assert!((places[0] - 0.25).abs() < 0.01, "{places:?}");
    assert!((places[1] - 0.75).abs() < 0.01, "{places:?}");
    assert!(in_window(cx, |window, _| window
        .try_find(mark_id(2))
        .is_none()));
}

#[gpui_kit::test]
fn a_video_without_marks_has_no_ticks(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);

    assert!(in_window(cx, |window, _| window
        .try_find(mark_id(0))
        .is_none()));
}

/// The pictures in `folder`.
fn pictures_in(folder: &std::path::Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap().path())
        .filter(|file| file.extension().is_some_and(|ending| ending == "png"))
        .collect()
}

#[gpui_kit::test]
fn save_this_picture_writes_the_picture_on_show_beside_the_video(cx: &mut TestAppContext) {
    let events = start_app(false, cx);
    let recordings = tempfile::tempdir().unwrap();
    let game = recordings.path().join("Deadlock");
    std::fs::create_dir(&game).unwrap();
    let made = TestVideo {
        seconds: 3,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let video = game.join("Deadlock 2026-12-01 10-00-00.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    send(&events, AppEvent::PlayVideo(video.clone()), cx);
    until("showed the first picture", cx, |cx| is_shown(PICTURE, cx));
    press("space", cx);
    // Half-way: the second second of a test video is green.
    press("5", cx);
    until("showed the picture there", cx, |cx| time(cx) == "0:01");
    in_window(cx, |_, _| ());

    click(SAVE_PICTURE, cx);

    until("said it was saved", cx, |cx| try_shown(SAID, cx).is_some());
    let pictures = pictures_in(&game);
    assert_eq!(pictures.len(), 1, "{pictures:?}");
    let file_name = pictures[0]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(shown(SAID, cx), format!("Saved as {file_name}"));
    // Named like a screenshot: the game, then the date and time.
    let stem = file_name.strip_suffix(".png").unwrap();
    let named = recorder_core::recording_name::read(stem).expect("a dated name");
    assert_eq!(named.title, "Deadlock");
    assert!(named.started.is_some());
    let picture = image::open(&pictures[0]).unwrap().to_rgb8();
    assert_eq!(picture.dimensions(), (320, 240));
    let middle = picture.get_pixel(160, 120).0;
    assert!(
        middle[1] > 200 && middle[0] < 60 && middle[2] < 60,
        "{middle:?}"
    );

    // What was said goes away by itself.
    cx.executor()
        .advance_clock(SAID_FOR + Duration::from_millis(100));
    cx.run_until_parked();
    assert!(try_shown(SAID, cx).is_none());
}

#[gpui_kit::test]
fn the_star_follows_what_the_library_says_about_the_item(cx: &mut TestAppContext) {
    let file = paused_on_a_long_video(cx);
    assert_eq!(name(KEEP, cx), "Keep");

    cx.update(|cx| set_kept(file.path(), true, cx));
    cx.run_until_parked();
    assert_eq!(name(KEEP, cx), "Stop keeping");

    // Word about another file is not about this video.
    cx.update(|cx| set_kept(std::path::Path::new("other.mp4"), false, cx));
    cx.run_until_parked();
    assert_eq!(name(KEEP, cx), "Stop keeping");
}

#[gpui_kit::test]
fn the_player_closes_when_asked_from_outside(cx: &mut TestAppContext) {
    let _file = paused_on_a_long_video(cx);
    press("f", cx);
    assert!(in_window(cx, |window, _| window.is_fullscreen()));

    cx.update(close);
    cx.run_until_parked();

    assert!(!is_shown(PLAYER, cx));
    assert!(!in_window(cx, |window, _| window.is_fullscreen()));
}
