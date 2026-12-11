//! Posting to YouTube as a person uses it (#56): its tile, its row on the
//! accounts page, the post the user finishes in YouTube's window, and
//! Google's refusal to sign in inside the app.
//!
//! YouTube is a page of the test's own behind the `Browser` seam. It
//! answers the driver as Studio's upload dialog would, and stands for
//! Google's sign-in too; the test plays the user.

use super::*;
use recorder_core::site_browser::sites::youtube;

const UPLOAD: &str = "https://www.youtube.com/upload";
const STUDIO: &str = "https://studio.youtube.com/channel/UC0/videos/upload?d=ud";
const GOOGLE: &str = "https://accounts.google.com/v3/signin/identifier?service=youtube";
const REFUSAL: &str = "https://accounts.google.com/v3/signin/rejected?rrk=46";
const LINK: &str = "https://youtu.be/abc123";
const PUBLISH: &str = "The video is in YouTube's window. Choose the audience and the visibility \
                       and press Publish there.";
const REFUSED: &str = "Google does not let you sign in to YouTube inside this app. YouTube is \
                       open in your browser, and the video is on the clipboard and shown in its \
                       folder.";

/// YouTube and Google's sign-in, as far as the app can tell.
#[derive(Default)]
struct Tube {
    opened: Vec<(Option<String>, Placement)>,
    placed: Vec<Placement>,
    closed: bool,
    /// YouTube's session cookie is in the profile.
    signed_in: bool,
    /// Google shows its refusal in place of its sign-in.
    refuses: bool,
    address: String,
    went_to: Vec<String>,
    attached: Vec<PathBuf>,
    /// The title's box was clicked and this typed into it.
    typed: Vec<String>,
    clicks: u32,
    /// The link in Studio's dialog, once the user published.
    published: Option<String>,
    data: PathBuf,
}

#[derive(Clone)]
struct FakeTube {
    world: Arc<Mutex<Tube>>,
    hurry: Arc<AtomicU64>,
}

impl FakeTube {
    fn world(&self) -> std::sync::MutexGuard<'_, Tube> {
        self.world.lock().unwrap()
    }
}

impl Tube {
    /// YouTube's pages are for the signed in: everyone else gets Google.
    fn land_on(&mut self, address: &str) {
        self.address = if !self.signed_in {
            GOOGLE.to_string()
        } else if address == UPLOAD {
            STUDIO.to_string()
        } else {
            address.to_string()
        };
    }

    fn uploading(&self) -> bool {
        self.address == STUDIO
    }
}

impl Browser for FakeTube {
    fn open(
        &self,
        site: &Site,
        address: Option<&str>,
        placement: Placement,
        cx: &mut App,
    ) -> Arc<dyn Hold> {
        assert_eq!(site.name, "youtube");
        fs::create_dir_all(self.profile_folder(site, cx).unwrap()).unwrap();
        let mut world = self.world();
        world.opened.push((address.map(str::to_string), placement));
        world.closed = false;
        if let Some(address) = address {
            world.land_on(address);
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

impl Hold for FakeTube {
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
        assert_eq!((address, name), ("https://youtube.com/", "LOGIN_INFO"));
        Ok(self.world().signed_in)
    }

    fn clear_cache(&self) -> Result<(), String> {
        Ok(())
    }
}

impl Page for FakeTube {
    fn go_to(&mut self, address: &str) -> Result<(), PageError> {
        let mut world = self.world();
        world.went_to.push(address.to_string());
        world.land_on(address);
        Ok(())
    }

    fn look(&mut self) -> Result<Look, PageError> {
        let mut world = self.world();
        if world.address.starts_with("https://accounts.google.com/") {
            if world.signed_in {
                world.address = STUDIO.to_string();
            } else if world.refuses {
                world.address = REFUSAL.to_string();
            }
        }
        Ok(Look {
            address: world.address.clone(),
            password_field: false,
            captcha_height: 0.,
        })
    }

    fn find(&mut self, target: &Target) -> Result<Option<Found>, PageError> {
        let world = self.world();
        let found = |link: Option<String>| Found {
            x: 10.,
            y: 10.,
            link,
        };
        Ok(if target.css.contains("ytcp-video-share-dialog") {
            // The user's half hour is real again.
            self.hurry.store(0, Ordering::Relaxed);
            world.published.clone().map(|link| found(Some(link)))
        } else if target.css.contains("title-textarea") {
            (world.uploading() && !world.attached.is_empty()).then(|| found(None))
        } else if target.css.contains("ytcp-uploads-file-picker") {
            (world.uploading() && world.attached.is_empty()).then(|| found(None))
        } else {
            None
        })
    }

    fn has_text(&mut self, _: &str) -> Result<bool, PageError> {
        Ok(false)
    }

    fn attach(&mut self, _: &Target, file: &Path) -> Result<bool, PageError> {
        let mut world = self.world();
        if !world.uploading() {
            return Ok(false);
        }
        world.attached.push(file.to_path_buf());
        Ok(true)
    }

    fn click(&mut self, _: f64, _: f64) -> Result<(), PageError> {
        self.world().clicks += 1;
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), PageError> {
        self.world().typed.push(text.to_string());
        Ok(())
    }

    fn leave_field(&mut self) -> Result<(), PageError> {
        panic!("the app left a field in YouTube's page");
    }
}

/// The app of `f`, started, with YouTube as a page of the test's own.
fn start(f: &mut Fixture, signed_in: bool, cx: &mut TestAppContext) -> FakeTube {
    let tube = FakeTube {
        world: Arc::new(Mutex::new(Tube {
            signed_in,
            data: f.data(),
            ..Tube::default()
        })),
        hurry: f.x.hurry.clone(),
    };
    f.start(cx);
    let browser = tube.clone();
    cx.update(|cx| cx.set_global(InUse(Rc::new(browser))));
    tube
}

/// Starts the app, opens the share panel on `video` and chooses YouTube.
fn share_to_youtube(
    f: &mut Fixture,
    video: &Path,
    signed_in: bool,
    cx: &mut TestAppContext,
) -> FakeTube {
    let tube = start(f, signed_in, cx);
    cx.update(|cx| share::open(video.to_path_buf(), cx));
    cx.run_until_parked();
    click(site_id("youtube"), cx);
    tube
}

/// The file last shown in its folder.
fn revealed(cx: &mut TestAppContext) -> Option<PathBuf> {
    cx.update(|cx| cx.try_global::<Revealed>().map(|shown| shown.0.clone()))
}

#[gpui_kit::test]
fn the_youtube_tile_is_offered_for_a_video_and_says_what_the_user_does(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    start(&mut f, true, cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();
    assert_eq!(text(site_id("youtube"), cx), "YouTube");

    click(site_id("youtube"), cx);

    // Fifteen minutes is what YouTube takes: four seconds stay as they are.
    assert_eq!(text(share::CUT, cx), "0:00.0 to 0:04.0 (4.0 s)");
    assert_eq!(text(POST, cx), "Post to YouTube");
    assert_eq!(
        text(crate::share::site::NOTE, cx),
        "The video is put in YouTube's own page with its title. You choose the audience and \
         the visibility and press Publish there."
    );
    // X says its own.
    click(site_id("x"), cx);
    assert_eq!(
        text(crate::share::site::NOTE, cx),
        "The video is put in X's own page. You press Post there."
    );
}

#[gpui_kit::test]
fn a_part_longer_than_youtube_takes_is_cut_to_its_fifteen_minutes(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    // As if YouTube took two seconds, and X one: each tile holds the cut
    // to its own site's limit.
    cx.update(|cx| {
        cx.set_global(SiteLimits(Rc::new(|listed| Limits {
            longest: Duration::from_secs(if listed.name == "youtube" { 2 } else { 1 }),
            ..listed.limits
        })));
    });
    share_to_youtube(&mut f, &video, true, cx);
    assert_eq!(text(share::CUT, cx), "0:02.0 to 0:04.0 (2.0 s)");
    assert_eq!(youtube::LIMITS.longest, Duration::from_secs(15 * 60));
}

#[gpui_kit::test]
fn the_app_attaches_the_video_and_writes_the_title_and_the_user_publishes(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let tube = share_to_youtube(&mut f, &video, true, cx);
    type_into(CAPTION, &format!("what a <round> {}", "x".repeat(120)), cx);

    click(POST, cx);
    until_line(IN_PANEL, PUBLISH, cx);

    {
        let world = tube.world();
        assert_eq!(world.went_to, [UPLOAD]);
        assert_eq!(world.attached, std::slice::from_ref(&video));
        // The title is the caption, without what YouTube refuses and no
        // longer than it takes. Its box was clicked once, to type in it.
        assert_eq!(world.typed, [format!("what a round {}", "x".repeat(87))]);
        assert_eq!(world.clicks, 1);
        // Out of sight until the user's part.
        assert_eq!(world.opened, [(None, Placement::OffScreen)]);
        assert_eq!(world.placed, [Placement::OnScreen]);
    }
    // Nothing is posted until Studio says so.
    for _ in 0..20 {
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(text(line::id(IN_PANEL, line::TEXT), cx), PUBLISH);
    assert!(!is_shown(line::id(IN_PANEL, line::OPEN), cx));

    // The user sets the audience and the visibility and presses Publish.
    tube.world().published = Some(LINK.into());
    until_line(IN_PANEL, "Posted to YouTube.", cx);

    click(line::id(IN_PANEL, line::OPEN), cx);
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
    click(line::id(IN_PANEL, line::COPY_LINK), cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(LINK));
    assert!(tube.world().closed);
    assert_eq!(
        f.remembered().accounts.get("youtube"),
        Some(&Kept::Connected)
    );
}

#[gpui_kit::test]
fn a_video_never_published_is_not_counted(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let tube = share_to_youtube(&mut f, &video, true, cx);
    click(POST, cx);
    until_line(IN_PANEL, PUBLISH, cx);

    // The user's half hour passes, and the half hour after the hand-over.
    let hurry = tube.hurry.clone();
    until("handed over and given up", cx, |cx| {
        hurry.store(5 * 60_000, Ordering::Relaxed);
        text(line::id(IN_PANEL, line::TEXT), cx)
            == "Not posted to YouTube: YouTube never said the post was sent."
    });
}

#[gpui_kit::test]
fn a_sign_in_google_refuses_hands_the_video_to_the_users_own_browser(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let tube = share_to_youtube(&mut f, &video, false, cx);

    click(POST, cx);
    // YouTube sends the visitor to Google, whose sign-in comes up.
    until_line(IN_PANEL, "YouTube asks you to sign in.", cx);
    assert_eq!(tube.world().placed, [Placement::OnScreen]);
    assert!(f.clipboard.borrow().is_empty());

    // The user gives their address, and Google refuses.
    tube.world().refuses = true;
    until_line(IN_PANEL, REFUSED, cx);

    // The upload page is open in the user's browser, the prepared file is
    // on the clipboard and shown in its folder, and the app's own window
    // for YouTube is gone.
    assert_eq!(cx.opened_url().as_deref(), Some(UPLOAD));
    assert_eq!(*f.clipboard.borrow(), std::slice::from_ref(&video));
    assert_eq!(revealed(cx), Some(video.clone()));
    assert!(tube.world().closed);
    assert!(tube.world().attached.is_empty());

    // The file stays at hand: to drag into the browser, to show again.
    assert!(is_shown(line::id(IN_PANEL, line::DRAG), cx));
    assert!(is_shown(line::id(IN_PANEL, line::SHOW_FILE), cx));
    assert!(is_shown(line::id(IN_PANEL, line::IN_MY_BROWSER), cx));
    assert!(!is_shown(line::id(IN_PANEL, line::OPEN), cx));
    click(line::id(IN_PANEL, line::IN_MY_BROWSER), cx);
    assert_eq!(*f.clipboard.borrow(), [video.clone(), video]);
    // What the app remembers of the account is not a sign-in.
    assert_eq!(f.remembered().accounts.get("youtube"), None);

    click(line::id(IN_PANEL, line::CLOSE), cx);
    assert!(!is_shown(line::id(IN_PANEL, line::TEXT), cx));
}

#[gpui_kit::test]
fn the_copy_made_for_youtube_is_what_goes_to_the_users_browser(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    // YouTube takes two seconds here: the part is cut out into a copy.
    let video = f.put_video("Deadlock/a match.mp4", 4);
    sites_take(Duration::from_secs(2), cx);
    let tube = share_to_youtube(&mut f, &video, false, cx);
    tube.world().refuses = true;

    click(POST, cx);
    until_line(IN_PANEL, REFUSED, cx);

    let copies = f.data().join("posting");
    let shown = revealed(cx).unwrap();
    assert!(shown.starts_with(&copies), "{}", shown.display());
    assert!(shown.is_file());
    assert_eq!(*f.clipboard.borrow(), [shown]);
}

#[gpui_kit::test]
fn the_accounts_page_has_a_row_for_youtube_that_signs_in_through_studio(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let tube = start(&mut f, false, cx);
    open_page(accounts::PAGE, cx);
    assert_eq!(text(accounts::state_id("youtube"), cx), "Not connected");
    assert_eq!(text(accounts::button_id("youtube"), cx), "Sign in");

    click(accounts::button_id("youtube"), cx);

    assert_eq!(
        tube.world().opened,
        [(
            Some("https://studio.youtube.com/".to_string()),
            Placement::OnScreen
        )]
    );
    assert_eq!(text(accounts::state_id("youtube"), cx), "Checking…");
    // X's row is not YouTube's.
    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");

    tube.world().signed_in = true;
    until("connected", cx, |cx| {
        text(accounts::state_id("youtube"), cx) == "Connected"
    });
    assert!(tube.world().closed, "the sign-in window closed itself");

    click(accounts::button_id("youtube"), cx);
    assert!(!f.data().join("sites").join("youtube").exists());
    assert_eq!(text(accounts::state_id("youtube"), cx), "Not connected");
}

#[gpui_kit::test]
fn a_sign_in_google_refuses_on_the_accounts_page_says_what_to_do(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let tube = start(&mut f, false, cx);
    open_page(accounts::PAGE, cx);
    click(accounts::button_id("youtube"), cx);
    assert_eq!(text(accounts::state_id("youtube"), cx), "Checking…");

    tube.world().refuses = true;

    until("said so", cx, |cx| {
        text(accounts::ERROR, cx)
            == "Google does not let you sign in to YouTube inside this app. Post a video to \
                YouTube all the same: it opens in your own browser, with the video ready."
    });
    assert!(tube.world().closed, "the window with the refusal went away");
    assert_eq!(text(accounts::state_id("youtube"), cx), "Not connected");
    assert_eq!(text(accounts::button_id("youtube"), cx), "Sign in");
}

#[test]
fn youtubes_real_step_list_is_what_the_page_of_these_tests_answers() {
    let post = recorder_core::site_browser::sites::Post {
        file: Path::new("a.mp4"),
        caption: "gg",
    };
    let steps = format!("{:?}", (youtube::YOUTUBE.steps)(&post));
    for mark in [
        "ytcp-uploads-file-picker",
        "title-textarea",
        "ytcp-video-share-dialog",
    ] {
        assert!(steps.contains(mark), "{mark}");
    }
    assert!(steps.contains(UPLOAD));
}
