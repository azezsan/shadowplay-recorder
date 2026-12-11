//! Posting a video to a site, and the sites' accounts.
//!
//! One [`Posting`] lives for the whole run of the app, apart from any
//! window: a post goes on when the share panel closes and when the main
//! window does. The share panel starts a post, the status line (`line`)
//! follows it, and the accounts page signs in and out.
//!
//! A post is three things in turn, none of them on the main thread:
//!
//! 1. the copy for the site, made by the share panel's own job
//!    (`share::copy`);
//! 2. the site's step list, run by the core's driver on a thread of its
//!    own against the site's page;
//! 3. after a hand-over, the wait for the site's own confirmation.
//!
//! The threads only set shared state. The main thread looks at it every
//! [`LOOK_EVERY`], and it alone moves the site's window: the window comes
//! on screen only while the user is needed, and never by itself while a
//! game is running.
//!
//! The rules are the core's (`recorder_core::posting`), the sites are
//! listed in `recorder_core::site_browser::sites`, and the page comes
//! from `browser`, which is the seam a test replaces.
//!
//! Nothing here holds a password or a session. A sign-in lives in the
//! site's profile folder; what is remembered beside it is one word per
//! site and the user's hashtags (`recorder_core::posting::Remembered`).
//! A log line is made by `Stage::log` and names the site, the outcome and
//! the step: never a link, an account, a caption or a path.

pub mod browser;
pub mod line;
// #58: the temporary link, an upload to Streamable as a guest.
pub mod link;
// Vertical 9:16 (#67).
pub mod vertical;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::{App, AppContext, ClipboardItem, Context, Entity, Global};
use recorder_core::posting::accounts::{self, Account, Kept};
use recorder_core::posting::stage::{NotPosted, Stage};
use recorder_core::posting::{Remembered, caption, copy};
use recorder_core::share::{Plan, Source};
use recorder_core::site_browser::driver::{Host, Shown, run};
use recorder_core::site_browser::signs;
use recorder_core::site_browser::sites::{self, Limits, Listed};
use recorder_core::site_browser::steps::POLL;
use recorder_site_window::Placement;

use crate::share::copy::{Job, Made, Order as CopyOrder};
use browser::Hold;

/// The file in the app's data folder that keeps what posting remembers.
const REMEMBERED_FILE: &str = "posting.json";
/// How often the main thread looks at a post, a sign-in or a sign-out.
pub const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How fast the threads go. A test makes them poll faster, and makes a
/// step's time limit pass in a few polls.
#[derive(Clone, Default)]
pub struct Pace {
    /// The longest a thread sleeps between two looks at the page. `None`
    /// is the driver's own poll.
    pub nap: Option<Duration>,
    /// Extra milliseconds a post's clock jumps on every sleep. It is read
    /// at every sleep, so a test can change it while a post runs.
    pub hurry: Arc<std::sync::atomic::AtomicU64>,
}

impl Global for Pace {}

/// What each site takes. A test makes a limit small enough for its
/// videos to be over it.
#[derive(Clone)]
pub struct SiteLimits(pub std::rc::Rc<dyn Fn(&Listed) -> Limits>);

impl Global for SiteLimits {}

impl Default for SiteLimits {
    fn default() -> Self {
        Self(std::rc::Rc::new(|listed| listed.limits))
    }
}

/// What `listed` takes.
pub fn limits(listed: &Listed, cx: &mut App) -> Limits {
    let limits = cx.default_global::<SiteLimits>().clone();
    (limits.0)(listed)
}

struct Shared(Entity<Posting>);

impl Global for Shared {}

/// Sets where posting keeps what it remembers and the copies it makes,
/// and deletes the copies that are old. Call once, at start.
pub fn init(data_folder: &Path, cx: &mut App) {
    let file = data_folder.join(REMEMBERED_FILE);
    let copies = data_folder.join(copy::FOLDER);
    let posting = cx.new(|_| Posting::new(Some(file), copies));
    posting.read(cx).clean_up();
    cx.set_global(Shared(posting));
}

/// The app's posting. Without [`init`] nothing is remembered between
/// runs and the copies go to the system's temporary folder.
pub fn posting(cx: &mut App) -> Entity<Posting> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let copies = std::env::temp_dir().join("recorder-posting");
    let posting = cx.new(|_| Posting::new(None, copies));
    cx.set_global(Shared(posting.clone()));
    posting
}

/// What the share panel asks for: one video to one site.
pub struct Order {
    pub listed: &'static Listed,
    pub video: PathBuf,
    pub source: Source,
    /// From `recorder_core::posting::copy::plan`.
    pub plan: Plan,
    pub caption: String,
    /// The game the video is of, whose hashtag is not the user's own.
    pub game: Option<String>,
}

pub struct Posting {
    /// `None` remembers for this run only.
    file: Option<PathBuf>,
    /// The folder the copies for sites are kept in.
    copies: PathBuf,
    remembered: Remembered,
    /// The one post there is: running, or over and not yet dismissed.
    post: Option<Post>,
    signing_in: Vec<SignIn>,
    signing_out: Vec<SignOut>,
    /// Why the last sign-out or sign-in did not work.
    error: Option<String>,
    following: bool,
    // #58: counts the links made, for whoever shows a part's live link.
    links_made: u64,
}

struct Post {
    listed: &'static Listed,
    stage: Stage,
    caption: String,
    game: Option<String>,
    /// The file that is posted: the copy, or the video itself.
    file: PathBuf,
    /// The copy while it is being made.
    copy: Option<Job>,
    drive: Option<Drive>,
    /// Where the site's window was last put.
    on_screen: bool,
    /// The user asked for the window with Show, game or no game.
    shown_by_hand: bool,
    asked_to_sign_in: bool,
    /// The last line logged, so that a stage is logged once.
    logged: Option<String>,
    // #58: the post is an upload for a temporary link.
    link: Option<link::Upload>,
}

/// The driver's thread, as the main thread holds it.
struct Drive {
    hold: Arc<dyn Hold>,
    cancel: Arc<AtomicBool>,
    seen: Arc<Mutex<Seen>>,
}

impl Drop for Drive {
    fn drop(&mut self) {
        // Nobody follows the post any more.
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// What the driver's thread last said.
#[derive(Default)]
struct Seen {
    step: Option<&'static str>,
    /// Why the driver wants the window on screen.
    wants: Option<Shown>,
    /// The step a hand-over happened at.
    handed_over: Option<&'static str>,
    ended: Option<Stage>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A sign-in window that is up, watched for the site's session cookie.
struct SignIn {
    listed: &'static Listed,
    stop: Arc<AtomicBool>,
    ended: Arc<Mutex<Option<SignedIn>>>,
}

/// How a sign-in window's watch ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SignedIn {
    Yes,
    /// The window was closed first.
    Closed,
    /// #56: Google refused to sign in inside the app.
    Refused,
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A profile folder being deleted, tried again while the browser lets go.
struct SignOut {
    listed: &'static Listed,
    /// Whether the folder went.
    ended: Arc<Mutex<Option<bool>>>,
}

/// A post as the status line shows it.
pub struct Line {
    pub text: String,
    pub stage: Stage,
    /// The site's window is wanted and kept away for a game.
    pub held_back: bool,
    // #58: what the button that copies the finished link says.
    pub copy_label: &'static str,
}

impl Posting {
    fn new(file: Option<PathBuf>, copies: PathBuf) -> Self {
        Self {
            remembered: file.as_deref().map(Remembered::load).unwrap_or_default(),
            file,
            copies,
            post: None,
            signing_in: Vec::new(),
            signing_out: Vec::new(),
            error: None,
            following: false,
            links_made: 0,
        }
    }

    /// The user's saved hashtags.
    pub fn hashtags(&self) -> &str {
        &self.remembered.hashtags
    }

    /// The post there is, in the status line's words.
    pub fn line(&self, cx: &App) -> Option<Line> {
        let post = self.post.as_ref()?;
        let held_back = post.stage.needs_you() && !post.on_screen && crate::app::game_running(cx);
        Some(Line {
            text: match &post.link {
                Some(upload) => upload.text(&post.stage, held_back),
                None => post.stage.text_with(
                    post.listed.label,
                    sites::last_step(post.listed),
                    held_back,
                ),
            },
            stage: post.stage.clone(),
            held_back,
            copy_label: match post.link {
                Some(_) => recorder_core::share::link::COPY,
                None => "Copy link",
            },
        })
    }

    /// Whether a post is running. One runs at a time.
    pub fn busy(&self) -> bool {
        self.post.as_ref().is_some_and(|post| !post.stage.over())
    }

    fn posting_to(&self, listed: &Listed) -> bool {
        self.busy()
            && self
                .post
                .as_ref()
                .is_some_and(|post| post.listed.name == listed.name)
    }

    /// Starts a post. Does nothing while another is running.
    pub fn start(&mut self, order: Order, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Order {
            listed,
            video,
            source,
            plan,
            caption,
            game,
        } = order;
        self.begin(listed, video, source, plan, caption, game, None, cx);
    }

    /// Starts the one post there is: makes the copy for `listed`, or
    /// drives its page at once when the video's own file is what goes up.
    #[allow(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        listed: &'static Listed,
        video: PathBuf,
        source: Source,
        plan: Plan,
        caption: String,
        game: Option<String>,
        link: Option<link::Upload>,
        cx: &mut Context<Self>,
    ) {
        // Vertical 9:16 (#67): the site's form decides the copy, which is
        // named for it.
        let (vertical, plan, caption) =
            self.made_vertical(listed, &source, plan, caption, link.is_some(), cx);
        let to = copy::copy_file(&self.copies, &video, &plan, listed.name)
            .map(|to| vertical.map_or_else(|| to.clone(), |v| copy::vertical_file(&to, v)));
        let mut post = Post {
            listed,
            stage: Stage::Preparing { percent: 0 },
            caption,
            game,
            file: to.clone().unwrap_or_else(|| video.clone()),
            copy: None,
            drive: None,
            on_screen: false,
            shown_by_hand: false,
            asked_to_sign_in: false,
            logged: None,
            link,
        };
        match to {
            Some(to) => {
                let limit = Some(limits(listed, cx).largest);
                post.copy = Some(Job::start_with(
                    CopyOrder {
                        video,
                        source,
                        plan,
                        limit,
                        to,
                    },
                    vertical,
                ));
            }
            // The video's own file is what is posted.
            None => drive(&mut post, cx),
        }
        log::info!("{}: a post was started", listed.name);
        self.post = Some(post);
        self.follow(cx);
        cx.notify();
    }

    /// Cancel was pressed: stops the copy or the driver. The post ends
    /// as cancelled when its thread has heard.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let Some(post) = self.post.as_ref().filter(|post| !post.stage.over()) else {
            return;
        };
        if let Some(copy) = &post.copy {
            copy.cancel();
        }
        if let Some(drive) = &post.drive {
            drive.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// Show was pressed: the site's window comes up, game or no game.
    pub fn show(&mut self, cx: &mut Context<Self>) {
        let Some(post) = self.post.as_mut().filter(|post| post.stage.needs_you()) else {
            return;
        };
        post.shown_by_hand = true;
        if let Some(drive) = &post.drive {
            drive.hold.place(Placement::OnScreen);
            post.on_screen = true;
        }
        cx.notify();
    }

    /// Takes a post that is over off the status line.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.post.as_ref().is_some_and(|post| post.stage.over()) {
            self.post = None;
            cx.notify();
        }
    }

    fn link(&self) -> Option<&str> {
        match &self.post.as_ref()?.stage {
            Stage::Posted { link } => link.as_deref(),
            _ => None,
        }
    }

    /// Opens the finished post in the user's browser.
    pub fn open_link(&self, cx: &mut App) {
        if let Some(link) = self.link() {
            cx.open_url(link);
        }
    }

    /// Puts the finished post's link on the clipboard.
    pub fn copy_link(&mut self, cx: &mut Context<Self>) {
        if let Some(link) = self.link() {
            cx.write_to_clipboard(ClipboardItem::new_string(link.to_string()));
            // #58: the line of a temporary link says it was copied.
            self.link_was_copied(cx);
        }
    }

    /// Shows the file being posted in its folder, ready to drag in.
    pub fn show_file(&self, cx: &mut App) {
        if let Some(post) = &self.post {
            show_in_folder(&post.file, cx);
        }
    }

    /// Hands the file being posted to the system's drag, to drop on the
    /// site's window.
    pub fn drag_file(&self, cx: &mut App) {
        if let Some(post) = &self.post {
            // Why it failed is in the log; the line keeps its other ways.
            crate::share::drag::hand_over(post.file.clone(), |_, _| {}, cx);
        }
    }

    /// Hands the post to the user's own browser: the file goes on the
    /// clipboard, and the site opens there.
    pub fn in_my_browser(&self, cx: &mut App) {
        if let Some(post) = &self.post {
            in_my_browser(post, cx);
        }
    }

    /// `listed`'s sign-in, as the accounts page shows it.
    pub fn account(&self, listed: &Listed, cx: &App) -> Account {
        let folder = browser::in_use(cx).profile_folder(&listed.site(), cx);
        let checking = self
            .signing_in
            .iter()
            .any(|at| at.listed.name == listed.name)
            || self
                .signing_out
                .iter()
                .any(|at| at.listed.name == listed.name);
        accounts::account(
            self.remembered.accounts.get(listed.name).copied(),
            folder.is_some_and(|folder| folder.is_dir()),
            checking,
        )
    }

    /// Whether `listed`'s row can sign in or out right now: not while a
    /// post is in its window.
    pub fn account_is_free(&self, listed: &Listed) -> bool {
        !self.posting_to(listed)
    }

    /// Why the last sign-out or sign-in did not work.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Opens `listed`'s sign-in page in its window and watches for the
    /// site's session cookie. The window closes itself once it is there.
    pub fn sign_in(&mut self, listed: &'static Listed, cx: &mut Context<Self>) {
        if self.posting_to(listed)
            || self
                .signing_in
                .iter()
                .any(|at| at.listed.name == listed.name)
        {
            return;
        }
        self.error = None;
        let hold = browser::in_use(cx).open(
            &listed.site(),
            Some(listed.sign_in),
            Placement::OnScreen,
            cx,
        );
        let watch = SignIn {
            listed,
            stop: Arc::default(),
            ended: Arc::default(),
        };
        let (stop, ended) = (watch.stop.clone(), watch.ended.clone());
        let nap = cx.default_global::<Pace>().nap.unwrap_or(POLL);
        let watching = move || {
            let address = listed.address();
            let mut page = hold.page();
            while !stop.load(Ordering::Relaxed) {
                if hold.closed() {
                    *locked(&ended) = Some(SignedIn::Closed);
                    return;
                }
                if hold.has_cookie(&address, listed.session_cookie) == Ok(true) {
                    *locked(&ended) = Some(SignedIn::Yes);
                    return;
                }
                if refused(&mut *page) {
                    *locked(&ended) = Some(SignedIn::Refused);
                    return;
                }
                std::thread::sleep(nap);
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name(format!("sign-in-{}", listed.name))
            .spawn(watching)
        {
            log::warn!("{}: the sign-in could not be watched: {e}", listed.name);
            return;
        }
        log::info!("{}: the sign-in window was opened", listed.name);
        self.signing_in.push(watch);
        self.follow(cx);
        cx.notify();
    }

    /// Signs out of `listed`: closes its window and deletes its profile
    /// folder, with everything the site kept on this PC.
    pub fn sign_out(&mut self, listed: &'static Listed, cx: &mut Context<Self>) {
        if self.posting_to(listed) {
            return;
        }
        self.error = None;
        self.signing_in.retain(|at| at.listed.name != listed.name);
        let browser = browser::in_use(cx);
        let site = listed.site();
        browser.close(&site, cx);
        let Some(folder) = browser.profile_folder(&site, cx) else {
            return self.signed_out(listed);
        };
        match accounts::sign_out(&folder) {
            Ok(()) => self.signed_out(listed),
            // The browser still has the folder: it lets go a moment after
            // its window closed.
            Err(_) => {
                let ended = Arc::new(Mutex::new(None));
                let result = ended.clone();
                let trying = move || {
                    for _ in 0..accounts::DELETE_TRIES {
                        std::thread::sleep(accounts::DELETE_EVERY);
                        if accounts::sign_out(&folder).is_ok() {
                            *locked(&result) = Some(true);
                            return;
                        }
                    }
                    *locked(&result) = Some(false);
                };
                let started = std::thread::Builder::new()
                    .name(format!("sign-out-{}", listed.name))
                    .spawn(trying);
                if started.is_err() {
                    *locked(&ended) = Some(false);
                }
                self.signing_out.push(SignOut { listed, ended });
                self.follow(cx);
            }
        }
        cx.notify();
    }

    /// Signs out of every site.
    pub fn sign_out_of_all(&mut self, cx: &mut Context<Self>) {
        for listed in sites::ALL {
            self.sign_out(listed, cx);
        }
        // #58: what Streamable kept of its guest goes too.
        self.sign_out(&sites::streamable::STREAMABLE, cx);
    }

    fn signed_out(&mut self, listed: &Listed) {
        log::info!("{}: signed out", listed.name);
        self.remembered.accounts.remove(listed.name);
        self.save();
    }

    fn keep(&mut self, listed: &Listed, kept: Kept) {
        if self.remembered.accounts.get(listed.name) == Some(&kept) {
            return;
        }
        self.remembered.accounts.insert(listed.name.into(), kept);
        self.save();
    }

    fn save(&self) {
        if let Some(file) = &self.file
            && let Err(e) = self.remembered.save(file)
        {
            log::warn!("what posting remembers could not be saved: {e}");
        }
    }

    /// Deletes the copies made for sites that are old.
    fn clean_up(&self) {
        let deleted = copy::clean_up(&self.copies, SystemTime::now());
        if deleted > 0 {
            log::info!("{deleted} old copies made for posting were deleted");
        }
    }

    /// Looks every [`LOOK_EVERY`] for as long as something is going on.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.following {
            return;
        }
        self.following = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                if !matches!(this.update(cx, |this, cx| this.look(cx)), Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Takes in what the threads did. False once nothing is going on.
    fn look(&mut self, cx: &mut Context<Self>) -> bool {
        self.look_at_the_post(cx);
        self.look_at_sign_ins(cx);
        self.look_at_sign_outs(cx);
        let going = self.busy() || !self.signing_in.is_empty() || !self.signing_out.is_empty();
        self.following = going;
        going
    }

    fn look_at_the_post(&mut self, cx: &mut Context<Self>) {
        let Some(mut post) = self.post.take() else {
            return;
        };
        if !post.stage.over() {
            let stage = post.next_stage(cx);
            // #58: an upload for a link ends well only with a link.
            let stage = match &post.link {
                Some(_) => link::checked(stage),
                None => stage,
            };

            // What the post tells of the account. A link has none (#58).
            match &stage {
                _ if post.link.is_some() => {}
                Stage::Wants(Shown::SignIn) if !post.asked_to_sign_in => {
                    post.asked_to_sign_in = true;
                    if self.remembered.accounts.get(post.listed.name) == Some(&Kept::Connected) {
                        self.keep(post.listed, Kept::NeedsSignIn);
                    }
                }
                Stage::Step { .. } | Stage::Wants(Shown::Step) if post.asked_to_sign_in => {
                    post.asked_to_sign_in = false;
                    self.keep(post.listed, Kept::Connected);
                }
                Stage::Posted { .. } => self.keep(post.listed, Kept::Connected),
                _ => {}
            }

            // The window is up only while the user is needed, and does
            // not come up by itself while a game is running.
            let wanted = stage.needs_you();
            if !wanted {
                post.shown_by_hand = false;
            }
            let on_screen = wanted && (post.shown_by_hand || !crate::app::game_running(cx));
            if on_screen != post.on_screen
                && let Some(drive) = &post.drive
            {
                drive.hold.place(if on_screen {
                    Placement::OnScreen
                } else {
                    Placement::OffScreen
                });
                post.on_screen = on_screen;
            }

            if let Some(line) = stage.log(post.listed.name)
                && post.logged.as_ref() != Some(&line)
            {
                log::info!("{line}");
                post.logged = Some(line);
            }
            post.stage = stage;
            if post.stage.over() {
                self.ended(&mut post, cx);
            }
            cx.notify();
        }
        self.post = Some(post);
    }

    fn ended(&mut self, post: &mut Post, cx: &mut Context<Self>) {
        post.copy = None;
        post.drive = None;
        match &post.stage {
            // #58: a link is remembered, and copied if it was asked for.
            Stage::Posted { link } if post.link.is_some() => {
                let link = link.clone().unwrap_or_default();
                self.link_made(post, link, cx);
            }
            Stage::Posted { .. } => {
                let own = caption::own_hashtags(&post.caption, post.game.as_deref());
                if self.remembered.hashtags != own {
                    self.remembered.hashtags = own;
                    self.save();
                }
            }
            // #56: the site's window is of no use. The user's own browser
            // takes over, with the file at hand.
            Stage::NotPosted(NotPosted::SignInRefused) => {
                in_my_browser(post, cx);
                show_in_folder(&post.file, cx);
            }
            // The user may still be in the site's window: it is theirs
            // to close.
            Stage::NotPosted(NotPosted::NotConfirmed) => {
                self.clean_up();
                return;
            }
            _ => {}
        }
        browser::in_use(cx).close(&post.listed.site(), cx);
        post.on_screen = false;
        self.clean_up();
    }

    fn look_at_sign_ins(&mut self, cx: &mut Context<Self>) {
        let ended: Vec<(&'static Listed, SignedIn)> = self
            .signing_in
            .iter()
            .filter_map(|at| locked(&at.ended).map(|signed_in| (at.listed, signed_in)))
            .collect();
        for (listed, signed_in) in ended {
            self.signing_in.retain(|at| at.listed.name != listed.name);
            match signed_in {
                SignedIn::Yes => {
                    log::info!("{}: signed in", listed.name);
                    // The window closes itself once signed in.
                    browser::in_use(cx).close(&listed.site(), cx);
                    self.keep(listed, Kept::Connected);
                }
                SignedIn::Closed => {
                    log::info!("{}: the sign-in window was closed", listed.name);
                }
                // Nothing more can be done in that window.
                SignedIn::Refused => {
                    log::info!("{}: the sign-in was refused here", listed.name);
                    browser::in_use(cx).close(&listed.site(), cx);
                    self.error = Some(format!(
                        "Google does not let you sign in to {site} inside this app. Post a \
                         video to {site} all the same: it opens in your own browser, with the \
                         video ready.",
                        site = listed.label
                    ));
                }
            }
            cx.notify();
        }
    }

    fn look_at_sign_outs(&mut self, cx: &mut Context<Self>) {
        let ended: Vec<(&'static Listed, bool)> = self
            .signing_out
            .iter()
            .filter_map(|at| locked(&at.ended).map(|deleted| (at.listed, deleted)))
            .collect();
        for (listed, deleted) in ended {
            self.signing_out.retain(|at| at.listed.name != listed.name);
            if deleted {
                self.signed_out(listed);
            } else {
                log::warn!("{}: the profile folder could not be deleted", listed.name);
                self.error = Some(format!(
                    "{}'s data could not be deleted. Close its window and sign out again.",
                    listed.label
                ));
            }
            cx.notify();
        }
    }
}

impl Post {
    /// The stage the post is in now, starting the driver when the copy
    /// is there.
    fn next_stage(&mut self, cx: &mut App) -> Stage {
        if let Some(copy) = &self.copy {
            let Some(made) = copy.take_result() else {
                return Stage::Preparing {
                    percent: copy.progress(),
                };
            };
            self.copy = None;
            return match made {
                Ok(Made::Copy(file)) => {
                    self.file = file;
                    drive(self, cx);
                    Stage::Preparing { percent: 100 }
                }
                Ok(Made::TooLong { .. }) => Stage::NotPosted(NotPosted::NoCopy(format!(
                    "the part is too long for {}.",
                    self.listed.label
                ))),
                Ok(Made::Cancelled) => Stage::Cancelled,
                Err(e) => Stage::NotPosted(NotPosted::NoCopy(format!(
                    "the copy could not be made. {e}"
                ))),
            };
        }
        let Some(drive) = &self.drive else {
            return self.stage.clone();
        };
        let seen = locked(&drive.seen);
        if let Some(ended) = &seen.ended {
            ended.clone()
        } else if let Some(step) = seen.handed_over {
            Stage::HandedOver { step }
        } else if let Some(why) = seen.wants {
            Stage::Wants(why)
        } else if let Some(name) = seen.step {
            Stage::Step { name }
        } else {
            self.stage.clone()
        }
    }
}

/// Hands `post` to the user's own browser: the file goes on the
/// clipboard, and the site opens there.
fn in_my_browser(post: &Post, cx: &mut App) {
    if let Err(e) = crate::share::copy::put_on_clipboard(&post.file, cx) {
        log::warn!("the clipboard did not take the video: {e}");
    }
    cx.open_url(post.listed.by_hand);
}

/// Shows `file` in its folder.
fn show_in_folder(file: &Path, cx: &mut App) {
    // GPUI's test platform cannot do it and keeps no record of the call,
    // so a test reads the file from here.
    #[cfg(not(test))]
    cx.reveal_path(file);
    #[cfg(test)]
    cx.set_global(tests::Revealed(file.to_path_buf()));
}

/// Whether `page` shows Google's refusal to sign in inside the app (#56).
fn refused(page: &mut dyn recorder_core::site_browser::page::Page) -> bool {
    let Ok(look) = page.look() else {
        return false;
    };
    signs::is_refused(&look)
        || (signs::is_googles_sign_in(&look) && page.has_text(signs::REFUSED_TEXT).unwrap_or(false))
}

/// Opens the site's window off screen and starts the driver on a thread
/// of its own.
fn drive(post: &mut Post, cx: &mut App) {
    let listed = post.listed;
    let site = listed.site();
    let hold = browser::in_use(cx).open(&site, None, Placement::OffScreen, cx);
    let (cancel, seen) = (Arc::<AtomicBool>::default(), Arc::<Mutex<Seen>>::default());
    let pace = cx.default_global::<Pace>().clone();
    let steps = (listed.steps)(&sites::Post {
        file: &post.file,
        caption: &post.caption,
    });
    let confirm = (listed.confirm)();
    let driving = {
        let (hold, cancel, seen) = (hold.clone(), cancel.clone(), seen.clone());
        move || {
            let mut page = hold.page();
            let mut host = PostHost {
                hold: hold.clone(),
                cancel,
                seen: seen.clone(),
                started: Instant::now(),
                hurried: Duration::ZERO,
                pace,
            };
            let mut stage = Stage::after(run(&site, &steps, &mut *page, &mut host));
            if let Stage::HandedOver { step } = stage {
                // The user finishes the post. It still counts only on the
                // site's own confirmation.
                locked(&seen).handed_over = Some(step);
                stage = Stage::after_hand_over(run(&site, &confirm, &mut *page, &mut host));
            }
            // The cache grows with every post; the sign-in is not in it.
            if !hold.closed()
                && let Err(e) = hold.clear_cache()
            {
                log::debug!("{}: the cache was not emptied: {e}", site.name);
            }
            locked(&seen).ended = Some(stage);
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name(format!("post-{}", listed.name))
        .spawn(driving)
    {
        locked(&seen).ended = Some(Stage::NotPosted(NotPosted::NoCopy(format!(
            "the post could not be started. {e}"
        ))));
    }
    post.on_screen = false;
    post.drive = Some(Drive { hold, cancel, seen });
}

/// The driver's host: the real clock, the cancel switch, and what the
/// driver says of the window, which the main thread acts on.
struct PostHost {
    hold: Arc<dyn Hold>,
    cancel: Arc<AtomicBool>,
    seen: Arc<Mutex<Seen>>,
    started: Instant,
    hurried: Duration,
    pace: Pace,
}

impl Host for PostHost {
    fn now(&mut self) -> Duration {
        self.started.elapsed() + self.hurried
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(self.pace.nap.map_or(duration, |nap| nap.min(duration)));
        self.hurried += Duration::from_millis(self.pace.hurry.load(Ordering::Relaxed));
    }

    /// Cancel was pressed, or the site's window was closed.
    fn cancelled(&mut self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.hold.closed()
    }

    fn show(&mut self, why: Shown) {
        locked(&self.seen).wants = Some(why);
    }

    fn keep_off_screen(&mut self) {
        locked(&self.seen).wants = None;
    }

    fn step(&mut self, name: &'static str) {
        locked(&self.seen).step = Some(name);
    }
}
