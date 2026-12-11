//! Posting as a person uses it: the X tile in the share panel, the status
//! line in the main window and the accounts page, read from what the
//! window shows.
//!
//! No test opens a webview or reaches a site. X is a page of the test's
//! own behind the `Browser` seam: it answers the driver as X's composer
//! would, and the test plays the user, who signs in, solves the captcha
//! and presses Post. The videos are made when the tests run.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, ElementId, TestAppContext, Window, point, px};
use recorder_core::engine::Status;
use recorder_core::posting::Remembered;
use recorder_core::posting::accounts::Kept;
use recorder_core::session::Phase;
use recorder_core::settings::Settings;
use recorder_core::site_browser::Site;
use recorder_core::site_browser::page::{Found, Look, Page, PageError};
use recorder_core::site_browser::sites::x;
use recorder_core::site_browser::steps::Target;
use recorder_media::Codec;
use recorder_media::testing::{TestCodec, TestVideo};
use recorder_site_window::Placement;
use tempfile::TempDir;

use super::browser::{Browser, Hold, InUse};
use super::line::{self, IN_PANEL, MAIN};
use super::*;
use crate::app::AppEvent;
use crate::app::tests::{click, open_page, send, start_app_with};
use crate::library::LibraryFiles;
use crate::pages::accounts;
use crate::share::drag::SystemDrag;
use crate::share::site::{CAPTION, CHOOSE_WHERE, POST, site_id};
use crate::share::{self, Clipboard};

// #58: the temporary link, with Streamable as a page of this file's fake.
mod link;

const LINK: &str = "https://x.com/somebody/status/1234567890";
const PRESS_POST: &str = "The video is in X's window. Press Post there.";
const POSTED: &str = "Posted to X.";

/// X, as far as the app can tell: what its page shows, and what was
/// asked of its window.
#[derive(Default)]
struct World {
    /// Every time the window was asked for: where the page was sent and
    /// where the window was put.
    opened: Vec<(Option<String>, Placement)>,
    /// Every move of the window since.
    placed: Vec<Placement>,
    /// The window is gone.
    closed: bool,
    /// The site's session cookie is in the profile.
    signed_in: bool,
    /// The site sends a signed-out visitor to its sign-in page.
    asks_to_sign_in: bool,
    captcha: bool,
    address: String,
    went_to: Vec<String>,
    attached: Vec<PathBuf>,
    /// The page never shows the video it was given.
    ignores_the_video: bool,
    /// X is still taking the video: its Post button is off.
    uploading: bool,
    /// The link in the "sent" notice, once the user pressed Post.
    sent: Option<String>,
    cache_emptied: u32,
    /// The data folder the profiles are in.
    data: PathBuf,
    // #58: what Streamable's page shows as the uploaded video's link.
    link: Option<String>,
}

/// The test's browser, its one site window and that window's page.
#[derive(Clone)]
struct Fake {
    world: Arc<Mutex<World>>,
    /// The test's hurry. Looking for the "sent" notice ends it, so that
    /// the user's half hour is real again.
    hurry: Arc<AtomicU64>,
    /// The half hour after a hand-over is hurried through too.
    never_confirms: bool,
}

impl Fake {
    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }
}

impl Browser for Fake {
    fn open(
        &self,
        site: &Site,
        address: Option<&str>,
        placement: Placement,
        cx: &mut App,
    ) -> Arc<dyn Hold> {
        // The site's window makes its profile folder, as the real one does.
        fs::create_dir_all(self.profile_folder(site, cx).unwrap()).unwrap();
        let mut world = self.world();
        world.opened.push((address.map(str::to_string), placement));
        world.closed = false;
        if let Some(address) = address {
            world.address = address.to_string();
        }
        Arc::new(self.clone())
    }

    fn close(&self, _: &Site, _: &mut App) {
        self.world().closed = true;
    }

    fn profile_folder(&self, site: &Site, _: &App) -> Option<PathBuf> {
        Some(site.profile_folder(&self.world().data))
    }
}

impl Hold for Fake {
    fn page(&self) -> Box<dyn Page + Send> {
        Box::new(self.clone())
    }

    fn place(&self, placement: Placement) {
        self.world().placed.push(placement);
    }

    fn closed(&self) -> bool {
        self.world().closed
    }

    fn has_cookie(&self, address: &str, name: &str) -> Result<bool, String> {
        // Only a listed site's own cookie, at its own address, is asked for.
        assert!(
            recorder_core::site_browser::sites::ALL
                .iter()
                .any(|site| (site.address().as_str(), site.session_cookie) == (address, name)),
            "{address} {name}"
        );
        Ok(self.world().signed_in)
    }

    fn clear_cache(&self) -> Result<(), String> {
        self.world().cache_emptied += 1;
        Ok(())
    }
}

const SIGN_IN_PAGE: &str = "https://x.com/i/flow/login";

impl Page for Fake {
    fn go_to(&mut self, address: &str) -> Result<(), PageError> {
        let mut world = self.world();
        world.went_to.push(address.to_string());
        world.address = if world.asks_to_sign_in && !world.signed_in {
            SIGN_IN_PAGE.to_string()
        } else {
            address.to_string()
        };
        Ok(())
    }

    fn look(&mut self) -> Result<Look, PageError> {
        let mut world = self.world();
        // Signed in, X leaves its sign-in page.
        if world.address == SIGN_IN_PAGE && world.signed_in {
            world.address = "https://x.com/home".to_string();
        }
        Ok(Look {
            address: world.address.clone(),
            password_field: false,
            captcha_height: if world.captcha { 300. } else { 0. },
        })
    }

    fn find(&mut self, target: &Target) -> Result<Option<Found>, PageError> {
        let world = self.world();
        let composing = world.address.contains("/intent/tweet");
        let has_video = !world.attached.is_empty() && !world.ignores_the_video;
        let found = |link: Option<String>| Found {
            x: 10.,
            y: 10.,
            link,
        };
        Ok(if target.css.contains("toast") {
            if !self.never_confirms {
                self.hurry.store(0, Ordering::Relaxed);
            }
            world.sent.clone().map(|link| found(Some(link)))
        } else if target.css.contains("tweetTextarea") {
            composing.then(|| found(None))
        } else if target.css.contains("attachments") {
            (composing && has_video).then(|| found(None))
        } else if target.css.contains("tweetButton") {
            (composing && has_video && !world.uploading).then(|| found(None))
        // #58: Streamable shows the link as soon as it has the file.
        } else if target.css.contains("video-url") {
            let link = world.link.clone().filter(|_| has_video);
            link.map(|link| found(Some(link)))
        } else {
            None
        })
    }

    fn has_text(&mut self, text: &str) -> Result<bool, PageError> {
        // #58: Streamable's own word over a video that is going up.
        Ok(text == "Uploading..." && self.world().uploading)
    }

    fn attach(&mut self, _: &Target, file: &Path) -> Result<bool, PageError> {
        let mut world = self.world();
        // Streamable's page takes a file as X's composer does (#58).
        if !world.address.contains("/intent/tweet") && !world.address.contains("streamable.com") {
            return Ok(false);
        }
        world.attached.push(file.to_path_buf());
        Ok(true)
    }

    fn click(&mut self, _: f64, _: f64) -> Result<(), PageError> {
        panic!("the app clicked in X's page");
    }

    fn type_text(&mut self, _: &str) -> Result<(), PageError> {
        panic!("the app typed in X's page");
    }

    fn leave_field(&mut self) -> Result<(), PageError> {
        panic!("the app left a field in X's page");
    }
}

/// The app with a recordings folder and a data folder in a temp folder,
/// X as a page of the test's own, and a clipboard that remembers.
struct Fixture {
    dir: TempDir,
    x: Fake,
    clipboard: Rc<RefCell<Vec<PathBuf>>>,
    /// Every file the system's drag was handed.
    dragged: Rc<RefCell<Vec<PathBuf>>>,
    events: Option<Sender<AppEvent>>,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("videos")).unwrap();
        fs::create_dir(dir.path().join("data")).unwrap();
        let world = World {
            data: dir.path().join("data"),
            ..World::default()
        };
        Self {
            x: Fake {
                world: Arc::new(Mutex::new(world)),
                hurry: Arc::default(),
                never_confirms: false,
            },
            dir,
            clipboard: Rc::default(),
            dragged: Rc::default(),
            events: None,
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("videos").canonicalize().unwrap()
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn put(&self, path: &str, video: &TestVideo) -> PathBuf {
        let made = video.make();
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(made.path(), &path).unwrap();
        path
    }

    /// A video this many seconds long that every site plays as it is.
    fn put_video(&self, path: &str, seconds: u32) -> PathBuf {
        let video = TestVideo {
            seconds,
            ..TestVideo::new(TestCodec::H264)
        };
        self.put(path, &video)
    }

    fn start(&mut self, cx: &mut TestAppContext) {
        let settings = Settings {
            recordings_folder: Some(self.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let files = LibraryFiles::in_folder(&self.data());
        let settings = crate::settings::SettingsStore::detached(settings);
        let (taken, x, data) = (self.clipboard.clone(), self.x.clone(), self.data());
        let dragged = self.dragged.clone();
        cx.update(|cx| {
            cx.set_global(SystemDrag(Rc::new(move |file| {
                dragged.borrow_mut().push(file.to_path_buf());
                Ok(true)
            })));
            cx.set_global(Clipboard(Rc::new(move |file| {
                taken.borrow_mut().push(file.to_path_buf());
                Ok(())
            })));
            cx.set_global(Pace {
                nap: Some(Duration::from_millis(2)),
                hurry: x.hurry.clone(),
            });
            cx.set_global(InUse(Rc::new(x)));
            init(&data, cx);
        });
        self.events = Some(start_app_with(settings, files, None, false, cx));
    }

    /// Starts the app, opens the share panel on `video` and chooses X.
    fn share_to_x(&mut self, video: &Path, cx: &mut TestAppContext) {
        self.start(cx);
        cx.update(|cx| share::open(video.to_path_buf(), cx));
        cx.run_until_parked();
        click(site_id("x"), cx);
    }

    /// What posting remembers, as it is on disk.
    fn remembered(&self) -> Remembered {
        Remembered::load(&self.data().join(REMEMBERED_FILE))
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.x.world()
    }

    /// Where X's window is: on screen or not.
    fn on_screen(&self) -> bool {
        let world = self.world();
        let last = world.placed.last().copied();
        last.unwrap_or_else(|| world.opened.last().unwrap().1) == Placement::OnScreen
    }

    /// A game is running, or no longer.
    fn game(&self, running: bool, cx: &mut TestAppContext) {
        let phase = if running {
            Phase::Recording
        } else {
            Phase::Idle
        };
        let status = Status::new("Deadlock", phase, None, false);
        send(self.events.as_ref().unwrap(), AppEvent::Status(status), cx);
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

/// The text of the element `id`, or nothing if it is not shown.
fn text(id: impl Into<ElementId>, cx: &mut TestAppContext) -> String {
    let id = id.into();
    in_window(cx, |window, _| {
        let element = window.try_find(id)?;
        element.value().or(element.label()).map(str::to_string)
    })
    .unwrap_or_default()
}

fn type_into(id: &'static str, text: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| {
        window.click(id, cx);
        window.press("secondary-a", cx);
        window.press("backspace", cx);
        window.input(text, cx);
    });
}

/// Lets the post's threads and the app's looks at them run until `done`.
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

/// Waits until the status line with this prefix says `wanted`.
fn until_line(prefix: &'static str, wanted: &str, cx: &mut TestAppContext) {
    let started = Instant::now();
    loop {
        let last = text(line::id(prefix, line::TEXT), cx);
        if last == wanted {
            return;
        }
        assert!(
            started.elapsed() < crate::window::testing::REAL_WORK_WITHIN,
            "the line never said {wanted:?}; it says {last:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }
}

/// Makes every site take parts only this long.
fn sites_take(longest: Duration, cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(SiteLimits(Rc::new(move |listed| Limits {
            longest,
            ..listed.limits
        })));
    });
}

#[gpui_kit::test]
fn the_x_tile_sets_the_trim_to_what_x_takes_and_enables_post_to_x(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    sites_take(Duration::from_secs(2), cx);
    f.start(cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();
    assert_eq!(text(share::CUT, cx), "0:00.0 to 0:04.0 (4.0 s)");
    assert_eq!(text(POST, cx), CHOOSE_WHERE);
    // Nothing is chosen: the main button does nothing.
    click(POST, cx);
    assert!(f.world().opened.is_empty());

    click(site_id("x"), cx);

    // As long as X takes, ending at the video's end.
    assert_eq!(text(share::CUT, cx), "0:02.0 to 0:04.0 (2.0 s)");
    assert_eq!(text(POST, cx), "Post to X");
    click(POST, cx);
    until("opened X", cx, |_| !f.world().opened.is_empty());
}

#[gpui_kit::test]
fn a_cut_the_user_moved_keeps_its_end_when_x_is_chosen(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    sites_take(Duration::from_secs(2), cx);
    f.start(cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();
    let on_strip = |share: f32, cx: &mut TestAppContext| {
        in_window(cx, |window, _| {
            let strip = window.find(share::STRIP).bounds();
            gpui_kit::point(
                strip.origin.x + strip.size.width * share,
                strip.origin.y + strip.size.height / 2.,
            )
        })
    };
    let drag_handle = |id: &'static str, to: f32, cx: &mut TestAppContext| {
        let from = in_window(cx, |window, _| window.find(id).bounds().center());
        let to = on_strip(to, cx);
        in_window(cx, |window, cx| window.drag(from, to, cx));
    };
    drag_handle(share::END_HANDLE, 0.75, cx);
    assert_eq!(text(share::CUT, cx), "0:00.0 to 0:03.0 (3.0 s)");

    click(site_id("x"), cx);
    assert_eq!(text(share::CUT, cx), "0:01.0 to 0:03.0 (2.0 s)");

    // With X chosen a handle cannot make the part longer than X takes:
    // the other handle follows.
    drag_handle(share::START_HANDLE, 0.125, cx);
    assert_eq!(text(share::CUT, cx), "0:00.5 to 0:02.5 (2.0 s)");
}

#[gpui_kit::test]
fn the_caption_box_is_filled_with_the_games_hashtag_and_the_saved_ones(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Elden Ring/a.mp4", 2);
    f.start(cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();
    assert!(!is_shown(CAPTION, cx), "no site is chosen yet");

    click(site_id("x"), cx);

    assert_eq!(text(CAPTION, cx), "#EldenRing #gaming");
}

#[gpui_kit::test]
fn the_hashtags_of_the_last_post_fill_the_next_caption(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let other = f.put_video("Hollow Mole/b.mp4", 2);
    f.share_to_x(&video, cx);
    type_into(CAPTION, "what a round #Deadlock #clips #fps", cx);
    // A space in the caption box is a space, not play and pause.
    in_window(cx, |window, cx| {
        window.press("space", cx);
        window.input("gg", cx);
    });
    assert_eq!(text(CAPTION, cx), "what a round #Deadlock #clips #fps gg");
    assert!(text(share::PREVIEW_STATE, cx).starts_with("Paused"));

    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);
    f.world().sent = Some(LINK.into());
    until_line(IN_PANEL, POSTED, cx);

    assert_eq!(f.remembered().hashtags, "#clips #fps");
    cx.update(|cx| share::open(other, cx));
    cx.run_until_parked();
    click(site_id("x"), cx);
    assert_eq!(text(CAPTION, cx), "#HollowMole #clips #fps");
}

#[gpui_kit::test]
fn the_app_attaches_the_video_the_user_posts_and_only_xs_notice_counts(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);
    type_into(CAPTION, "gg wp #Deadlock", cx);

    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);

    {
        let world = f.world();
        // X's own composer, with the caption in the address.
        assert_eq!(
            world.went_to,
            ["https://x.com/intent/tweet?text=gg%20wp%20%23Deadlock"]
        );
        // A video X plays as it is is not copied.
        assert_eq!(world.attached, std::slice::from_ref(&video));
        // The window was opened out of sight, and came up for the final
        // button only.
        assert_eq!(world.opened, [(None, Placement::OffScreen)]);
        assert_eq!(world.placed, [Placement::OnScreen]);
    }
    // The app waits for the user for as long as it takes; nothing is
    // posted until X says so.
    for _ in 0..20 {
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(text(line::id(IN_PANEL, line::TEXT), cx), PRESS_POST);
    assert!(!is_shown(line::id(IN_PANEL, line::OPEN), cx));

    // The user presses Post, and X shows its notice.
    f.world().sent = Some(LINK.into());
    until_line(IN_PANEL, POSTED, cx);

    // The post's link is offered: to open, and to copy.
    click(line::id(IN_PANEL, line::OPEN), cx);
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
    click(line::id(IN_PANEL, line::COPY_LINK), cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(LINK));

    // After the post the cache was emptied and the window went away.
    let world = f.world();
    assert_eq!(world.cache_emptied, 1);
    assert!(world.closed);
    drop(world);
    assert_eq!(f.remembered().accounts.get("x"), Some(&Kept::Connected));

    // The line is taken away with Close.
    click(line::id(IN_PANEL, line::CLOSE), cx);
    assert!(!is_shown(line::id(IN_PANEL, line::TEXT), cx));
}

#[gpui_kit::test]
fn the_copy_of_a_part_goes_into_the_apps_data_folder(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a match.mp4", 4);
    sites_take(Duration::from_secs(2), cx);
    f.share_to_x(&video, cx);

    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);

    let attached = f.world().attached.clone();
    assert_eq!(attached.len(), 1);
    let copy = &attached[0];
    assert_eq!(copy.parent(), Some(f.data().join("posting").as_path()));
    let name = copy.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("a match (0.02.0-0.04.0) "), "{name}");
    assert!(name.ends_with(" x.mp4"), "{name}");
    let facts = recorder_media::open(copy).unwrap().facts().clone();
    let length = facts.length.as_secs_f64();
    assert!((1.5..=2.6).contains(&length), "{length}");
    let picture = facts.picture.unwrap();
    assert_eq!(picture.codec, Codec::H264);
    // The recordings folder got no copy: this one is not the user's.
    assert!(!f.folder().join("Shared").exists());
}

#[gpui_kit::test]
fn a_video_x_does_not_play_is_made_into_h264_with_aac_first(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::Hevc));
    f.share_to_x(&video, cx);

    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);

    let attached = f.world().attached.clone();
    assert_ne!(attached, [video]);
    let facts = recorder_media::open(&attached[0]).unwrap().facts().clone();
    let picture = facts.picture.unwrap();
    assert_eq!(picture.codec, Codec::H264);
    assert_eq!((picture.width, picture.height), (320, 240));
    assert_eq!(facts.sound_tracks.len(), 1);
    assert_eq!(facts.sound_tracks[0].codec, Codec::Aac);
}

#[gpui_kit::test]
fn closing_the_panel_does_not_cancel_and_the_main_window_follows_the_post(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);
    click(POST, cx);

    click(share::CLOSE, cx);
    assert!(!is_shown(share::PANEL, cx));

    until_line(MAIN, PRESS_POST, cx);
    assert_eq!(f.world().attached, [video]);
    f.world().sent = Some(LINK.into());
    until_line(MAIN, POSTED, cx);
    assert!(is_shown(line::id(MAIN, line::OPEN), cx));
}

#[gpui_kit::test]
fn cancel_in_the_status_line_stops_the_post(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);
    click(POST, cx);
    click(share::CLOSE, cx);
    until_line(MAIN, PRESS_POST, cx);

    click(line::id(MAIN, line::CANCEL), cx);

    until_line(MAIN, "Posting to X was cancelled.", cx);
    assert!(f.world().closed, "X's window went away");
    // Too late: a notice now is nobody's.
    f.world().sent = Some(LINK.into());
    for _ in 0..10 {
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }
    assert_eq!(
        text(line::id(MAIN, line::TEXT), cx),
        "Posting to X was cancelled."
    );
}

#[gpui_kit::test]
fn closing_xs_window_stops_the_post(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);
    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);

    f.world().closed = true;

    until_line(IN_PANEL, "Posting to X was cancelled.", cx);
}

#[gpui_kit::test]
fn one_post_runs_at_a_time(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);
    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);

    click(POST, cx);
    for _ in 0..5 {
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }

    assert_eq!(f.world().opened.len(), 1);
    assert_eq!(f.world().attached.len(), 1);
}

#[gpui_kit::test]
fn a_required_step_that_times_out_hands_over_with_the_file_ready(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.world().ignores_the_video = true;
    // A step's twenty seconds pass in four looks at the page.
    f.x.hurry.store(5_000, Ordering::Relaxed);
    f.share_to_x(&video, cx);

    click(POST, cx);
    until_line(
        IN_PANEL,
        "X needs you to finish the post in its window. The video is ready to drag in.",
        cx,
    );

    // X's window is up for the user, and the file is at hand.
    assert!(f.on_screen());
    assert!(is_shown(line::id(IN_PANEL, line::SHOW_FILE), cx));
    // The line's handle drags the file out of the app, into X's window.
    let from = in_window(cx, |window, _| {
        window
            .find(line::id(IN_PANEL, line::DRAG))
            .bounds()
            .center()
    });
    let to = point(from.x + px(40.), from.y);
    in_window(cx, |window, cx| window.drag(from, to, cx));
    cx.run_until_parked();
    assert_eq!(*f.dragged.borrow(), std::slice::from_ref(&video));
    click(line::id(IN_PANEL, line::IN_MY_BROWSER), cx);
    assert_eq!(*f.clipboard.borrow(), [video]);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://x.com/compose/post")
    );

    // The user drags it in and posts: it still counts on X's notice.
    f.world().sent = Some(LINK.into());
    until_line(IN_PANEL, POSTED, cx);
}

#[gpui_kit::test]
fn a_post_handed_over_and_never_confirmed_is_not_counted(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.world().ignores_the_video = true;
    f.x.never_confirms = true;
    // The user's half hour passes in a few looks too.
    f.x.hurry.store(5 * 60_000, Ordering::Relaxed);
    f.share_to_x(&video, cx);

    click(POST, cx);

    until_line(
        IN_PANEL,
        "Not posted to X: X never said the post was sent.",
        cx,
    );
    // The window stays: the user may still be in it.
    assert!(!f.world().closed);
}

#[gpui_kit::test]
fn xs_window_comes_up_for_a_sign_in_and_the_post_starts_over_after_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.world().asks_to_sign_in = true;
    f.world().uploading = true;
    f.share_to_x(&video, cx);

    click(POST, cx);
    until_line(IN_PANEL, "X asks you to sign in.", cx);
    assert!(f.on_screen());
    assert!(f.world().attached.is_empty());

    // Signed in, the window goes away while X takes the video.
    f.world().signed_in = true;
    until_line(IN_PANEL, "Posting to X: upload", cx);
    assert!(!f.on_screen());
    assert_eq!(
        f.world().went_to.len(),
        2,
        "started over from the first step"
    );
    assert_eq!(f.world().attached, [video]);

    f.world().uploading = false;
    until_line(IN_PANEL, PRESS_POST, cx);
    assert_eq!(
        f.world().placed,
        [
            Placement::OnScreen,
            Placement::OffScreen,
            Placement::OnScreen
        ]
    );
}

#[gpui_kit::test]
fn xs_window_comes_up_for_a_captcha_and_goes_away_after_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.world().captcha = true;
    f.world().uploading = true;
    f.share_to_x(&video, cx);

    click(POST, cx);
    until_line(IN_PANEL, "X asks you to solve a captcha.", cx);
    assert!(f.on_screen());

    f.world().captcha = false;
    until_line(IN_PANEL, "Posting to X: upload", cx);
    assert!(!f.on_screen());

    f.world().uploading = false;
    until_line(IN_PANEL, PRESS_POST, cx);
    assert_eq!(
        f.world().placed,
        [
            Placement::OnScreen,
            Placement::OffScreen,
            Placement::OnScreen
        ]
    );
}

#[gpui_kit::test]
fn xs_window_never_comes_up_by_itself_while_a_game_is_running(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);
    f.game(true, cx);

    click(POST, cx);
    until_line(
        IN_PANEL,
        "The video is in X's window. Press Post there. Its window stays away while a game is \
         running.",
        cx,
    );
    assert!(!f.on_screen());
    assert!(f.world().placed.is_empty());

    // The game is closed: now the window comes.
    f.game(false, cx);
    until("showed X's window", cx, |_| f.on_screen());
    assert_eq!(text(line::id(IN_PANEL, line::TEXT), cx), PRESS_POST);
    assert!(!is_shown(line::id(IN_PANEL, line::SHOW), cx));
}

#[gpui_kit::test]
fn show_brings_xs_window_up_while_a_game_is_running(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);
    f.game(true, cx);
    click(POST, cx);
    click(share::CLOSE, cx);
    until("asked for the user", cx, |cx| {
        is_shown(line::id(MAIN, line::SHOW), cx)
    });
    assert!(!f.on_screen());

    click(line::id(MAIN, line::SHOW), cx);

    assert!(f.on_screen());
    until_line(MAIN, PRESS_POST, cx);
    assert!(f.on_screen(), "it stays up");
}

#[gpui_kit::test]
fn copies_made_for_posting_are_deleted_after_three_days(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let copies = f.data().join("posting");
    fs::create_dir_all(&copies).unwrap();
    let day = Duration::from_secs(24 * 60 * 60);
    let put = |name: &str, age: Duration| {
        let path = copies.join(name);
        fs::write(&path, "video").unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
        path
    };
    let old = put("old x.mp4", day * 4);
    let recent = put("recent x.mp4", day * 2);

    // At start.
    f.share_to_x(&video, cx);
    assert!(!old.exists());
    assert!(recent.exists());

    // And when a post ends.
    let old = put("older x.mp4", day * 4);
    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);
    f.world().sent = Some(LINK.into());
    until_line(IN_PANEL, POSTED, cx);
    assert!(!old.exists());
    assert!(recent.exists());
}

#[gpui_kit::test]
fn the_accounts_page_signs_in_to_x_and_the_window_closes_itself(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.start(cx);
    open_page(accounts::PAGE, cx);
    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");
    assert_eq!(text(accounts::button_id("x"), cx), "Sign in");

    click(accounts::button_id("x"), cx);

    // X's own sign-in page, in its window, in front of the user.
    assert_eq!(
        f.world().opened,
        [(
            Some("https://x.com/i/flow/login".to_string()),
            Placement::OnScreen
        )]
    );
    assert_eq!(text(accounts::state_id("x"), cx), "Checking…");
    assert!(!f.world().closed);

    // The user signs in on X's page: its session cookie appears.
    f.world().signed_in = true;
    until("connected", cx, |cx| {
        text(accounts::state_id("x"), cx) == "Connected"
    });

    assert!(f.world().closed, "the sign-in window closed itself");
    assert_eq!(text(accounts::button_id("x"), cx), "Sign out");
    // What is kept of the sign-in is one word.
    let saved = fs::read_to_string(f.data().join(REMEMBERED_FILE)).unwrap();
    let words: Vec<&str> = saved
        .split(|c: char| !(c.is_alphanumeric() || c == '#'))
        .filter(|word| !word.is_empty())
        .collect();
    assert_eq!(words, ["hashtags", "#gaming", "accounts", "x", "Connected"]);
}

#[gpui_kit::test]
fn a_sign_in_window_closed_by_hand_leaves_x_not_connected(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.start(cx);
    open_page(accounts::PAGE, cx);
    click(accounts::button_id("x"), cx);
    assert_eq!(text(accounts::state_id("x"), cx), "Checking…");

    f.world().closed = true;

    until("gave up", cx, |cx| {
        text(accounts::state_id("x"), cx) == "Not connected"
    });
    assert_eq!(text(accounts::button_id("x"), cx), "Sign in");
}

#[gpui_kit::test]
fn signing_out_deletes_xs_data_folder(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.start(cx);
    open_page(accounts::PAGE, cx);
    click(accounts::button_id("x"), cx);
    f.world().signed_in = true;
    until("connected", cx, |cx| {
        text(accounts::state_id("x"), cx) == "Connected"
    });
    let profile = f.data().join("sites").join("x");
    fs::write(profile.join("Cookies"), "the session").unwrap();
    let other = f.data().join("sites").join("tiktok");
    fs::create_dir_all(&other).unwrap();

    click(accounts::button_id("x"), cx);

    assert!(!profile.exists());
    assert!(other.exists(), "another site's sign-in is left alone");
    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");
    assert_eq!(text(accounts::button_id("x"), cx), "Sign in");
    assert!(f.remembered().accounts.is_empty());
}

#[gpui_kit::test]
fn sign_out_of_all_accounts_signs_out_of_x(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.start(cx);
    open_page(accounts::PAGE, cx);
    click(accounts::button_id("x"), cx);
    f.world().signed_in = true;
    until("connected", cx, |cx| {
        text(accounts::state_id("x"), cx) == "Connected"
    });

    click(accounts::SIGN_OUT_OF_ALL, cx);

    assert!(!f.data().join("sites").join("x").exists());
    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");
}

#[gpui_kit::test]
fn a_post_that_meets_xs_sign_in_page_says_so_on_the_accounts_page(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    // Connected, as far as the app remembers.
    let mut remembered = Remembered::default();
    remembered.accounts.insert("x".into(), Kept::Connected);
    remembered.save(&f.data().join(REMEMBERED_FILE)).unwrap();
    fs::create_dir_all(f.data().join("sites").join("x")).unwrap();
    f.world().asks_to_sign_in = true;
    f.share_to_x(&video, cx);

    click(POST, cx);
    until_line(IN_PANEL, "X asks you to sign in.", cx);
    click(share::CLOSE, cx);
    open_page(accounts::PAGE, cx);

    assert_eq!(text(accounts::state_id("x"), cx), "Needs signing in again");
    // Signed in again during the post, it is connected again.
    f.world().signed_in = true;
    until_line(MAIN, PRESS_POST, cx);
    assert_eq!(text(accounts::state_id("x"), cx), "Connected");
}

#[test]
fn xs_real_step_list_is_what_the_page_of_these_tests_answers() {
    // The page above knows X's composer by the same marks as X's step
    // list; a list that changed must change the page too.
    let post = recorder_core::site_browser::sites::Post {
        file: Path::new("a.mp4"),
        caption: "",
    };
    let steps = format!("{:?}", (x::X.steps)(&post));
    for mark in ["tweetTextarea", "attachments", "tweetButton", "toast"] {
        assert!(steps.contains(mark), "{mark}");
    }
}

#[gpui_kit::test]
fn the_accounts_page_is_reached_in_the_smallest_window(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.start(cx);
    let window = cx.windows()[0];
    let (width, height) = crate::window::LEAST_SIZE;
    cx.simulate_window_resize(
        window,
        gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)),
    );

    open_page(accounts::PAGE, cx);

    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");
}

// TikTok (#54).
mod tiktok;

// #55: Instagram. Its tile and its row come from its entry in the core's
// list of sites; the posting itself is the same code as X's.

#[gpui_kit::test]
fn instagram_has_a_tile_that_holds_the_cut_and_names_the_main_button(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    sites_take(Duration::from_secs(2), cx);
    f.start(cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();
    assert_eq!(text(site_id("instagram"), cx), "Instagram");

    click(site_id("instagram"), cx);

    assert_eq!(text(share::CUT, cx), "0:02.0 to 0:04.0 (2.0 s)");
    assert_eq!(text(POST, cx), "Post to Instagram");
    assert_eq!(
        text(crate::share::site::NOTE, cx),
        "The video is posted from Instagram's own page. There is nothing for you to press."
    );
}

#[gpui_kit::test]
fn the_accounts_page_signs_in_to_instagram_under_x(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.start(cx);
    open_page(accounts::PAGE, cx);
    assert_eq!(text(accounts::state_id("instagram"), cx), "Not connected");
    assert_eq!(text(accounts::button_id("instagram"), cx), "Sign in");
    let instagram = recorder_core::site_browser::sites::named("instagram").unwrap();
    assert_eq!(
        (instagram.address().as_str(), instagram.session_cookie),
        ("https://instagram.com/", "sessionid")
    );
    let top = |name: &str, cx: &mut TestAppContext| {
        let id = accounts::state_id(name);
        in_window(cx, |window, _| window.find(id).bounds().origin.y)
    };
    assert!(top("x", cx) < top("instagram", cx));

    click(accounts::button_id("instagram"), cx);

    assert_eq!(
        f.world().opened,
        [(
            Some("https://www.instagram.com/accounts/login/".to_string()),
            Placement::OnScreen
        )]
    );
    assert_eq!(text(accounts::state_id("instagram"), cx), "Checking…");

    // The user signs in on Instagram's page: its session cookie appears.
    f.world().signed_in = true;
    until("connected", cx, |cx| {
        text(accounts::state_id("instagram"), cx) == "Connected"
    });

    assert!(f.world().closed, "the sign-in window closed itself");
    assert_eq!(text(accounts::button_id("instagram"), cx), "Sign out");
    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");
    assert_eq!(
        f.remembered().accounts.get("instagram"),
        Some(&Kept::Connected)
    );
}

// #56: YouTube, with a page of its own.
mod youtube;

// #57: everywhere, with a page for each site.
mod everywhere;

/// The file last shown in its folder: GPUI's test platform cannot show
/// one and keeps no record of the call (#56).
pub(super) struct Revealed(pub PathBuf);

impl gpui_kit::Global for Revealed {}

// Vertical 9:16 (#67): the panel's choice and the copy it makes.
mod vertical;
