//! Runs a site's step list against its page.
//!
//! The driver looks at the page every [`POLL`] and tries the current step
//! again until it works or its time is up. Before each try it checks for a
//! sign-in page and a captcha, which only the user can get past:
//!
//! - a sign-in page puts the window on screen, waits for the user, and then
//!   starts the post again from the first step;
//! - a captcha puts the window on screen and stops the step's clock until it
//!   is gone, so whatever was uploaded is kept.
//!
//! A sign-in that Google refuses inside an app's own browser ends the post
//! at once: no waiting gets past it.
//!
//! The driver blocks, so it runs on a thread of its own. [`Host`] is its
//! clock, its cancel switch and its hold on the site window.

use std::time::Duration;

use super::Site;
use super::page::{Look, Page, PageError};
use super::signs::{REFUSED_TEXT, is_captcha, is_googles_sign_in, is_refused, is_sign_in};
use super::steps::{Action, POLL, Sign, Step, Wait};

/// Why the site window is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    SignIn,
    Captcha,
    /// The step is one the user does.
    Step,
    /// A required step ran out of time and the user finishes the post.
    HandOver,
}

/// What the driver needs from the app around it.
pub trait Host {
    /// Time on a clock that only moves forward.
    fn now(&mut self) -> Duration;
    fn sleep(&mut self, duration: Duration);
    /// True once the user cancelled the post.
    fn cancelled(&mut self) -> bool;
    /// Puts the site window on screen without giving it focus.
    fn show(&mut self, why: Shown);
    fn keep_off_screen(&mut self);
    /// The step now running, for the status line.
    fn step(&mut self, name: &'static str);
}

/// How a post ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every step ran. `link` is the post's address if the site showed one.
    /// It must never be logged.
    Posted {
        link: Option<String>,
    },
    /// A required step ran out of time. The window is left on screen for the
    /// user to finish.
    NeedsYou {
        step: &'static str,
    },
    /// The site asked for a sign-in and the user did not sign in.
    NotSignedIn,
    Cancelled,
    /// #56: the sign-in was refused inside the app's own browser, as
    /// Google does. Only the user's own browser can post.
    SignInRefused,
}

/// Runs `steps` in order and returns how the post ended.
pub fn run(site: &Site, steps: &[Step], page: &mut dyn Page, host: &mut dyn Host) -> Outcome {
    let mut window = Window { shown: None };
    'post: loop {
        let mut link = None;
        for step in steps {
            host.step(step.name);
            let mut clock = StepClock::start(host);
            let mut told_off_site = false;
            loop {
                if host.cancelled() {
                    window.set(None, host);
                    return Outcome::Cancelled;
                }
                // A page that is loading cannot be looked at; that is not a
                // sign of anything.
                let look = page.look().ok();
                // Going somewhere needs nothing from the page it leaves.
                if !matches!(step.action, Action::GoTo(_))
                    && let Some(look) = &look
                {
                    if is_sign_in(look) {
                        log::info!("{}: asked to sign in at step {}", site.name, step.name);
                        window.set(Some(Shown::SignIn), host);
                        match wait_for_sign_in(page, host) {
                            SignIn::Done => continue 'post,
                            SignIn::Cancelled => {
                                window.set(None, host);
                                return Outcome::Cancelled;
                            }
                            SignIn::TimedOut => return Outcome::NotSignedIn,
                            SignIn::Refused => {
                                log::info!("{}: the sign-in was refused here", site.name);
                                window.set(None, host);
                                return Outcome::SignInRefused;
                            }
                        }
                    }
                    if is_captcha(look) {
                        if window.shown != Some(Shown::Captcha) {
                            log::info!("{}: captcha at step {}", site.name, step.name);
                        }
                        window.set(Some(Shown::Captcha), host);
                        host.sleep(POLL);
                        clock.skip(host);
                        continue;
                    }
                }
                window.set(step.shown.then_some(Shown::Step), host);
                dismiss_prompts(site, step, page);

                match attempt(site, step, look.as_ref(), page) {
                    Ok(Attempt::Done(found)) => {
                        link = found.or(link);
                        break;
                    }
                    Ok(Attempt::NotYet) => {}
                    Ok(Attempt::OffSite) => {
                        if !told_off_site {
                            log::warn!(
                                "{}: not attaching at step {}: the page is not on the site's host",
                                site.name,
                                step.name
                            );
                            told_off_site = true;
                        }
                    }
                    Err(error) => log::debug!("{}: step {}: {error}", site.name, step.name),
                }

                if clock.spent(host) >= step.wait.timeout() {
                    if step.optional {
                        log::info!("{}: skipped optional step {}", site.name, step.name);
                        break;
                    }
                    log::info!("{}: step {} ran out of time", site.name, step.name);
                    window.set(Some(Shown::HandOver), host);
                    return Outcome::NeedsYou { step: step.name };
                }
                host.sleep(POLL);
            }
        }
        window.set(None, host);
        return Outcome::Posted { link };
    }
}

/// Presses the button of each prompt the step dismisses that is on the
/// page now. A prompt that is not there is no matter.
fn dismiss_prompts(site: &Site, step: &Step, page: &mut dyn Page) {
    for prompt in &step.dismissing {
        if let Ok(Some(found)) = page.find(prompt)
            && page.click(found.x, found.y).is_ok()
        {
            log::info!("{}: dismissed a prompt at step {}", site.name, step.name);
        }
    }
}

enum Attempt {
    /// The step is done. Holds the post's address if this step found it.
    Done(Option<String>),
    NotYet,
    /// The file was not attached because the page is not on the site's host.
    OffSite,
}

fn attempt(
    site: &Site,
    step: &Step,
    look: Option<&Look>,
    page: &mut dyn Page,
) -> Result<Attempt, PageError> {
    let done = |done: bool| {
        if done {
            Attempt::Done(None)
        } else {
            Attempt::NotYet
        }
    };
    Ok(match &step.action {
        Action::GoTo(address) => {
            page.go_to(address)?;
            Attempt::Done(None)
        }
        Action::WaitFor(element) => done(page.find(element)?.is_some()),
        Action::Attach { input, file } => match look {
            Some(look) if site.allows_attach(&look.address) => done(page.attach(input, file)?),
            Some(_) => Attempt::OffSite,
            None => Attempt::NotYet,
        },
        Action::Type { into, text } => match page.find(into)? {
            Some(field) => {
                page.click(field.x, field.y)?;
                page.type_text(text)?;
                Attempt::Done(None)
            }
            None => Attempt::NotYet,
        },
        Action::Click(element) => match page.find(element)? {
            Some(found) => {
                page.click(found.x, found.y)?;
                Attempt::Done(None)
            }
            None => Attempt::NotYet,
        },
        Action::LeaveField => {
            page.leave_field()?;
            Attempt::Done(None)
        }
        Action::WaitForSuccess(signs) => {
            for sign in signs {
                match sign {
                    Sign::AddressContains(part) => {
                        if look.is_some_and(|look| look.address.contains(part.as_str())) {
                            return Ok(Attempt::Done(None));
                        }
                    }
                    Sign::Text(text) => {
                        if page.has_text(text)? {
                            return Ok(Attempt::Done(None));
                        }
                    }
                    Sign::Element(element) => {
                        if let Some(found) = page.find(element)? {
                            return Ok(Attempt::Done(found.link));
                        }
                    }
                }
            }
            Attempt::NotYet
        }
        // The temporary link (#58).
        Action::WaitUntilGone(texts) => {
            for text in texts {
                if page.has_text(text)? {
                    return Ok(Attempt::NotYet);
                }
            }
            Attempt::Done(None)
        }
    })
}

enum SignIn {
    Done,
    Cancelled,
    TimedOut,
    /// Google will not sign in here, however long the user tries.
    Refused,
}

/// Waits, with the window on screen, until the page is no longer a sign-in
/// page.
fn wait_for_sign_in(page: &mut dyn Page, host: &mut dyn Host) -> SignIn {
    let clock = StepClock::start(host);
    loop {
        if host.cancelled() {
            return SignIn::Cancelled;
        }
        if let Ok(look) = page.look() {
            // What the refusal says only counts on Google's own page.
            if is_refused(&look)
                || (is_googles_sign_in(&look) && page.has_text(REFUSED_TEXT).unwrap_or(false))
            {
                return SignIn::Refused;
            }
            if !is_sign_in(&look) {
                return SignIn::Done;
            }
        }
        if clock.spent(host) >= Wait::User.timeout() {
            return SignIn::TimedOut;
        }
        host.sleep(POLL);
    }
}

/// The time a step has used, which a captcha does not count towards.
struct StepClock {
    started: Duration,
}

impl StepClock {
    fn start(host: &mut dyn Host) -> Self {
        Self {
            started: host.now(),
        }
    }

    fn spent(&self, host: &mut dyn Host) -> Duration {
        host.now().saturating_sub(self.started)
    }

    /// Leaves the time since the last look out of the step's time.
    fn skip(&mut self, host: &mut dyn Host) {
        self.started += POLL.min(host.now().saturating_sub(self.started));
    }
}

/// Tells the host only when the window's place changes.
struct Window {
    shown: Option<Shown>,
}

impl Window {
    fn set(&mut self, shown: Option<Shown>, host: &mut dyn Host) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        match shown {
            Some(why) => host.show(why),
            None => host.keep_off_screen(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::path::Path;
    use std::rc::Rc;

    use super::*;
    use crate::site_browser::page::Found;
    use crate::site_browser::steps::Target;

    const SITE: &str = "https://site.example/upload";

    /// One clock and one list of what happened, shared by the page and the
    /// host, so a test sees the order of both.
    #[derive(Clone, Default)]
    struct World {
        now: Rc<Cell<Duration>>,
        events: Rc<RefCell<Vec<String>>>,
    }

    impl World {
        fn note(&self, event: String) {
            self.events.borrow_mut().push(event);
        }

        fn events(&self) -> Vec<String> {
            self.events.borrow().clone()
        }

        fn count(&self, event: &str) -> usize {
            self.events().iter().filter(|e| *e == event).count()
        }
    }

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    struct FakeHost {
        world: World,
        cancel_at: Option<Duration>,
        sleeps: Vec<Duration>,
    }

    impl Host for FakeHost {
        fn now(&mut self) -> Duration {
            self.world.now.get()
        }

        fn sleep(&mut self, duration: Duration) {
            self.sleeps.push(duration);
            self.world.now.set(self.world.now.get() + duration);
        }

        fn cancelled(&mut self) -> bool {
            self.cancel_at.is_some_and(|at| self.world.now.get() >= at)
        }

        fn show(&mut self, why: Shown) {
            self.world.note(format!("show {why:?}"));
        }

        fn keep_off_screen(&mut self) {
            self.world.note("off screen".into());
        }

        fn step(&mut self, name: &'static str) {
            self.world.note(format!("step {name}"));
        }
    }

    /// A page whose elements appear at set times.
    struct FakePage {
        world: World,
        address: String,
        /// Selector to the time it becomes visible.
        elements: HashMap<&'static str, Duration>,
        link: Option<&'static str>,
        text: Option<(&'static str, Duration)>,
        /// The text is gone again from this time (#58).
        text_until: Option<Duration>,
        /// The page is a sign-in page until this time.
        sign_in_until: Option<Duration>,
        /// A captcha is up between these times.
        captcha: Option<(Duration, Duration)>,
        /// Calls fail until this time, as on a page that is loading.
        broken_until: Duration,
    }

    impl FakePage {
        fn new(world: &World) -> Self {
            Self {
                world: world.clone(),
                address: "about:blank".into(),
                elements: HashMap::new(),
                link: None,
                text: None,
                text_until: None,
                sign_in_until: None,
                captcha: None,
                broken_until: Duration::ZERO,
            }
        }

        fn with(mut self, css: &'static str, appears: Duration) -> Self {
            self.elements.insert(css, appears);
            self
        }

        fn now(&self) -> Duration {
            self.world.now.get()
        }

        fn check(&self) -> Result<(), PageError> {
            if self.now() < self.broken_until {
                return Err(PageError("the page is loading".into()));
            }
            Ok(())
        }
    }

    impl Page for FakePage {
        fn go_to(&mut self, address: &str) -> Result<(), PageError> {
            self.world.note(format!("go {address}"));
            self.address = address.to_string();
            Ok(())
        }

        fn look(&mut self) -> Result<Look, PageError> {
            self.check()?;
            let now = self.now();
            Ok(Look {
                address: self.address.clone(),
                password_field: self.sign_in_until.is_some_and(|until| now < until),
                captcha_height: match self.captcha {
                    Some((from, until)) if now >= from && now < until => 300.0,
                    _ => 0.0,
                },
            })
        }

        fn find(&mut self, target: &Target) -> Result<Option<Found>, PageError> {
            self.check()?;
            let visible = self
                .elements
                .get(target.css.as_str())
                .is_some_and(|appears| self.now() >= *appears);
            Ok(visible.then(|| Found {
                x: 10.0,
                y: 20.0,
                link: self.link.map(str::to_string),
            }))
        }

        fn has_text(&mut self, text: &str) -> Result<bool, PageError> {
            self.check()?;
            Ok(self
                .text
                .is_some_and(|(shown, at)| shown == text && self.now() >= at)
                && self.text_until.is_none_or(|until| self.now() < until))
        }

        fn attach(&mut self, input: &Target, file: &Path) -> Result<bool, PageError> {
            self.check()?;
            if !self.elements.contains_key(input.css.as_str()) {
                return Ok(false);
            }
            self.world
                .note(format!("attach {} to {}", file.display(), input.css));
            Ok(true)
        }

        fn click(&mut self, x: f64, y: f64) -> Result<(), PageError> {
            self.world.note(format!("click {x},{y}"));
            Ok(())
        }

        fn type_text(&mut self, text: &str) -> Result<(), PageError> {
            self.world.note(format!("type {text}"));
            Ok(())
        }

        fn leave_field(&mut self) -> Result<(), PageError> {
            self.world.note("leave field".into());
            Ok(())
        }
    }

    fn site() -> Site {
        Site::new("site", "site.example")
    }

    fn upload_flow() -> Vec<Step> {
        vec![
            Step::go_to("open", SITE),
            Step::wait_for("page", Target::css("#drop")),
            Step::attach("attach", Target::css("input[type=file]"), "clip.mp4"),
            Step::type_text("caption", Target::css("#caption"), "gg"),
            Step::click("post", Target::css("#post")),
            Step::wait_for_success("posted", vec![Sign::Element(Target::css("a.sent"))]),
        ]
    }

    fn upload_page(world: &World) -> FakePage {
        FakePage::new(world)
            .with("#drop", Duration::ZERO)
            .with("input[type=file]", Duration::ZERO)
            .with("#caption", Duration::ZERO)
            .with("#post", Duration::ZERO)
            .with("a.sent", Duration::ZERO)
    }

    fn run_with(steps: &[Step], page: &mut FakePage, world: &World) -> (Outcome, FakeHost) {
        let mut host = FakeHost {
            world: world.clone(),
            cancel_at: None,
            sleeps: Vec::new(),
        };
        let outcome = run(&site(), steps, page, &mut host);
        (outcome, host)
    }

    #[test]
    fn runs_the_steps_in_order_and_captures_the_posts_link() {
        let world = World::default();
        let mut page = upload_page(&world);
        page.link = Some("https://site.example/status/1");

        let (outcome, _) = run_with(&upload_flow(), &mut page, &world);

        assert_eq!(
            outcome,
            Outcome::Posted {
                link: Some("https://site.example/status/1".into())
            }
        );
        assert_eq!(
            world.events(),
            [
                "step open",
                &format!("go {SITE}"),
                "step page",
                "step attach",
                "attach clip.mp4 to input[type=file]",
                "step caption",
                "click 10,20",
                "type gg",
                "step post",
                "click 10,20",
                "step posted",
            ]
        );
    }

    #[test]
    fn a_field_is_left_after_it_is_typed_in_and_before_the_next_click() {
        let world = World::default();
        let mut page = upload_page(&world);
        let steps = [
            Step::type_text("caption", Target::css("#caption"), "gg"),
            Step::leave_field("save the caption"),
            Step::click("post", Target::css("#post")),
        ];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(
            world.events(),
            [
                "step caption",
                "click 10,20",
                "type gg",
                "step save the caption",
                "leave field",
                "step post",
                "click 10,20",
            ]
        );
    }

    #[test]
    fn polls_every_250_ms_until_the_element_is_there() {
        let world = World::default();
        let mut page = FakePage::new(&world).with("#late", Duration::from_millis(1100));
        let steps = [Step::click("press", Target::css("#late"))];

        let (outcome, host) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(host.sleeps, vec![Duration::from_millis(250); 5]);
        assert_eq!(world.count("click 10,20"), 1);
    }

    #[test]
    fn a_required_step_that_runs_out_of_time_hands_over_to_the_user() {
        let world = World::default();
        let mut page = FakePage::new(&world).with("#drop", Duration::ZERO);
        let steps = [
            Step::wait_for("page", Target::css("#drop")),
            Step::click("post", Target::css("#missing")),
            Step::wait_for("never reached", Target::css("#drop")),
        ];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::NeedsYou { step: "post" });
        assert_eq!(world.now.get(), secs(20));
        assert_eq!(
            world.events(),
            ["step page", "step post", "show HandOver"],
            "the window stays up for the user"
        );
    }

    #[test]
    fn each_kind_of_step_has_its_own_time_limit() {
        for (wait, limit) in [
            (Wait::Small, secs(20)),
            (Wait::PageLoad, secs(60)),
            (Wait::Upload, secs(15 * 60)),
            (Wait::User, secs(30 * 60)),
        ] {
            let world = World::default();
            let mut page = FakePage::new(&world);
            let steps = [Step::wait_for("wait", Target::css("#missing")).within(wait)];

            let (outcome, _) = run_with(&steps, &mut page, &world);

            assert_eq!(outcome, Outcome::NeedsYou { step: "wait" });
            assert_eq!(world.now.get(), limit, "{wait:?}");
        }
    }

    #[test]
    fn an_optional_step_that_runs_out_of_time_is_skipped() {
        let world = World::default();
        let mut page = FakePage::new(&world).with("#post", Duration::ZERO);
        let steps = [
            Step::click("dismiss", Target::css("#cookie-banner")).optional(),
            Step::click("post", Target::css("#post")),
        ];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(world.count("click 10,20"), 1);
    }

    #[test]
    fn a_sign_in_page_shows_the_window_and_the_post_starts_again() {
        let world = World::default();
        let mut page = upload_page(&world);
        page.sign_in_until = Some(secs(90));

        let (outcome, _) = run_with(&upload_flow(), &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(
            world.events()[..8],
            [
                "step open",
                &format!("go {SITE}"),
                "step page",
                "show SignIn",
                "step open",
                "off screen",
                &format!("go {SITE}"),
                "step page",
            ]
        );
        assert_eq!(world.count("attach clip.mp4 to input[type=file]"), 1);
        assert_eq!(world.now.get(), secs(90), "waited for the user, no longer");
    }

    #[test]
    fn a_sign_in_nobody_finishes_ends_the_post() {
        let world = World::default();
        let mut page = upload_page(&world);
        page.sign_in_until = Some(secs(24 * 60 * 60));

        let (outcome, _) = run_with(&upload_flow(), &mut page, &world);

        assert_eq!(outcome, Outcome::NotSignedIn);
        assert_eq!(world.now.get(), secs(30 * 60));
        assert_eq!(world.events().last().unwrap(), "show SignIn");
    }

    #[test]
    fn a_captcha_shows_the_window_and_stops_the_steps_clock() {
        let world = World::default();
        // The captcha stays up for two minutes, far longer than the step's
        // 20 seconds, and the element comes 10 seconds after it is solved.
        let mut page = FakePage::new(&world).with("#done", secs(135));
        page.captcha = Some((secs(5), secs(125)));
        let steps = [Step::wait_for("uploaded", Target::css("#done"))];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(
            world.events(),
            ["step uploaded", "show Captcha", "off screen"]
        );
    }

    #[test]
    fn the_time_before_a_captcha_still_counts() {
        let world = World::default();
        let mut page = FakePage::new(&world);
        page.captcha = Some((secs(15), secs(100)));
        let steps = [Step::wait_for("uploaded", Target::css("#missing"))];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::NeedsYou { step: "uploaded" });
        assert_eq!(world.now.get(), secs(105), "15 s before and 5 s after");
    }

    #[test]
    fn a_file_is_never_attached_on_another_host() {
        let world = World::default();
        let mut page = upload_page(&world);
        let steps = [
            Step::go_to("open", "https://elsewhere.example/upload"),
            Step::attach("attach", Target::css("input[type=file]"), "clip.mp4"),
        ];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::NeedsYou { step: "attach" });
        assert_eq!(world.count("attach clip.mp4 to input[type=file]"), 0);
    }

    #[test]
    fn a_step_the_user_does_keeps_the_window_on_screen_while_it_waits() {
        let world = World::default();
        let mut page = FakePage::new(&world)
            .with("#drop", Duration::ZERO)
            .with("a.sent", secs(40));
        let steps = [
            Step::wait_for("page", Target::css("#drop")),
            Step::wait_for_success("press Post", vec![Sign::Element(Target::css("a.sent"))])
                .within(Wait::User)
                .shown(),
        ];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(
            world.events(),
            ["step page", "step press Post", "show Step", "off screen"]
        );
    }

    #[test]
    fn success_is_any_one_of_the_signs() {
        let by_address = [Sign::AddressContains("/upload".into())];
        let by_text = [Sign::Text("has been uploaded".into())];
        for signs in [by_address.to_vec(), by_text.to_vec()] {
            let world = World::default();
            let mut page = FakePage::new(&world);
            page.text = Some(("has been uploaded", secs(2)));
            let mut all = vec![Sign::Element(Target::css("#missing"))];
            all.extend(signs);
            let steps = [
                Step::go_to("open", SITE),
                Step::wait_for_success("posted", all),
            ];

            let (outcome, _) = run_with(&steps, &mut page, &world);

            assert_eq!(outcome, Outcome::Posted { link: None });
        }
    }

    // The temporary link (#58).
    #[test]
    fn a_step_can_wait_until_the_page_no_longer_shows_a_text() {
        let world = World::default();
        let mut page = FakePage::new(&world).with("#link", secs(0));
        page.text = Some(("Uploading...", secs(0)));
        page.text_until = Some(secs(40));
        let steps = [
            Step::go_to("open", SITE),
            Step::wait_until_gone("upload", &["Queued", "Uploading..."]).within(Wait::Upload),
            Step::wait_for("link", Target::css("#link")),
        ];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(world.now.get(), secs(40));

        // Text that never goes hands the post over when the time is up.
        let world = World::default();
        let mut page = FakePage::new(&world);
        page.text = Some(("Uploading...", secs(0)));
        let (outcome, _) = run_with(&steps[..2], &mut page, &world);
        assert_eq!(outcome, Outcome::NeedsYou { step: "upload" });
    }

    #[test]
    fn cancelling_stops_the_post() {
        let world = World::default();
        let mut page = FakePage::new(&world);
        let steps = [Step::wait_for("uploaded", Target::css("#missing")).within(Wait::Upload)];
        let mut host = FakeHost {
            world: world.clone(),
            cancel_at: Some(secs(3)),
            sleeps: Vec::new(),
        };

        let outcome = run(&site(), &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::Cancelled);
        assert_eq!(world.now.get(), secs(3));
    }

    #[test]
    fn a_page_that_cannot_be_read_yet_is_tried_again() {
        let world = World::default();
        let mut page = upload_page(&world);
        page.broken_until = secs(2);

        let (outcome, _) = run_with(&upload_flow(), &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(world.count("attach clip.mp4 to input[type=file]"), 1);
    }

    // #56.
    #[test]
    fn a_sign_in_google_refuses_ends_the_post_at_once() {
        let world = World::default();
        let mut page = upload_page(&world);
        page.address = "https://accounts.google.com/v3/signin/rejected?rrk=46".into();
        let steps = [Step::wait_for("page", Target::css("#drop"))];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::SignInRefused);
        assert_eq!(world.now.get(), Duration::ZERO, "no waiting gets past it");
        assert_eq!(world.events(), ["step page", "show SignIn", "off screen"]);
    }

    #[test]
    fn googles_refusal_is_also_known_by_what_its_page_says() {
        let world = World::default();
        let mut page = upload_page(&world);
        // The user gives their address, and then Google refuses.
        page.address = "https://accounts.google.com/v3/signin/identifier".into();
        page.text = Some((crate::site_browser::signs::REFUSED_TEXT, secs(40)));
        let steps = [Step::wait_for("page", Target::css("#drop"))];

        let (outcome, _) = run_with(&steps, &mut page, &world);

        assert_eq!(outcome, Outcome::SignInRefused);
        assert_eq!(world.now.get(), secs(40));
    }

    #[test]
    fn those_words_on_a_sites_own_sign_in_page_are_not_googles_refusal() {
        let world = World::default();
        let mut page = upload_page(&world);
        page.sign_in_until = Some(secs(90));
        page.text = Some((crate::site_browser::signs::REFUSED_TEXT, Duration::ZERO));

        let (outcome, _) = run_with(&upload_flow(), &mut page, &world);

        assert_eq!(outcome, Outcome::Posted { link: None });
    }
}
