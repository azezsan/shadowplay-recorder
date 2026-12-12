//! Posting everywhere as a person uses it (#57): the Everywhere tile, one
//! caption and one cut, a row per site, and one Cancel for them all.
//!
//! X, TikTok and Instagram are pages of the test's own behind the
//! `Browser` seam, one window each. A page shows whatever a step looks
//! for, so each site's real step list runs to its last wait, and it shows
//! the site's own sign of success only when the test says the post went
//! through. A page can also show nothing at all, which is a site that
//! fails. No test reaches a site.

use std::collections::BTreeMap;

use recorder_core::site_browser::sites::{self as listed_sites, Post as SitePost};
use recorder_core::site_browser::steps::{Action as StepAction, Sign};

use super::*;
use crate::share::site::{EVERYWHERE, NOTE};

const X_LINK: &str = "https://x.com/somebody/status/42";

/// One site's window and page, as the test sees them.
#[derive(Default)]
struct Window_ {
    /// Where the window was put each time it was asked for, with how many
    /// finished copies the app's data folder held at that moment.
    opened: Vec<(Placement, usize)>,
    placed: Vec<Placement>,
    closed: bool,
    went_to: Vec<String>,
    attached: Vec<PathBuf>,
    typed: Vec<String>,
    /// The page shows nothing a step looks for.
    blank: bool,
    /// The post went through, with the link the site shows for it.
    posted: Option<Option<String>>,
    cache_emptied: u32,
}

/// The test's browser: a window for each site.
#[derive(Clone)]
struct Sites {
    windows: Arc<Mutex<BTreeMap<String, Window_>>>,
    data: PathBuf,
}

/// One site's window, as posting holds it.
#[derive(Clone)]
struct One {
    sites: Sites,
    name: String,
    /// The elements that are the site's own sign of success.
    success: Vec<String>,
}

impl Sites {
    /// Starts the app with these pages in place of the site windows.
    fn start(f: &mut Fixture, cx: &mut TestAppContext) -> Self {
        f.start(cx);
        let sites = Self {
            windows: Arc::default(),
            data: f.data(),
        };
        let browser = sites.clone();
        cx.update(|cx| cx.set_global(InUse(Rc::new(browser))));
        sites
    }

    fn window<R>(&self, name: &str, read: impl FnOnce(&mut Window_) -> R) -> R {
        read(
            self.windows
                .lock()
                .unwrap()
                .entry(name.to_string())
                .or_default(),
        )
    }

    /// The finished copies in the app's data folder.
    fn copies(&self) -> Vec<PathBuf> {
        let mut copies: Vec<PathBuf> = fs::read_dir(self.data.join("posting"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "mp4"))
            .collect();
        copies.sort();
        copies
    }

    fn attached(&self, name: &str) -> Vec<PathBuf> {
        self.window(name, |window| window.attached.clone())
    }

    fn on_screen(&self, name: &str) -> bool {
        self.window(name, |window| {
            let opened = window.opened.last().map(|(placement, _)| *placement);
            window.placed.last().copied().or(opened) == Some(Placement::OnScreen)
        })
    }

    /// The site says the post went through.
    fn posts(&self, name: &str, link: Option<&str>) {
        self.window(name, |window| {
            window.posted = Some(link.map(str::to_string));
        });
    }
}

impl Browser for Sites {
    fn open(
        &self,
        site: &Site,
        _: Option<&str>,
        placement: Placement,
        cx: &mut App,
    ) -> Arc<dyn Hold> {
        fs::create_dir_all(self.profile_folder(site, cx).unwrap()).unwrap();
        let copies = self.copies().len();
        self.window(&site.name, |window| {
            window.opened.push((placement, copies));
            window.placed.clear();
            window.closed = false;
        });
        let listed = listed_sites::named(&site.name).expect("a listed site");
        let post = SitePost {
            file: Path::new("a.mp4"),
            caption: "",
        };
        let success = (listed.steps)(&post)
            .into_iter()
            .filter_map(|step| match step.action {
                StepAction::WaitForSuccess(signs) => Some(signs),
                _ => None,
            })
            .flatten()
            .filter_map(|sign| match sign {
                Sign::Element(target) => Some(target.css),
                _ => None,
            })
            .collect();
        Arc::new(One {
            sites: self.clone(),
            name: site.name.to_string(),
            success,
        })
    }

    fn close(&self, site: &Site, _: &mut App) {
        self.window(&site.name, |window| window.closed = true);
    }

    fn profile_folder(&self, site: &Site, _: &App) -> Option<PathBuf> {
        Some(site.profile_folder(&self.data))
    }
}

impl One {
    fn window<R>(&self, read: impl FnOnce(&mut Window_) -> R) -> R {
        self.sites.window(&self.name, read)
    }
}

impl Hold for One {
    fn page(&self) -> Box<dyn Page + Send> {
        Box::new(self.clone())
    }

    fn place(&self, placement: Placement) {
        self.window(|window| window.placed.push(placement));
    }

    fn closed(&self) -> bool {
        self.window(|window| window.closed)
    }

    fn has_cookie(&self, _: &str, _: &str) -> Result<bool, String> {
        Ok(true)
    }

    fn clear_cache(&self) -> Result<(), String> {
        self.window(|window| window.cache_emptied += 1);
        Ok(())
    }
}

impl Page for One {
    fn go_to(&mut self, address: &str) -> Result<(), PageError> {
        self.window(|window| window.went_to.push(address.to_string()));
        Ok(())
    }

    fn look(&mut self) -> Result<Look, PageError> {
        Ok(Look {
            address: self.window(|window| window.went_to.last().cloned().unwrap_or_default()),
            ..Look::default()
        })
    }

    fn find(&mut self, target: &Target) -> Result<Option<Found>, PageError> {
        let is_success = self.success.contains(&target.css);
        Ok(self.window(|window| {
            let found = |link: Option<String>| Found {
                x: 10.,
                y: 10.,
                link,
            };
            if window.blank {
                None
            } else if is_success {
                window.posted.clone().map(found)
            } else {
                Some(found(None))
            }
        }))
    }

    fn has_text(&mut self, _: &str) -> Result<bool, PageError> {
        Ok(self.window(|window| !window.blank && window.posted.is_some()))
    }

    fn attach(&mut self, _: &Target, file: &Path) -> Result<bool, PageError> {
        Ok(self.window(|window| {
            if window.blank {
                return false;
            }
            window.attached.push(file.to_path_buf());
            true
        }))
    }

    fn click(&mut self, _: f64, _: f64) -> Result<(), PageError> {
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), PageError> {
        self.window(|window| window.typed.push(text.to_string()));
        Ok(())
    }

    fn leave_field(&mut self) -> Result<(), PageError> {
        Ok(())
    }
}

/// What the row of the site called `name` says.
fn row(prefix: &'static str, name: &str, cx: &mut TestAppContext) -> String {
    text(line::row_id(prefix, name, line::ROW_STATE), cx)
}

/// The label of the action the row of `name` offers, or nothing.
fn offered(prefix: &'static str, name: &str, cx: &mut TestAppContext) -> String {
    text(line::row_id(prefix, name, line::ROW_ACTION), cx)
}

fn until_row(prefix: &'static str, name: &str, wanted: &str, cx: &mut TestAppContext) {
    let started = Instant::now();
    loop {
        let last = row(prefix, name, cx);
        if last == wanted {
            return;
        }
        assert!(
            started.elapsed() < crate::window::testing::REAL_WORK_WITHIN,
            "{name}'s row never said {wanted:?}; it says {last:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }
}

/// Opens the share panel on `video` and chooses Everywhere.
fn share_everywhere(video: &Path, cx: &mut TestAppContext) {
    // #67: every site posts the video in its own shape here, as a user
    // who turned 9:16 off for TikTok and Instagram would have it.
    cx.update(|cx| {
        let posting = crate::posting::posting(cx);
        for listed in recorder_core::posting::everywhere::sites() {
            posting.update(cx, |posting, cx| posting.set_vertical(listed, None, cx));
        }
    });
    cx.update(|cx| share::open(video.to_path_buf(), cx));
    cx.run_until_parked();
    click(EVERYWHERE, cx);
}

/// Waits until every site's step list is at its last wait: X for the
/// user's press of Post, the others for the site's word.
fn until_all_are_at_their_last_step(prefix: &'static str, cx: &mut TestAppContext) {
    until_row(prefix, "x", "Needs you", cx);
    until_row(prefix, "tiktok", "posted", cx);
    until_row(prefix, "instagram", "shared", cx);
}

#[gpui_kit::test]
fn the_everywhere_tile_takes_one_caption_and_a_part_every_site_takes(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    // X is the strictest of the three. YouTube is not one of them.
    cx.update(|cx| {
        cx.set_global(SiteLimits(Rc::new(|listed| Limits {
            longest: Duration::from_secs(match listed.name {
                "x" => 2,
                "youtube" => 1,
                _ => 3,
            }),
            ..listed.limits
        })));
    });
    let sites = Sites::start(&mut f, cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();
    assert_eq!(text(EVERYWHERE, cx), "Everywhere");

    click(EVERYWHERE, cx);

    assert_eq!(text(share::CUT, cx), "0:02.0 to 0:04.0 (2.0 s)");
    assert_eq!(text(POST, cx), "Post everywhere");
    assert_eq!(text(CAPTION, cx), "#Deadlock #gaming");
    assert_eq!(
        text(NOTE, cx),
        "One video goes to X, TikTok and Instagram. You press Post on X; the rest is posted \
         for you."
    );
    // A site's own tile takes the choice back.
    click(site_id("instagram"), cx);
    assert_eq!(text(POST, cx), "Post to Instagram");
    assert_eq!(text(share::CUT, cx), "0:01.0 to 0:04.0 (3.0 s)");
    assert!(sites.windows.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn one_video_with_one_caption_is_posted_to_all_three_with_a_row_each(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let sites = Sites::start(&mut f, cx);
    share_everywhere(&video, cx);
    type_into(CAPTION, "gg wp #Deadlock #clips", cx);

    click(POST, cx);
    until_all_are_at_their_last_step(IN_PANEL, cx);

    assert_eq!(
        text(line::id(IN_PANEL, line::TEXT), cx),
        "Posting everywhere: 0 of 3 posted. One site needs you."
    );
    // The video every site plays is not copied, and YouTube gets nothing.
    for name in ["x", "tiktok", "instagram"] {
        assert_eq!(sites.attached(name), std::slice::from_ref(&video), "{name}");
    }
    assert!(sites.copies().is_empty());
    assert!(!sites.windows.lock().unwrap().contains_key("youtube"));
    // The one caption, as each site takes it.
    assert_eq!(
        sites.window("x", |window| window.went_to.clone()),
        ["https://x.com/intent/tweet?text=gg%20wp%20%23Deadlock%20%23clips"]
    );
    for name in ["tiktok", "instagram"] {
        let typed = sites.window(name, |window| window.typed.clone());
        assert_eq!(typed, ["gg wp #Deadlock #clips"], "{name}");
    }
    // Only X's window is in front of the user: Post is theirs to press.
    assert!(sites.on_screen("x"));
    assert!(!sites.on_screen("tiktok"));
    assert!(!sites.on_screen("instagram"));
    assert_eq!(offered(IN_PANEL, "x", cx), "Show");
    assert_eq!(
        text(line::row_id(IN_PANEL, "x", line::ROW_DETAIL), cx),
        "The video is in X's window. Press Post there."
    );
    assert_eq!(offered(IN_PANEL, "tiktok", cx), "");
    // Another post waits for this one.
    click(POST, cx);
    assert_eq!(sites.attached("x").len(), 1);

    // Closing the panel stops nothing: the main window has the rows too.
    click(share::CLOSE, cx);
    sites.posts("tiktok", None);
    until_row(MAIN, "tiktok", "Posted", cx);
    assert_eq!(row(MAIN, "x", cx), "Needs you");
    assert_eq!(row(MAIN, "instagram", cx), "shared");
    assert_eq!(
        text(line::id(MAIN, line::TEXT), cx),
        "Posting everywhere: 1 of 3 posted. One site needs you."
    );

    sites.posts("x", Some(X_LINK));
    sites.posts("instagram", None);
    until_row(MAIN, "x", "Posted", cx);
    until_row(MAIN, "instagram", "Posted", cx);

    assert_eq!(text(line::id(MAIN, line::TEXT), cx), "Posted everywhere.");
    assert_eq!(offered(MAIN, "x", cx), "Open");
    assert_eq!(offered(MAIN, "instagram", cx), "");
    for name in ["x", "tiktok", "instagram"] {
        assert!(sites.window(name, |window| window.closed), "{name}");
        assert_eq!(f.remembered().accounts.get(name), Some(&Kept::Connected));
    }
    assert_eq!(f.remembered().hashtags, "#clips");
    // Close takes the rows off the line.
    click(line::id(MAIN, line::CLOSE), cx);
    assert!(!is_shown(line::row_id(MAIN, "x", line::ROW_STATE), cx));
}

#[gpui_kit::test]
fn one_file_is_made_for_each_picture_size_and_a_site_starts_when_its_file_is_there(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    // No site plays HEVC, and X takes a smaller picture than the others:
    // a file for X, and one that TikTok and Instagram share.
    let video = f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::Hevc));
    cx.update(|cx| {
        cx.set_global(SiteLimits(Rc::new(|listed| Limits {
            short_side: if listed.name == "x" { 120 } else { 240 },
            ..listed.limits
        })));
    });
    let sites = Sites::start(&mut f, cx);
    share_everywhere(&video, cx);

    click(POST, cx);

    // The files are made in turn, X's first. How far it has got depends on
    // the machine.
    let x = row(IN_PANEL, "x", cx);
    assert!(x.starts_with("Preparing "), "{x}");
    assert_eq!(row(IN_PANEL, "tiktok", cx), "Waiting");
    assert_eq!(row(IN_PANEL, "instagram", cx), "Waiting");
    until_all_are_at_their_last_step(IN_PANEL, cx);

    let copies = sites.copies();
    assert_eq!(copies.len(), 2, "{copies:?}");
    let for_x = sites.attached("x");
    let for_the_rest = sites.attached("tiktok");
    assert_eq!(for_x.len(), 1);
    assert_eq!(for_the_rest.len(), 1);
    assert_ne!(for_x, for_the_rest);
    assert_eq!(sites.attached("instagram"), for_the_rest);
    let picture = |file: &Path| {
        let picture = recorder_media::open(file).unwrap().facts().picture.clone();
        let picture = picture.unwrap();
        assert_eq!(picture.codec, Codec::H264);
        (picture.width, picture.height)
    };
    assert_eq!(picture(&for_x[0]), (160, 120));
    assert_eq!(picture(&for_the_rest[0]), (320, 240));
    let name = |file: &Path| file.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name(&for_x[0]).ends_with(" everywhere 120.mp4"));
    assert!(name(&for_the_rest[0]).ends_with(" everywhere 240.mp4"));
    // X was started with its own file there and the other still to make;
    // the others when theirs was.
    let copies_at_start = |name: &str| sites.window(name, |window| window.opened[0].1);
    assert_eq!(copies_at_start("x"), 1);
    assert_eq!(copies_at_start("tiktok"), 2);
    assert_eq!(copies_at_start("instagram"), 2);
}

#[gpui_kit::test]
fn a_site_that_fails_does_not_stop_the_others_and_is_tried_again_alone(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let sites = Sites::start(&mut f, cx);
    sites.window("instagram", |window| window.blank = true);
    share_everywhere(&video, cx);

    click(POST, cx);
    until_row(IN_PANEL, "x", "Needs you", cx);
    until_row(IN_PANEL, "tiktok", "posted", cx);
    sites.posts("x", Some(X_LINK));
    sites.posts("tiktok", None);
    until_row(IN_PANEL, "x", "Posted", cx);
    until_row(IN_PANEL, "tiktok", "Posted", cx);

    // Instagram's page never shows Create: the step runs out of time and
    // the post is handed over.
    f.x.hurry.store(1000, Ordering::Relaxed);
    until_row(IN_PANEL, "instagram", "Needs you", cx);
    f.x.hurry.store(0, Ordering::Relaxed);
    assert_eq!(offered(IN_PANEL, "instagram", cx), "Finish");
    assert!(sites.on_screen("instagram"));
    assert_eq!(
        text(line::id(IN_PANEL, line::TEXT), cx),
        "Posting everywhere: 2 of 3 posted. One site needs you."
    );
    // Finish brings its window up and shows the file to drag in.
    click(line::row_id(IN_PANEL, "instagram", line::ROW_ACTION), cx);
    assert_eq!(
        sites.window("instagram", |window| window.placed.clone()),
        [Placement::OnScreen, Placement::OnScreen]
    );
    assert_eq!(cx.update(|cx| cx.global::<Revealed>().0.clone()), video);

    // Nobody finishes it there.
    f.x.hurry.store(600_000, Ordering::Relaxed);
    until_row(IN_PANEL, "instagram", "Not posted", cx);
    f.x.hurry.store(0, Ordering::Relaxed);
    assert_eq!(
        text(line::id(IN_PANEL, line::TEXT), cx),
        "Posted to 2 of 3 sites."
    );
    assert_eq!(
        text(line::row_id(IN_PANEL, "instagram", line::ROW_DETAIL), cx),
        "Not posted to Instagram: Instagram never said the post was sent."
    );
    assert_eq!(offered(IN_PANEL, "instagram", cx), "Try again");
    assert_eq!(row(IN_PANEL, "x", cx), "Posted");

    // Try again posts to Instagram alone.
    sites.window("instagram", |window| window.blank = false);
    click(line::row_id(IN_PANEL, "instagram", line::ROW_ACTION), cx);
    until_row(IN_PANEL, "instagram", "shared", cx);
    assert_eq!(
        text(line::id(IN_PANEL, line::TEXT), cx),
        "Posting everywhere: 2 of 3 posted."
    );
    sites.posts("instagram", None);
    until_row(IN_PANEL, "instagram", "Posted", cx);

    assert_eq!(
        text(line::id(IN_PANEL, line::TEXT), cx),
        "Posted everywhere."
    );
    assert_eq!(sites.attached("instagram"), [video]);
    assert_eq!(sites.attached("x").len(), 1);
    assert_eq!(sites.attached("tiktok").len(), 1);
}

#[gpui_kit::test]
fn one_cancel_stops_every_site(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let sites = Sites::start(&mut f, cx);
    share_everywhere(&video, cx);
    click(POST, cx);
    until_all_are_at_their_last_step(IN_PANEL, cx);
    // TikTok is through before Cancel: that post stays.
    sites.posts("tiktok", None);
    until_row(IN_PANEL, "tiktok", "Posted", cx);

    click(line::id(IN_PANEL, line::CANCEL), cx);

    until_row(IN_PANEL, "x", "Cancelled", cx);
    until_row(IN_PANEL, "instagram", "Cancelled", cx);
    assert_eq!(row(IN_PANEL, "tiktok", cx), "Posted");
    assert_eq!(
        text(line::id(IN_PANEL, line::TEXT), cx),
        "Posted to 1 of 3 sites."
    );
    for name in ["x", "tiktok", "instagram"] {
        assert!(sites.window(name, |window| window.closed), "{name}");
        assert_eq!(offered(IN_PANEL, name, cx), "", "{name}");
    }
    assert!(is_shown(line::id(IN_PANEL, line::CLOSE), cx));
}

#[gpui_kit::test]
fn cancel_while_the_files_are_made_stops_the_sites_that_wait_too(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put("Deadlock/a.mp4", &TestVideo::new(TestCodec::Hevc));
    cx.update(|cx| {
        cx.set_global(SiteLimits(Rc::new(|listed| Limits {
            short_side: if listed.name == "x" { 120 } else { 240 },
            ..listed.limits
        })));
    });
    let sites = Sites::start(&mut f, cx);
    share_everywhere(&video, cx);
    click(POST, cx);
    assert_eq!(row(IN_PANEL, "tiktok", cx), "Waiting");

    click(line::id(IN_PANEL, line::CANCEL), cx);

    for name in ["x", "tiktok", "instagram"] {
        until_row(IN_PANEL, name, "Cancelled", cx);
        assert!(sites.attached(name).is_empty(), "{name}");
    }
    assert_eq!(
        text(line::id(IN_PANEL, line::TEXT), cx),
        "Posting everywhere was cancelled."
    );
}

#[gpui_kit::test]
fn show_brings_one_sites_window_up_while_a_game_is_running(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let sites = Sites::start(&mut f, cx);
    f.game(true, cx);
    share_everywhere(&video, cx);
    click(POST, cx);
    until_all_are_at_their_last_step(IN_PANEL, cx);
    assert!(!sites.on_screen("x"), "a game is running");
    assert_eq!(
        text(line::row_id(IN_PANEL, "x", line::ROW_DETAIL), cx),
        "The video is in X's window. Press Post there. Its window stays away while a game is \
         running."
    );

    click(line::row_id(IN_PANEL, "x", line::ROW_ACTION), cx);

    assert!(sites.on_screen("x"));
    assert!(!sites.on_screen("tiktok"));
}
