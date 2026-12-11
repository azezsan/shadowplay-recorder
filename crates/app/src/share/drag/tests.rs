//! Dragging a video out of the window, as a person does it: a press on a
//! card of the library or on the share panel's handle, and a move of the
//! mouse. The system's drag is the test's own, and remembers the files it
//! was handed. The videos are made when the tests run.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{ElementId, MouseButton, Pixels, Point, TestAppContext, Window, point, px};
use recorder_core::settings::Settings;
use recorder_media::copy::{CopySound, Part, Recipe};
use recorder_media::testing::{TestCodec, TestPicture, TestVideo};
use recorder_media::{Codec, DecodeOptions, Decoded};
use tempfile::TempDir;

use super::*;
use crate::app::tests::{shown, start_app_with, try_shown};
use crate::library::LibraryFiles;
use crate::pages::library;
use crate::player;
use crate::share::{COPY_STATE, Clipboard, END_HANDLE, PANEL, STRIP};
use recorder_core::share::place_tag;

const HOUR: Duration = Duration::from_secs(60 * 60);
/// How often the views look at a copy being made.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// The app with a recordings folder in a temp folder, a system drag that
/// remembers what it was handed, and a clipboard that does the same.
struct Fixture {
    dir: TempDir,
    handed: Rc<RefCell<Vec<PathBuf>>>,
    clipboard: Rc<RefCell<Vec<PathBuf>>>,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("videos")).unwrap();
        Self {
            dir,
            handed: Rc::default(),
            clipboard: Rc::default(),
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("videos").canonicalize().unwrap()
    }

    fn write(&self, path: &str, bytes: &[u8]) -> PathBuf {
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - HOUR).unwrap();
        path
    }

    /// Puts a test video in the recordings folder, made an hour ago.
    fn put(&self, path: &str, video: &TestVideo) -> PathBuf {
        let made = video.make();
        self.write(path, &fs::read(made.path()).unwrap())
    }

    fn put_screenshot(&self, path: &str) -> PathBuf {
        let mut png = io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(64, 36, image::Rgb([0, 120, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        self.write(path, png.get_ref())
    }

    /// Starts the app on its library page. The system's drag answers
    /// `taken` for every file it is handed.
    fn start_with(&self, taken: fn() -> io::Result<bool>, cx: &mut TestAppContext) {
        let settings = Settings {
            recordings_folder: Some(self.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let files = LibraryFiles::in_folder(&self.dir.path().join("data"));
        let settings = crate::settings::SettingsStore::detached(settings);
        let (handed, clipboard) = (self.handed.clone(), self.clipboard.clone());
        cx.update(|cx| {
            cx.set_global(SystemDrag(Rc::new(move |file| {
                handed.borrow_mut().push(file.to_path_buf());
                taken()
            })));
            cx.set_global(Clipboard(Rc::new(move |file| {
                clipboard.borrow_mut().push(file.to_path_buf());
                Ok(())
            })));
        });
        start_app_with(settings, files, None, false, cx);
    }

    fn start(&self, cx: &mut TestAppContext) {
        self.start_with(|| Ok(true), cx);
    }

    /// Starts the app and opens the share panel on `video`.
    fn share(&self, video: &Path, cx: &mut TestAppContext) {
        self.start(cx);
        cx.update(|cx| crate::share::open(video.to_path_buf(), cx));
        cx.run_until_parked();
        assert!(is_shown(PANEL, cx));
    }

    /// Every file the system's drag was handed, in order.
    fn handed(&self) -> Vec<PathBuf> {
        self.handed.borrow().clone()
    }

    fn shared(&self, name: &str) -> PathBuf {
        self.folder().join("Shared").join(name)
    }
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

fn middle_of(id: impl Into<ElementId>, cx: &mut TestAppContext) -> Point<Pixels> {
    let id = id.into();
    in_window(cx, |window, _| window.find(id).bounds().center())
}

/// Presses the mouse on the middle of `id`, moves it `across` pixels with
/// the button down, and lets go.
fn drag_from(id: impl Into<ElementId>, across: f32, cx: &mut TestAppContext) {
    let from = middle_of(id, cx);
    let to = point(from.x + px(across), from.y);
    in_window(cx, |window, cx| window.drag(from, to, cx));
}

/// Draws the window until `done`, letting the views' timers run. The
/// copy is made on its own thread in real time.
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

fn hevc() -> TestVideo {
    TestVideo::new(TestCodec::Hevc)
}

fn picture_of_file(file: &Path) -> recorder_media::PictureFacts {
    let media = recorder_media::open(file).unwrap();
    media.facts().picture.clone().unwrap()
}

/// The red, green and blue in the middle of the picture a second into
/// `file`, as the window would show it without the renderer.
fn middle_colour(file: &Path) -> [u8; 3] {
    let mut decoder = recorder_media::open(file)
        .unwrap()
        .decoder(DecodeOptions {
            hardware: false,
            ..DecodeOptions::default()
        })
        .unwrap();
    decoder.seek(Duration::from_secs(1)).unwrap();
    loop {
        if let Decoded::Picture(picture) = decoder.next().unwrap().expect("a picture") {
            let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
            let pixel = &picture.bgra[middle..middle + 4];
            return [pixel[2], pixel[1], pixel[0]];
        }
    }
}

#[gpui_kit::test]
fn dragging_an_h264_video_s_card_hands_its_file_over_and_does_not_play_it(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::H264));
    f.start(cx);

    drag_from(library::card_id(0), 40., cx);

    assert_eq!(f.handed(), [video]);
    assert!(!is_shown(player::PICTURE, cx));
    assert!(
        !f.folder().join("Shared").exists(),
        "nothing had to be made"
    );
}

#[gpui_kit::test]
fn a_press_that_barely_moves_is_still_a_click(cx: &mut TestAppContext) {
    let f = Fixture::new();
    f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::H264));
    f.start(cx);

    drag_from(library::card_id(0), 3., cx);

    assert_eq!(f.handed(), Vec::<PathBuf>::new());
    until("played the video", cx, |cx| is_shown(player::PICTURE, cx));
}

#[gpui_kit::test]
fn a_drag_reaches_the_system_even_when_the_mouse_has_left_the_card(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::H264));
    f.start(cx);

    // One move, straight to a place far outside the card.
    let from = middle_of(library::card_id(0), cx);
    in_window(cx, |window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
        let far = point(from.x + px(600.), from.y + px(300.));
        window.pointer_move(far, Some(MouseButton::Left), cx);
        window.pointer_up(far, MouseButton::Left, cx);
    });

    assert_eq!(f.handed(), [video]);
}

#[gpui_kit::test]
fn the_mouse_moving_with_no_button_down_drags_nothing(cx: &mut TestAppContext) {
    let f = Fixture::new();
    f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::H264));
    f.start(cx);

    // A click whose release the window never heard of, as after the
    // system's own drag, and then the mouse wandering off.
    let from = middle_of(library::card_id(0), cx);
    in_window(cx, |window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(point(from.x + px(80.), from.y), None, cx);
        window.pointer_move(point(from.x + px(160.), from.y), None, cx);
    });

    assert_eq!(f.handed(), Vec::<PathBuf>::new());
}

#[gpui_kit::test]
fn dragging_a_screenshot_s_card_hands_the_picture_over(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/shot.png");
    f.start(cx);

    drag_from(library::card_id(0), 40., cx);

    assert_eq!(f.handed(), [picture]);
}

#[gpui_kit::test]
fn an_hevc_video_s_first_drag_makes_an_h264_copy_and_the_next_hands_it_over(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &hevc());
    f.start(cx);
    let copy = f.shared(&format!("a {} H.264.mp4", place_tag(&video)));

    drag_from(library::card_id(0), 40., cx);

    // The card says a copy is being made, and nothing is handed over.
    assert_eq!(f.handed(), Vec::<PathBuf>::new());
    let progress = shown(progress_id(0), cx);
    assert!(progress.ends_with('%'), "{progress}");
    until("made the copy", cx, |cx| {
        try_shown(progress_id(0), cx).is_none()
    });
    assert_eq!(f.handed(), Vec::<PathBuf>::new());
    let picture = picture_of_file(&copy);
    assert_eq!(picture.codec, Codec::H264);
    assert_eq!((picture.width, picture.height), (320, 240));
    assert!(!is_shown(player::PICTURE, cx));

    drag_from(library::card_id(0), 40., cx);

    assert_eq!(f.handed(), [copy]);
}

#[gpui_kit::test]
fn a_second_drag_while_the_copy_is_being_made_starts_nothing_more(cx: &mut TestAppContext) {
    let f = Fixture::new();
    f.put("Deadlock/a.mp4", &hevc());
    f.start(cx);

    drag_from(library::card_id(0), 40., cx);
    drag_from(library::card_id(0), 40., cx);

    until("made the copy", cx, |cx| {
        try_shown(progress_id(0), cx).is_none()
    });
    assert_eq!(f.handed(), Vec::<PathBuf>::new());
    let made: Vec<_> = fs::read_dir(f.folder().join("Shared")).unwrap().collect();
    assert_eq!(made.len(), 1);
}

#[gpui_kit::test]
fn an_hdr_video_s_copy_is_h264_at_normal_brightness(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put(
        "Deadlock/a.mp4",
        &TestVideo {
            hdr: true,
            shows: TestPicture::Flat([200, 120, 40]),
            ..hevc()
        },
    );
    f.start(cx);
    let copy = f.shared(&format!("a {} H.264.mp4", place_tag(&video)));

    drag_from(library::card_id(0), 40., cx);
    until("made the copy", cx, |_| copy.exists());

    let picture = picture_of_file(&copy);
    assert_eq!(picture.codec, Codec::H264);
    assert!(!picture.hdr);
    // The same video re-encoded without the renderer keeps its HDR signal
    // in eight bits, which looks washed out. The copy does not look like
    // that: the renderer drew its pictures.
    let washed_out = f.dir.path().join("washed-out.mp4");
    recorder_media::copy::encode(
        &video,
        Part {
            start: Duration::ZERO,
            end: Duration::from_secs(2),
        },
        &Recipe {
            width: 320,
            height: 240,
            frames_per_second: 30.,
            video_bits: 1_000_000,
            sound: CopySound::Silent,
            on_the_processor: true,
        },
        &washed_out,
        &mut |_| {},
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    let (drawn, undrawn) = (middle_colour(&copy), middle_colour(&washed_out));
    let apart: u32 = drawn
        .iter()
        .zip(undrawn)
        .map(|(a, b)| u32::from(a.abs_diff(b)))
        .sum();
    assert!(apart > 30, "{drawn:?} is as washed out as {undrawn:?}");
}

#[gpui_kit::test]
fn a_drag_the_system_cannot_do_is_said_on_the_page(cx: &mut TestAppContext) {
    let f = Fixture::new();
    f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::H264));
    f.start_with(|| Err(io::Error::other("no drag here")), cx);

    drag_from(library::card_id(0), 40., cx);

    let notice = shown(library::NOTICE, cx);
    assert_eq!(notice, "Couldn't drag this file: no drag here");
}

#[gpui_kit::test]
fn the_panel_s_handle_hands_over_a_video_that_fits_as_it_is(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::H264));
    f.share(&video, cx);
    assert_eq!(shown(HANDLE_TEXT, cx), DRAG_INTO_AN_APP);

    drag_from(HANDLE, 40., cx);

    assert_eq!(f.handed(), [video]);
    assert!(is_shown(PANEL, cx), "the panel stays open");
}

#[gpui_kit::test]
fn the_panel_s_handle_makes_the_part_first_and_hands_it_over_on_the_next_drag(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    let video = f.put(
        "Deadlock/a.mp4",
        &TestVideo {
            seconds: 4,
            ..TestVideo::new(TestCodec::H264)
        },
    );
    f.share(&video, cx);
    // The end handle to the middle: the first two seconds.
    let from = middle_of(END_HANDLE, cx);
    let strip = in_window(cx, |window, _| window.find(STRIP).bounds());
    let to = point(strip.origin.x + strip.size.width * 0.5, from.y);
    in_window(cx, |window, cx| window.drag(from, to, cx));
    // Named after the part and the size chosen, which is 20 MB at first.
    let copy = f.shared(&format!(
        "a (0.00.0-0.02.0) {} 20 MB.mp4",
        place_tag(&video)
    ));

    drag_from(HANDLE, 40., cx);

    assert_eq!(f.handed(), Vec::<PathBuf>::new());
    until("made the part", cx, |cx| {
        try_shown(COPY_STATE, cx).as_deref() == Some(READY)
    });
    assert!(copy.exists());
    assert_eq!(*f.clipboard.borrow(), Vec::<PathBuf>::new());

    drag_from(HANDLE, 40., cx);

    assert_eq!(f.handed(), [copy]);
}

#[gpui_kit::test]
fn the_panel_s_handle_makes_an_h264_copy_of_an_hevc_video_first(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &hevc());
    f.share(&video, cx);
    let copy = f.shared(&format!("a {} 20 MB H.264.mp4", place_tag(&video)));

    drag_from(HANDLE, 40., cx);

    let making = shown(HANDLE_TEXT, cx);
    assert!(making.starts_with("Making a copy"), "{making}");
    until("made the copy", cx, |cx| {
        try_shown(COPY_STATE, cx).as_deref() == Some(READY)
    });
    assert_eq!(f.handed(), Vec::<PathBuf>::new());
    assert_eq!(picture_of_file(&copy).codec, Codec::H264);
    assert_eq!(shown(HANDLE_TEXT, cx), DRAG_INTO_AN_APP);

    drag_from(HANDLE, 40., cx);

    assert_eq!(f.handed(), [copy]);
}
