//! Posting to TikTok as a person uses it (#54): its tile, a post that
//! needs nothing pressed, and its row on the accounts page.
//!
//! TikTok is a page of the test's own behind the `Browser` seam. It
//! answers the driver as TikTok Studio's upload page would: the caption
//! editor shows once the file is given, the Post button is live before
//! the upload has ended, and the page moves to the account's posts after
//! a post. No test reaches TikTok.

use recorder_core::site_browser::sites::tiktok;

use super::*;
use crate::share::site::NOTE;

const QR_PAGE: &str = "https://www.tiktok.com/login/qrcode";
const UPLOADING: &str = "Posting to TikTok: upload";
const POSTED: &str = "Posted to TikTok.";

/// Where the fake page's caption editor and Post button are.
const CAPTION_AT: f64 = 20.;
const POST_AT: f64 = 40.;

#[derive(Default)]
struct Studio {
    opened: Vec<(Option<String>, Placement)>,
    placed: Vec<Placement>,
    closed: bool,
    signed_in: bool,
    address: String,
    went_to: Vec<String>,
    attached: Vec<PathBuf>,
    /// TikTok has the whole video.
    uploaded: bool,
    /// The editor has the keyboard.
    in_caption: bool,
    caption: String,
    /// Each press of Post, with whether the upload had ended.
    posted: Vec<bool>,
    cache_emptied: u32,
    data: PathBuf,
}

/// The test's browser, TikTok's window and its page.
#[derive(Clone)]
struct TikTok {
    page: Arc<Mutex<Studio>>,
    /// Hurries the driver past the prompts that never show. Looking at
    /// the upload's status ends the hurry, and pressing Post starts it
    /// again.
    hurry: Arc<AtomicU64>,
}

const HURRY: u64 = 1000;

impl TikTok {
    fn page(&self) -> std::sync::MutexGuard<'_, Studio> {
        self.page.lock().unwrap()
    }

    /// Starts the app with TikTok's page in place of the site window.
    fn start(f: &mut Fixture, cx: &mut TestAppContext) -> Self {
        f.start(cx);
        let tiktok = Self {
            page: Arc::new(Mutex::new(Studio {
                data: f.data(),
                ..Studio::default()
            })),
            hurry: f.x.hurry.clone(),
        };
        tiktok.hurry.store(HURRY, Ordering::Relaxed);
        let browser = tiktok.clone();
        cx.update(|cx| cx.set_global(InUse(Rc::new(browser))));
        tiktok
    }
}

impl Browser for TikTok {
    fn open(
        &self,
        site: &Site,
        address: Option<&str>,
        placement: Placement,
        cx: &mut App,
    ) -> Arc<dyn Hold> {
        assert_eq!(site.name, "tiktok");
        fs::create_dir_all(self.profile_folder(site, cx).unwrap()).unwrap();
        let mut page = self.page();
        page.opened.push((address.map(str::to_string), placement));
        page.closed = false;
        if let Some(address) = address {
            page.address = address.to_string();
        }
        Arc::new(self.clone())
    }

    fn close(&self, site: &Site, _: &mut App) {
        if site.name == "tiktok" {
            self.page().closed = true;
        }
    }

    fn profile_folder(&self, site: &Site, _: &App) -> Option<PathBuf> {
        Some(site.profile_folder(&self.page().data))
    }
}

impl Hold for TikTok {
    fn page(&self) -> Box<dyn Page + Send> {
        Box::new(self.clone())
    }

    fn place(&self, placement: Placement) {
        self.page().placed.push(placement);
    }

    fn closed(&self) -> bool {
        self.page().closed
    }

    fn has_cookie(&self, address: &str, name: &str) -> Result<bool, String> {
        assert_eq!((address, name), ("https://tiktok.com/", "sessionid"));
        Ok(self.page().signed_in)
    }

    fn clear_cache(&self) -> Result<(), String> {
        self.page().cache_emptied += 1;
        Ok(())
    }
}

impl Page for TikTok {
    fn go_to(&mut self, address: &str) -> Result<(), PageError> {
        let mut page = self.page();
        page.went_to.push(address.to_string());
        page.address = address.to_string();
        Ok(())
    }

    fn look(&mut self) -> Result<Look, PageError> {
        Ok(Look {
            address: self.page().address.clone(),
            ..Look::default()
        })
    }

    fn find(&mut self, target: &Target) -> Result<Option<Found>, PageError> {
        let page = self.page();
        let has_video = !page.attached.is_empty();
        let at = |x: f64| Found {
            x,
            y: x,
            link: None,
        };
        Ok(if target.css.contains("contenteditable") {
            has_video.then(|| at(CAPTION_AT))
        } else if target.css.contains("info-status") {
            self.hurry.store(0, Ordering::Relaxed);
            (page.uploaded && target.text.as_deref() == Some("Uploaded")).then(|| at(0.))
        } else if target.css.contains("post_video_button") {
            // Live as soon as TikTok has a file, upload ended or not.
            has_video.then(|| at(POST_AT))
        } else {
            // No prompt is in the way.
            None
        })
    }

    fn has_text(&mut self, _: &str) -> Result<bool, PageError> {
        Ok(false)
    }

    fn attach(&mut self, _: &Target, file: &Path) -> Result<bool, PageError> {
        let mut page = self.page();
        if !page.address.ends_with("/tiktokstudio/upload") {
            return Ok(false);
        }
        page.attached.push(file.to_path_buf());
        // TikTok fills the caption with the file's name.
        page.caption = "a.mp4".into();
        Ok(true)
    }

    fn click(&mut self, x: f64, _: f64) -> Result<(), PageError> {
        let mut page = self.page();
        page.in_caption = x == CAPTION_AT;
        if x == POST_AT {
            let uploaded = page.uploaded;
            page.posted.push(uploaded);
            page.address = "https://www.tiktok.com/tiktokstudio/content".into();
            self.hurry.store(HURRY, Ordering::Relaxed);
        }
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), PageError> {
        let mut page = self.page();
        assert!(page.in_caption, "typed with the caption editor not clicked");
        // Typing replaces what the editor holds.
        page.caption = text.to_string();
        Ok(())
    }

    fn leave_field(&mut self) -> Result<(), PageError> {
        panic!("the app left a field in TikTok's page");
    }
}

#[gpui_kit::test]
fn the_tiktok_tile_offers_a_post_with_nothing_to_press(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    sites_take(Duration::from_secs(2), cx);
    let tiktok = TikTok::start(&mut f, cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();
    assert_eq!(text(site_id("tiktok"), cx), "TikTok");

    click(site_id("tiktok"), cx);

    // As long as the site takes, ending at the video's end.
    assert_eq!(text(share::CUT, cx), "0:02.0 to 0:04.0 (2.0 s)");
    assert_eq!(text(POST, cx), "Post to TikTok");
    assert_eq!(text(CAPTION, cx), "#Deadlock #gaming");
    assert_eq!(
        text(NOTE, cx),
        "The video is posted from TikTok's own page. There is nothing for you to press."
    );
    // X's tile still says what is the user's to do there.
    click(site_id("x"), cx);
    assert_eq!(
        text(NOTE, cx),
        "The video is put in X's own page. You press Post there."
    );
    assert!(tiktok.page().opened.is_empty());
}

#[gpui_kit::test]
fn a_video_is_posted_to_tiktok_out_of_sight_once_tiktok_has_all_of_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let tiktok = TikTok::start(&mut f, cx);
    cx.update(|cx| share::open(video.clone(), cx));
    cx.run_until_parked();
    click(site_id("tiktok"), cx);
    // Vertical 9:16 (#67): TikTok starts upright; this video goes as it is.
    click(crate::share::vertical::ORIGINAL, cx);
    type_into(CAPTION, "gg wp #Deadlock", cx);

    click(POST, cx);
    until_line(IN_PANEL, UPLOADING, cx);

    // TikTok's Post button is live, and the app leaves it alone while
    // the video is still going up.
    for _ in 0..20 {
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(text(line::id(IN_PANEL, line::TEXT), cx), UPLOADING);
    {
        let page = tiktok.page();
        assert_eq!(page.went_to, ["https://www.tiktok.com/tiktokstudio/upload"]);
        assert_eq!(page.attached, std::slice::from_ref(&video));
        assert_eq!(page.caption, "gg wp #Deadlock", "over the file's name");
        assert!(page.posted.is_empty());
    }

    tiktok.page().uploaded = true;
    until_line(IN_PANEL, POSTED, cx);

    let page = tiktok.page();
    assert_eq!(
        page.posted,
        [true],
        "Post was pressed once, after the upload"
    );
    // The window was never in front of the user.
    assert_eq!(page.opened, [(None, Placement::OffScreen)]);
    assert!(page.placed.is_empty());
    assert!(page.closed);
    assert_eq!(page.cache_emptied, 1);
    drop(page);
    assert_eq!(
        f.remembered().accounts.get("tiktok"),
        Some(&Kept::Connected)
    );
}

#[gpui_kit::test]
fn the_accounts_page_signs_in_to_tiktok_by_its_qr_code_page(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let tiktok = TikTok::start(&mut f, cx);
    open_page(accounts::PAGE, cx);
    assert_eq!(text(accounts::state_id("tiktok"), cx), "Not connected");
    assert_eq!(text(accounts::button_id("tiktok"), cx), "Sign in");

    click(accounts::button_id("tiktok"), cx);

    // TikTok's page with the QR code, in front of the user.
    assert_eq!(
        tiktok.page().opened,
        [(Some(QR_PAGE.to_string()), Placement::OnScreen)]
    );
    assert_eq!(text(accounts::state_id("tiktok"), cx), "Checking…");
    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");

    // The phone scanned the code: TikTok's session cookie appears.
    tiktok.page().signed_in = true;
    until("connected", cx, |cx| {
        text(accounts::state_id("tiktok"), cx) == "Connected"
    });

    assert!(tiktok.page().closed, "the sign-in window closed itself");
    assert_eq!(text(accounts::button_id("tiktok"), cx), "Sign out");
    assert_eq!(text(accounts::state_id("x"), cx), "Not connected");
    // What is kept of the sign-in is one word.
    let saved = fs::read_to_string(f.data().join(REMEMBERED_FILE)).unwrap();
    let words: Vec<&str> = saved
        .split(|c: char| !(c.is_alphanumeric() || c == '#'))
        .filter(|word| !word.is_empty())
        .collect();
    assert_eq!(
        words,
        ["hashtags", "#gaming", "accounts", "tiktok", "Connected"]
    );

    click(accounts::button_id("tiktok"), cx);
    assert!(!f.data().join("sites").join("tiktok").exists());
    assert_eq!(text(accounts::state_id("tiktok"), cx), "Not connected");
}

#[test]
fn tiktoks_real_step_list_is_what_the_page_of_these_tests_answers() {
    let post = recorder_core::site_browser::sites::Post {
        file: Path::new("a.mp4"),
        caption: "",
    };
    let steps = format!("{:?}", (tiktok::TIKTOK.steps)(&post));
    for mark in [
        "contenteditable",
        "info-status",
        "Uploaded",
        "post_video_button",
    ] {
        assert!(steps.contains(mark), "{mark}");
    }
}
