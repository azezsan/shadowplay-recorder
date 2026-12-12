//! Send to phone as a person uses it: the card opened from the share
//! panel's tile and from the library's selection bar, read from what the
//! window shows, with the phone played by an HTTP client on the loopback
//! address. Nothing leaves the machine and no phone is needed.

use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{ElementId, TestAppContext};
use recorder_core::settings::Settings;
use recorder_core::share::phone::{NO_NETWORK, Options};
use recorder_media::Codec;
use recorder_media::testing::{TestCodec, TestVideo};
use tempfile::TempDir;

use super::*;
use crate::app::tests::{click, shown, start_app_with, try_shown};
use crate::library::LibraryFiles;
use crate::pages::library;
use crate::share::{self as panel};
use recorder_core::share::place_tag;

const HOUR: Duration = Duration::from_secs(60 * 60);

/// The app with a recordings folder in a temp folder, on a "home
/// network" that is the loopback address.
struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("videos")).unwrap();
        Self { dir }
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

    fn put_video(&self, path: &str, codec: TestCodec) -> PathBuf {
        self.put(path, &TestVideo::new(codec), HOUR)
    }

    /// Starts the app on a network whose home address is `address`.
    fn start_on(&self, address: Option<IpAddr>, cx: &mut TestAppContext) {
        let settings = Settings {
            recordings_folder: Some(self.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let files = LibraryFiles::in_folder(&self.dir.path().join("data"));
        let settings = crate::settings::SettingsStore::detached(settings);
        cx.update(|cx| cx.set_global(Network(Rc::new(move || address))));
        start_app_with(settings, files, None, false, cx);
    }

    fn start(&self, cx: &mut TestAppContext) {
        self.start_on(Some(IpAddr::V4(Ipv4Addr::LOCALHOST)), cx);
    }

    /// Starts the app and opens the card on `files`, whole.
    fn send(&self, files: &[&Path], cx: &mut TestAppContext) {
        self.start(cx);
        send_files(files, cx);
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

fn send_files(files: &[&Path], cx: &mut TestAppContext) {
    let files = files.iter().map(|file| Sending::whole(file)).collect();
    cx.update(|cx| open(files, cx));
    cx.run_until_parked();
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

/// Draws the window until `done`, letting the card's timer run. Copies
/// and the listener work on their own threads in real time.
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

fn until_says(text: &str, cx: &mut TestAppContext) {
    until(&format!("said {text}"), cx, |cx| {
        try_shown(STATE, cx).is_some_and(|said| said == text)
    });
}

/// Whether the window is left out of screen captures right now.
fn hidden_from_capture(cx: &mut TestAppContext) -> bool {
    in_window(cx, |_, cx| {
        cx.try_global::<Hidden>().is_some_and(|hidden| hidden.0)
    })
}

/// The address under the code, as `(where to connect, the path)`.
fn address(cx: &mut TestAppContext) -> (SocketAddr, String) {
    let address = shown(ADDRESS, cx);
    let (at, code) = address
        .strip_prefix("http://")
        .expect("a plain address")
        .split_once('/')
        .unwrap();
    (at.parse().unwrap(), format!("/{code}"))
}

/// What a phone gets for `path`: the status and the body. `None` when
/// nothing listens there.
fn get(at: SocketAddr, path: &str) -> Option<(u16, Vec<u8>)> {
    let mut stream = TcpStream::connect_timeout(&at, Duration::from_secs(2)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream
        .write_all(format!("GET {path} HTTP/1.1\r\nHost: pc\r\n\r\n").as_bytes())
        .ok()?;
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).ok()?;
    let end = answer.windows(4).position(|four| four == b"\r\n\r\n")?;
    let top = String::from_utf8_lossy(&answer[..end]).into_owned();
    let status = top.split(' ').nth(1)?.parse().ok()?;
    Some((status, answer[end + 4..].to_vec()))
}

fn page(at: SocketAddr, path: &str) -> String {
    let (status, body) = get(at, path).expect("the page");
    assert_eq!(status, 200);
    String::from_utf8(body).unwrap()
}

/// The kind of video the phone gets as file `number`, and how long it is.
fn video_sent(at: SocketAddr, path: &str, number: usize) -> (Codec, Duration) {
    let (status, body) = get(at, &format!("{path}/{number}")).expect("the file");
    assert_eq!(status, 200);
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("got.mp4");
    fs::write(&file, body).unwrap();
    let facts = recorder_media::open(&file).unwrap().facts().clone();
    (facts.picture.unwrap().codec, facts.length)
}

#[gpui_kit::test]
fn the_tile_in_the_share_panel_opens_a_card_with_a_qr_code(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a match.mp4", TestCodec::H264);
    f.start(cx);
    cx.update(|cx| panel::open(video.clone(), cx));
    cx.run_until_parked();
    assert!(!is_shown(CARD, cx));

    click(TILE, cx);

    assert!(is_shown(CARD, cx));
    assert!(is_shown(QR, cx));
    assert_eq!(shown(TITLE, cx), "Send a match.mp4 to your phone");
    assert_eq!(shown(STATE, cx), "Scan the code with your phone's camera.");
    // The home-network address, a random port and a 32-character path.
    let (at, path) = address(cx);
    assert_eq!(at.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_ne!(at.port(), 0);
    assert_eq!(path.len(), 33);
    // The phone page has the video, to play and to save.
    let page = page(at, &path);
    assert!(page.contains("a match.mp4"));
    assert!(page.contains("Save to phone"));
    assert!(!page.contains("Save all"));
    assert_eq!(video_sent(at, &path, 1).0, Codec::H264);
    // The video's own file was sent: nothing was prepared.
    assert_eq!(f.shared(), [] as [&str; 0]);
}

#[gpui_kit::test]
fn the_selection_bar_in_the_library_sends_what_is_selected(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let flat = TestVideo::new(TestCodec::H264);
    f.put("Deadlock/older.mp4", &flat, HOUR * 2);
    f.put("Deadlock/newer.mp4", &flat, HOUR);
    f.start(cx);
    until("listed the videos", cx, |cx| {
        is_shown(library::card_id(1), cx)
    });
    assert!(!is_shown(library::BAR_PHONE, cx));
    click(library::SELECT_ALL, cx);

    click(library::BAR_PHONE, cx);

    assert!(is_shown(CARD, cx));
    assert!(is_shown(QR, cx));
    assert_eq!(shown(TITLE, cx), "Send 2 files to your phone");
    let (at, path) = address(cx);
    let page = page(at, &path);
    assert!(page.contains("Save all (2)"));
    // In the library's order: the newest first.
    assert!(page.find("newer.mp4").unwrap() < page.find("older.mp4").unwrap());
}

#[gpui_kit::test]
fn with_no_usable_network_the_card_says_so(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", TestCodec::H264);
    f.start_on(None, cx);

    send_files(&[&video], cx);

    assert!(is_shown(CARD, cx));
    assert_eq!(shown(STATE, cx), NO_NETWORK);
    assert!(!is_shown(QR, cx));
    assert!(!is_shown(ADDRESS, cx));
    assert!(!hidden_from_capture(cx));
}

#[gpui_kit::test]
fn a_video_that_is_not_h264_is_prepared_first(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", TestCodec::Hevc);

    f.send(&[&video], cx);

    // How far it has got depends on the machine: a short video can be half
    // done before the card is first read.
    let state = shown(STATE, cx);
    assert!(state.starts_with("Preparing "), "{state}");
    assert!(!is_shown(QR, cx));
    until("showed the code", cx, |cx| is_shown(QR, cx));
    let (at, path) = address(cx);
    assert_eq!(video_sent(at, &path, 1).0, Codec::H264);
    let name = format!("a {} phone.mp4", place_tag(&video));
    assert_eq!(f.shared(), std::slice::from_ref(&name));
    assert!(page(at, &path).contains(&name));
}

#[gpui_kit::test]
fn an_hdr_video_is_prepared_first(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let hdr = TestVideo {
        hdr: true,
        ..TestVideo::new(TestCodec::Hevc)
    };
    let video = f.put("Deadlock/bright.mp4", &hdr, HOUR);

    f.send(&[&video], cx);

    until("showed the code", cx, |cx| is_shown(QR, cx));
    let (at, path) = address(cx);
    let name = format!("bright {} phone.mp4", place_tag(&video));
    let file = f.folder().join("Shared").join(name);
    let facts = recorder_media::open(&file).unwrap().facts().clone();
    let picture = facts.picture.unwrap();
    assert_eq!(picture.codec, Codec::H264);
    assert!(!picture.hdr);
    assert_eq!(video_sent(at, &path, 1).0, Codec::H264);
}

#[gpui_kit::test]
fn the_part_cut_in_the_share_panel_is_what_is_sent(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let long = TestVideo {
        seconds: 10,
        ..TestVideo::new(TestCodec::H264)
    };
    let video = f.put("Deadlock/a.mp4", &long, HOUR);
    f.start(cx);
    cx.update(|cx| panel::open(video.clone(), cx));
    cx.run_until_parked();
    // The end handle, dragged to the middle of the strip.
    let (from, to) = in_window(cx, |window, _| {
        let strip = window.find(panel::STRIP).bounds();
        (
            window.find(panel::END_HANDLE).bounds().center(),
            strip.center(),
        )
    });
    in_window(cx, |window, cx| window.drag(from, to, cx));
    assert_eq!(shown(panel::CUT, cx), "0:00.0 to 0:05.0 (5.0 s)");

    click(TILE, cx);

    until("showed the code", cx, |cx| is_shown(QR, cx));
    let (at, path) = address(cx);
    let (codec, length) = video_sent(at, &path, 1);
    assert_eq!(codec, Codec::H264);
    assert!(
        length > Duration::from_secs(4) && length < Duration::from_secs(6),
        "{length:?}"
    );
    assert_eq!(
        f.shared(),
        [format!("a (0.00.0-0.05.0) {}.mp4", place_tag(&video))]
    );
}

#[gpui_kit::test]
fn the_card_follows_the_phone_from_opened_to_saved(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let flat = TestVideo::new(TestCodec::H264);
    let one = f.put("Deadlock/one.mp4", &flat, HOUR);
    let two = f.put("Deadlock/two.mp4", &flat, HOUR * 2);
    f.send(&[&one, &two], cx);
    let (at, path) = address(cx);

    page(at, &path);
    until_says("Opened on your phone.", cx);

    get(at, &format!("{path}/1/save")).unwrap();
    until_says("Saving 50% (Saved 1 of 2)", cx);
    assert!(is_shown(QR, cx));

    get(at, &format!("{path}/2/save")).unwrap();
    until_says("Saved", cx);

    // Every file was saved whole: nothing is served any more, and the
    // code is gone.
    assert!(get(at, &path).is_none());
    assert!(!is_shown(QR, cx));
    assert!(!is_shown(NEW_CODE, cx));
    assert!(!hidden_from_capture(cx));
}

#[gpui_kit::test]
fn a_code_expires_and_new_code_gives_another(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", TestCodec::H264);
    f.start(cx);
    cx.update(|cx| {
        cx.set_global(Times(Options {
            lives: Duration::from_millis(300),
            ..Options::default()
        }));
    });
    send_files(&[&video], cx);
    let (at, path) = address(cx);
    assert!(!is_shown(NEW_CODE, cx));

    until_says("Expired", cx);

    assert!(!is_shown(QR, cx));
    assert!(!hidden_from_capture(cx));
    assert!(get(at, &path).is_none());

    // The next code lives as long as the app's codes do.
    cx.update(|cx| cx.set_global(Times(Options::default())));
    click(NEW_CODE, cx);

    assert!(is_shown(QR, cx));
    assert_eq!(shown(STATE, cx), "Scan the code with your phone's camera.");
    let (now_at, new_path) = address(cx);
    assert_ne!(new_path, path);
    assert!(page(now_at, &new_path).contains("a.mp4"));
    // The old code opens nothing on the new listener either.
    assert_eq!(get(now_at, &path).unwrap().0, 404);
}

#[gpui_kit::test]
fn the_window_is_hidden_from_screen_capture_while_the_code_shows(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", TestCodec::H264);
    f.start(cx);
    assert!(!hidden_from_capture(cx));

    send_files(&[&video], cx);
    assert!(is_shown(QR, cx));
    assert!(hidden_from_capture(cx));

    click(CLOSE, cx);

    assert!(!is_shown(CARD, cx));
    assert!(!hidden_from_capture(cx));
}

#[gpui_kit::test]
fn closing_the_card_stops_serving(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", TestCodec::H264);
    f.send(&[&video], cx);
    let (at, path) = address(cx);
    assert!(get(at, &path).is_some());

    in_window(cx, |window, cx| window.press("escape", cx));

    assert!(!is_shown(CARD, cx));
    assert!(get(at, &path).is_none());

    // And so does a click beside the card.
    send_files(&[&video], cx);
    let (at, path) = address(cx);
    in_window(cx, |window, cx| {
        let edge = gpui_kit::point(gpui_kit::px(5.), gpui_kit::px(5.));
        window.pointer_down(edge, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(edge, gpui_kit::MouseButton::Left, cx);
    });
    assert!(!is_shown(CARD, cx));
    assert!(get(at, &path).is_none());
}

#[gpui_kit::test]
fn the_card_closed_over_the_share_panel_gives_the_panel_its_keys_back(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", TestCodec::H264);
    f.start(cx);
    cx.update(|cx| panel::open(video.clone(), cx));
    cx.run_until_parked();
    click(TILE, cx);

    in_window(cx, |window, cx| window.press("escape", cx));

    // Only the card closed, and the next Escape is the panel's.
    assert!(!is_shown(CARD, cx));
    assert!(is_shown(panel::PANEL, cx));
    in_window(cx, |window, cx| window.press("escape", cx));
    assert!(!is_shown(panel::PANEL, cx));
}

#[gpui_kit::test]
fn a_file_that_cannot_be_read_is_not_sent(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let broken = f.folder().join("Deadlock").join("broken.mp4");
    fs::create_dir_all(broken.parent().unwrap()).unwrap();
    fs::write(&broken, b"not a video").unwrap();

    f.send(&[&broken], cx);

    assert!(is_shown(CARD, cx));
    assert!(shown(STATE, cx).starts_with("broken.mp4 could not be read"));
    assert!(!is_shown(QR, cx));
}

#[gpui_kit::test]
fn a_screenshot_is_sent_as_it_is_beside_a_video(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", TestCodec::H264);
    let shot = f.folder().join("Deadlock").join("shot.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 30, 255]))
        .save(&shot)
        .unwrap();

    f.send(&[&shot, &video], cx);

    assert_eq!(shown(TITLE, cx), "Send 2 files to your phone");
    let (at, path) = address(cx);
    let page = page(at, &path);
    assert!(page.contains(&format!(r#"<img alt="" src="{path}/1">"#)));
    assert!(page.contains("Save all (2)"));
    let (status, body) = get(at, &format!("{path}/1/save")).unwrap();
    assert_eq!(status, 200);
    assert_eq!(body, fs::read(&shot).unwrap());
}
