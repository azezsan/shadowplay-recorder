//! The share panel as a person uses it: opened from a card, the player
//! and the tray, trimmed with the mouse, and read from what the window
//! shows. The videos are made when the tests run, and the clipboard is
//! the test's own.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{MouseButton, TestAppContext, point, px};
use recorder_core::settings::Settings;
use recorder_media::Codec;
use recorder_media::testing::{TestCodec, TestVideo};
use tempfile::TempDir;

use super::*;
use crate::app::AppEvent;
use crate::app::tests::{click, send, shown, start_app_with, try_shown};
use crate::library::LibraryFiles;
use crate::pages::library;
use crate::player;
use recorder_core::share::place_tag;

const HOUR: Duration = Duration::from_secs(60 * 60);

/// The app with a recordings folder in a temp folder, and a clipboard
/// that remembers what it was given.
struct Fixture {
    dir: TempDir,
    clipboard: Rc<RefCell<Vec<PathBuf>>>,
    events: Option<Sender<AppEvent>>,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("videos")).unwrap();
        Self {
            dir,
            clipboard: Rc::default(),
            events: None,
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("videos").canonicalize().unwrap()
    }

    /// Puts a test video in the recordings folder, made `ago`.
    fn put(&self, path: &str, video: &TestVideo, ago: Duration) -> PathBuf {
        let made = video.make();
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(made.path(), &path).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - ago).unwrap();
        path
    }

    /// A flat video this many seconds long, with sound.
    fn put_video(&self, path: &str, seconds: u32) -> PathBuf {
        let video = TestVideo {
            seconds,
            ..TestVideo::new(TestCodec::H264)
        };
        self.put(path, &video, HOUR)
    }

    /// A silent video as big as a recording of a game.
    fn put_noisy(&self, path: &str, seconds: u32) -> PathBuf {
        let video = TestVideo {
            seconds,
            noisy: true,
            sound_tracks: 0,
            ..TestVideo::new(TestCodec::H264)
        };
        self.put(path, &video, HOUR)
    }

    fn start(&mut self, hidden: bool, cx: &mut TestAppContext) {
        let settings = Settings {
            recordings_folder: Some(self.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let files = LibraryFiles::in_folder(&self.dir.path().join("data"));
        let settings = crate::settings::SettingsStore::detached(settings);
        let taken = self.clipboard.clone();
        cx.update(|cx| {
            cx.set_global(Clipboard(Rc::new(move |file| {
                taken.borrow_mut().push(file.to_path_buf());
                Ok(())
            })));
        });
        self.events = Some(start_app_with(settings, files, None, hidden, cx));
    }

    /// Starts the app and opens the share panel on `video`.
    fn share(&mut self, video: &std::path::Path, cx: &mut TestAppContext) {
        self.start(false, cx);
        open_on(video, cx);
        assert!(is_shown(PANEL, cx));
    }

    /// What is on the clipboard: every file it was given, in order.
    fn on_clipboard(&self) -> Vec<PathBuf> {
        self.clipboard.borrow().clone()
    }

    /// The names of the copies kept in the Shared folder.
    fn shared(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.folder().join("Shared"))
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

/// Makes each size stand for `bytes` of the video it is asked about, so
/// that a test's small video can be too big for a size.
fn sizes_are(bytes: u64, cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Limits(Rc::new(move |size| size.limit().map(|_| bytes))));
    });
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

fn is_shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| {
        window.try_find(id).is_some_and(|element| element.visible())
    })
}

/// Opens the panel on `video`, as a button anywhere in the window does.
fn open_on(video: &std::path::Path, cx: &mut TestAppContext) {
    cx.update(|cx| crate::share::open(video.to_path_buf(), cx));
    cx.run_until_parked();
}

fn label(id: impl Into<ElementId>, cx: &mut TestAppContext) -> String {
    let id = id.into();
    in_window(cx, |window, _| {
        window.find(id).label().unwrap_or_default().to_string()
    })
}

fn is_selected(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| window.find(id).selected() == Some(true))
}

fn press(key: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| window.press(key, cx));
}

/// Draws the window until `done`, letting the panel's timers run. The
/// decoder and the copy work on their own threads in real time.
fn until(what: &str, cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let started = Instant::now();
    while !done(cx) {
        assert!(
            started.elapsed() < crate::window::testing::REAL_WORK_WITHIN,
            "never {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }
}

/// Where along the strip `share` of its width is, at half its height.
fn on_strip(share: f32, cx: &mut TestAppContext) -> gpui_kit::Point<gpui_kit::Pixels> {
    in_window(cx, |window, _| {
        let strip = window.find(STRIP).bounds();
        point(
            strip.origin.x + strip.size.width * share,
            strip.origin.y + strip.size.height / 2.,
        )
    })
}

/// Drags from one place on the strip to another, as shares of its width.
fn drag(from: f32, to: f32, cx: &mut TestAppContext) {
    let (from, to) = (on_strip(from, cx), on_strip(to, cx));
    in_window(cx, |window, cx| window.drag(from, to, cx));
}

/// Drags the handle `id` to `to`, a share of the strip's width.
fn drag_handle(id: &'static str, to: f32, cx: &mut TestAppContext) {
    let from = in_window(cx, |window, _| window.find(id).bounds().center());
    let to = on_strip(to, cx);
    in_window(cx, |window, cx| window.drag(from, to, cx));
}

#[gpui_kit::test]
fn share_in_the_player_opens_the_panel_on_its_video_and_pauses_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a match.mp4", 2);
    f.start(false, cx);
    send(f.events.as_ref().unwrap(), AppEvent::PlayVideo(video), cx);
    until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));

    click(player::SHARE, cx);

    assert!(is_shown(PANEL, cx));
    assert_eq!(shown(TITLE, cx), "Share a match");
    // Under the panel the player waits, paused.
    click(CLOSE, cx);
    assert!(!is_shown(PANEL, cx));
    assert_eq!(label(player::PLAY, cx), "Play");
}

#[gpui_kit::test]
fn s_in_the_player_opens_the_panel_and_escape_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.start(false, cx);
    send(f.events.as_ref().unwrap(), AppEvent::PlayVideo(video), cx);
    until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));

    press("s", cx);
    assert!(is_shown(PANEL, cx));

    press("escape", cx);
    assert!(!is_shown(PANEL, cx));
    assert!(is_shown(player::PLAYER, cx), "the player is still open");
    // The player has the keyboard again: Space plays.
    press("space", cx);
    assert_eq!(label(player::PLAY, cx), "Pause");
}

#[gpui_kit::test]
fn share_on_a_card_and_in_its_menu_opens_the_panel(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.put_video("Deadlock/a.mp4", 2);
    f.start(false, cx);
    until("listed the video", cx, |cx| {
        is_shown(library::card_id(0), cx)
    });

    in_window(cx, |window, cx| window.hover(library::card_id(0), cx));
    click(library::share_id(0), cx);

    assert_eq!(shown(TITLE, cx), "Share a");
    assert!(!is_shown(player::PLAYER, cx), "the card was not opened");

    click(CLOSE, cx);
    in_window(cx, |window, cx| window.right_click(library::card_id(0), cx));
    in_window(cx, |window, cx| {
        let entry = window.find_by_label(library::MENU_SHARE).bounds().center();
        window.pointer_down(entry, MouseButton::Left, cx);
        window.pointer_up(entry, MouseButton::Left, cx);
    });

    assert_eq!(shown(TITLE, cx), "Share a");
}

#[gpui_kit::test]
fn share_last_in_the_tray_opens_the_window_on_the_newest_video(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let flat = TestVideo::new(TestCodec::H264);
    f.put("Deadlock/older.mp4", &flat, HOUR * 2);
    f.put("Hollow Mole/newest.mp4", &flat, HOUR);
    // A copy made for sharing is newer still, and is not a video to share.
    f.put("Shared/newest 20 MB.mp4", &flat, Duration::ZERO);
    f.start(true, cx);
    assert!(cx.windows().is_empty());

    send(f.events.as_ref().unwrap(), AppEvent::ShareLast, cx);

    assert_eq!(cx.windows().len(), 1);
    assert_eq!(shown(TITLE, cx), "Share newest");
}

#[gpui_kit::test]
fn only_the_places_that_are_built_are_offered(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share(&video, cx);

    assert_eq!(shown(WHERE_TO, cx), "Where to?");
    assert_eq!(label(COPY, cx), "Copy");
    // Send to phone (#51).
    assert_eq!(label(phone::TILE, cx), "Send to phone");
    // The temporary link is built (#58).
    assert!(is_shown(crate::share::link::TILE, cx));
    // X is built (#53). Until a tile is chosen the main button says so.
    assert!(is_shown(site::site_id("x"), cx));
    // So is TikTok (#54).
    assert!(is_shown(site::site_id("tiktok"), cx));
    // And Instagram (#55).
    assert!(is_shown(site::site_id("instagram"), cx));
    assert_eq!(label(site::POST, cx), site::CHOOSE_WHERE);
    // So is YouTube (#56).
    assert!(is_shown(site::site_id("youtube"), cx));
    // And Everywhere (#57).
    assert_eq!(label(site::EVERYWHERE, cx), "Everywhere");
}

#[gpui_kit::test]
fn the_strip_has_ten_thumbnails_two_handles_and_the_size_beside_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.share(&video, cx);

    until("showed ten thumbnails", cx, |cx| {
        (0..10).all(|place| is_shown(thumbnail_id(place), cx))
    });

    assert!(!is_shown(thumbnail_id(10), cx));
    assert!(is_shown(START_HANDLE, cx));
    assert!(is_shown(END_HANDLE, cx));
    assert!(is_shown(MIDDLE, cx));
    // The whole video to begin with, said in tenths; it fits as it is,
    // so the estimate is the file's own size.
    assert_eq!(shown(CUT, cx), "0:00.0 to 0:04.0 (4.0 s)");
    let size = fs::metadata(&video).unwrap().len();
    assert_eq!(shown(ESTIMATE, cx), format!("About {}", size_text(size)));
}

#[gpui_kit::test]
fn a_handle_dragged_trims_the_part_and_the_estimate_follows(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.share(&video, cx);

    drag_handle(END_HANDLE, 0.75, cx);
    assert_eq!(shown(CUT, cx), "0:00.0 to 0:03.0 (3.0 s)");

    drag_handle(START_HANDLE, 0.25, cx);
    assert_eq!(shown(CUT, cx), "0:01.0 to 0:03.0 (2.0 s)");
    // Half the video, so about half the file.
    let half = fs::metadata(&video).unwrap().len() / 2;
    assert_eq!(shown(ESTIMATE, cx), format!("About {}", size_text(half)));
}

#[gpui_kit::test]
fn the_handles_stop_one_second_apart(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.share(&video, cx);
    drag_handle(END_HANDLE, 0.5, cx);

    // The start handle, dragged past the end handle.
    drag_handle(START_HANDLE, 0.9, cx);
    assert_eq!(shown(CUT, cx), "0:01.0 to 0:02.0 (1.0 s)");

    // The end handle, dragged back past the start handle.
    drag_handle(END_HANDLE, 0.05, cx);
    assert_eq!(shown(CUT, cx), "0:01.0 to 0:02.0 (1.0 s)");
}

#[gpui_kit::test]
fn a_drag_by_the_middle_moves_the_whole_part(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.share(&video, cx);
    drag_handle(END_HANDLE, 0.5, cx);
    drag_handle(START_HANDLE, 0.25, cx);
    assert_eq!(shown(CUT, cx), "0:01.0 to 0:02.0 (1.0 s)");

    // Held in its middle and moved a quarter of the strip to the right.
    drag(0.375, 0.625, cx);
    assert_eq!(shown(CUT, cx), "0:02.0 to 0:03.0 (1.0 s)");

    // It stops at the video's end, as long as it was.
    drag(0.625, 1.5, cx);
    assert_eq!(shown(CUT, cx), "0:03.0 to 0:04.0 (1.0 s)");
}

#[gpui_kit::test]
fn a_click_or_space_plays_the_part_and_it_stops_at_its_end(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 3);
    f.share(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    drag_handle(END_HANDLE, 2. / 3., cx);
    drag_handle(START_HANDLE, 1. / 3., cx);
    assert_eq!(shown(CUT, cx), "0:01.0 to 0:02.0 (1.0 s)");
    // The preview shows where the handle was let go.
    until("showed the start of the part", cx, |cx| {
        shown(PREVIEW_STATE, cx) == "Paused at 0:01.0"
    });

    press("space", cx);
    assert!(shown(PREVIEW_STATE, cx).starts_with("Playing"));
    press("space", cx);
    assert!(shown(PREVIEW_STATE, cx).starts_with("Paused"));

    click(PREVIEW, cx);
    assert!(shown(PREVIEW_STATE, cx).starts_with("Playing"));
    // One second later it is back at the part's start, paused.
    until("played the part to its end", cx, |cx| {
        shown(PREVIEW_STATE, cx) == "Paused at 0:01.0"
    });
}

#[gpui_kit::test]
fn copy_offers_four_sizes_and_remembers_the_one_chosen(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let other = f.put_video("Deadlock/b.mp4", 2);
    let file = f.dir.path().join("data").join("share.json");
    cx.update(|cx| remember_in(file.clone(), cx));
    f.share(&video, cx);

    let offered: Vec<String> = CopySize::ALL
        .iter()
        .map(|size| label(size_id(*size), cx))
        .collect();
    assert_eq!(offered, ["Original", "20 MB", "50 MB", "500 MB"]);
    assert!(is_selected(size_id(CopySize::Mb20), cx));

    click(size_id(CopySize::Mb500), cx);

    assert!(is_selected(size_id(CopySize::Mb500), cx));
    assert!(!is_selected(size_id(CopySize::Mb20), cx));
    // For the next video, and in the file the next run reads.
    click(CLOSE, cx);
    open_on(&other, cx);
    assert!(is_selected(size_id(CopySize::Mb500), cx));
    assert_eq!(Remembered::load(&file).size, CopySize::Mb500);
}

#[gpui_kit::test]
fn a_video_that_fits_goes_on_the_clipboard_as_it_is(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share(&video, cx);
    assert_eq!(try_shown(COPY_STATE, cx), None);

    click(COPY, cx);

    assert_eq!(shown(COPY_STATE, cx), COPIED);
    assert_eq!(f.on_clipboard(), [video]);
    assert_eq!(f.shared(), [] as [&str; 0], "nothing had to be made");

    // "Copied" goes away by itself.
    cx.executor().advance_clock(COPIED_STAYS + LOOK_EVERY);
    cx.run_until_parked();
    assert_eq!(try_shown(COPY_STATE, cx), None);
}

#[gpui_kit::test]
fn copied_is_not_said_when_the_clipboard_did_not_take_the_file(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share(&video, cx);
    cx.update(|cx| {
        cx.set_global(Clipboard(Rc::new(|_| {
            Err(io::Error::other("another program holds the clipboard"))
        })));
    });

    click(COPY, cx);

    assert_eq!(shown(COPY_STATE, cx), NOT_ON_CLIPBOARD);
}

#[gpui_kit::test]
fn a_part_that_fits_is_cut_out_into_the_shared_folder_and_copied(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a match.mp4", 4);
    f.share(&video, cx);
    drag_handle(END_HANDLE, 0.5, cx);

    click(COPY, cx);
    until("copied the part", cx, |cx| {
        try_shown(COPY_STATE, cx).as_deref() == Some(COPIED)
    });

    // Named with the part and the size.
    let name = &*format!("a match (0.00.0-0.02.0) {} 20 MB.mp4", place_tag(&video));
    assert_eq!(f.shared(), [name]);
    let copy = f.folder().join("Shared").join(name);
    assert_eq!(f.on_clipboard(), std::slice::from_ref(&copy));
    let length = recorder_media::open(&copy).unwrap().facts().length;
    assert!((length.as_secs_f64() - 2.).abs() < 0.15, "{length:?}");
}

#[gpui_kit::test]
fn a_video_too_big_for_the_size_is_re_encoded_to_fit(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_noisy("Deadlock/a.mp4", 2);
    let size = fs::metadata(&video).unwrap().len();
    assert!(size > 300_000, "a noisy video is big: {size}");
    sizes_are(200_000, cx);
    f.share(&video, cx);
    // The estimate is the plan's: under the size, not the file's own.
    assert_ne!(shown(ESTIMATE, cx), format!("About {}", size_text(size)));

    click(COPY, cx);
    until("copied the video", cx, |cx| {
        try_shown(COPY_STATE, cx).as_deref() == Some(COPIED)
    });

    let name = format!("a {} 20 MB.mp4", place_tag(&video));
    assert_eq!(f.shared(), std::slice::from_ref(&name));
    let copy = f.folder().join("Shared").join(name);
    assert_eq!(f.on_clipboard(), std::slice::from_ref(&copy));
    let made = fs::metadata(&copy).unwrap().len();
    assert!(made <= 200_000, "{made}");
    let facts = recorder_media::open(&copy).unwrap().facts().clone();
    assert_eq!(facts.picture.unwrap().codec, Codec::H264);
    // The video is where it was, as it was.
    assert_eq!(fs::metadata(&video).unwrap().len(), size);
}

#[gpui_kit::test]
fn the_original_is_copied_whatever_its_size(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_noisy("Deadlock/a.mp4", 2);
    sizes_are(200_000, cx);
    f.share(&video, cx);

    click(size_id(CopySize::Original), cx);
    click(COPY, cx);

    assert_eq!(shown(COPY_STATE, cx), COPIED);
    assert_eq!(f.on_clipboard(), [video]);
}

#[gpui_kit::test]
fn copy_of_an_hevc_video_puts_an_h264_copy_on_the_clipboard(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::Hevc), HOUR);
    f.share(&video, cx);

    // It fits every size whole, and is still not handed over as it is.
    click(size_id(CopySize::Original), cx);
    click(COPY, cx);
    until("copied the video", cx, |cx| {
        try_shown(COPY_STATE, cx).as_deref() == Some(COPIED)
    });

    let name = format!("a {} H.264.mp4", place_tag(&video));
    assert_eq!(f.shared(), std::slice::from_ref(&name));
    let copy = f.folder().join("Shared").join(name);
    assert_eq!(f.on_clipboard(), std::slice::from_ref(&copy));
    let facts = recorder_media::open(&copy).unwrap().facts().clone();
    assert_eq!(facts.picture.unwrap().codec, Codec::H264);
}

#[gpui_kit::test]
fn a_part_too_long_for_the_size_says_how_much_fits_and_trims_to_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 12);
    // Half of the file: less than its sound alone needs for 12 s.
    sizes_are(fs::metadata(&video).unwrap().len() / 2, cx);
    f.share(&video, cx);

    let note = shown(NOTE, cx);
    let fits: f64 = note
        .strip_prefix("Only the last ")
        .and_then(|rest| rest.strip_suffix(" s fit in 20 MB."))
        .unwrap_or_else(|| panic!("{note}"))
        .parse()
        .unwrap();
    assert!((1. ..12.).contains(&fits), "{note}");

    click(TRIM_TO_FIT, cx);

    // The end is kept, and the part now fits.
    let cut = shown(CUT, cx);
    assert!(cut.contains(" to 0:12.0 "), "{cut}");
    assert!(!cut.starts_with("0:00.0"), "{cut}");
    assert_eq!(try_shown(NOTE, cx), None);
    assert!(!is_shown(TRIM_TO_FIT, cx));
}

#[gpui_kit::test]
fn copy_on_a_part_too_long_copies_its_end(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 12);
    sizes_are(fs::metadata(&video).unwrap().len() / 2, cx);
    f.share(&video, cx);
    assert!(is_shown(NOTE, cx));

    click(COPY, cx);
    until("copied the end", cx, |cx| {
        try_shown(COPY_STATE, cx).as_deref() == Some(COPIED)
    });

    let shared = f.shared();
    assert_eq!(shared.len(), 1);
    let end = format!("-0.12.0) {} 20 MB.mp4", place_tag(&video));
    assert!(shared[0].ends_with(&end), "{shared:?}");
    let copy = f.folder().join("Shared").join(&shared[0]);
    let length = recorder_media::open(&copy).unwrap().facts().length;
    assert!(length < Duration::from_secs(11), "{length:?}");
}

#[gpui_kit::test]
fn copy_pressed_again_while_converting_cancels(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_noisy("Deadlock/a.mp4", 20);
    sizes_are(400_000, cx);
    f.share(&video, cx);

    click(COPY, cx);
    assert!(
        label(COPY, cx).starts_with("Cancel ("),
        "{}",
        label(COPY, cx)
    );

    click(COPY, cx);
    until("cancelled", cx, |cx| label(COPY, cx) == "Copy");

    assert_eq!(try_shown(COPY_STATE, cx), None);
    assert_eq!(f.on_clipboard(), [] as [PathBuf; 0]);
    assert_eq!(f.shared(), [] as [&str; 0], "no half-made copy is left");
}

#[gpui_kit::test]
fn a_click_outside_the_panel_closes_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share(&video, cx);

    in_window(cx, |window, cx| {
        let edge = point(px(5.), px(5.));
        window.pointer_down(edge, MouseButton::Left, cx);
        window.pointer_up(edge, MouseButton::Left, cx);
    });

    assert!(!is_shown(PANEL, cx));
    assert!(try_shown(library::MESSAGE, cx).is_some() || is_shown(library::card_id(0), cx));
}

#[gpui_kit::test]
fn a_file_that_is_no_video_says_so_and_cannot_be_copied(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let not_a_video = f.folder().join("notes.mp4");
    fs::write(&not_a_video, b"not a video").unwrap();
    f.share(&not_a_video, cx);

    assert!(is_shown(ERROR, cx));
    let disabled = in_window(cx, |window, _| window.find(COPY).disabled());
    assert_eq!(disabled, Some(true));
    assert!(!is_shown(STRIP, cx));
}
