//! X. `docs/apis/x.md` records the page flow relied on.
//!
//! The app opens X's composer with the caption already in it, attaches the
//! video and waits for X to take it. The user presses Post. The post counts
//! only when X's own "sent" notice shows, with the link to the post in it:
//! a composer closed by hand may be a post thrown away.

use std::time::Duration;

use super::{Limits, Listed, Post, in_query};
use crate::site_browser::steps::{Sign, Step, Target, Wait};

/// What X takes from an account without Premium.
pub const LIMITS: Limits = Limits {
    longest: Duration::from_secs(140),
    largest: 512 * 1024 * 1024,
    short_side: 1080,
    frames_per_second: 60.,
};

pub const X: Listed = Listed {
    name: "x",
    label: "X",
    host: "x.com",
    sign_in: "https://x.com/i/flow/login",
    session_cookie: "auth_token",
    by_hand: "https://x.com/compose/post",
    limits: LIMITS,
    steps: |post| steps_at("https://x.com", post),
    confirm,
};

/// The box the post is written in.
const COMPOSER: &str = r#"[data-testid="tweetTextarea_0"]"#;
/// The composer's own file input, behind its media button.
const FILE_INPUT: &str = r#"input[data-testid="fileInput"]"#;
/// The video's preview in the composer.
const ATTACHED: &str = r#"[data-testid="attachments"]"#;
/// The Post button once X has taken the video. It is disabled while the
/// video uploads.
const POST_READY: &str = r#"[data-testid="tweetButton"]:not([aria-disabled="true"]):not([disabled]), [data-testid="tweetButtonInline"]:not([aria-disabled="true"]):not([disabled])"#;
/// The link in the "Your post was sent" notice.
const SENT_LINK: &str = r#"[data-testid="toast"] a[href*="/status/"]"#;

/// The step that waits for the user to press Post, and its name in the
/// status line.
pub const PRESS_POST: &str = "press Post";

/// The step list for one post, on the site at `base` (`https://x.com`; a
/// test points it at a page on loopback). The composer's address is X's
/// documented web intent.
pub fn steps_at(base: &str, post: &Post) -> Vec<Step> {
    let composer = format!("{base}/intent/tweet?text={}", in_query(post.caption));
    vec![
        Step::go_to("open the composer", &composer),
        Step::wait_for("composer", Target::css(COMPOSER)),
        Step::attach("attach the video", Target::css(FILE_INPUT), post.file),
        // The Post button is live as soon as there is text, so it says
        // nothing until the video shows in the composer.
        Step::wait_for("video attached", Target::css(ATTACHED)),
        Step::wait_for("upload", Target::css(POST_READY)).within(Wait::Upload),
        sent(),
    ]
}

/// Waits, with the window up, for X's own word that the post was sent.
fn sent() -> Step {
    Step::wait_for_success(PRESS_POST, vec![Sign::Element(Target::css(SENT_LINK))])
        .within(Wait::User)
        .shown()
}

fn confirm() -> Vec<Step> {
    vec![sent()]
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use serde_json::Value;

    use super::*;
    use crate::site_browser::Site;
    use crate::site_browser::cdp::CdpPage;
    use crate::site_browser::driver::{Outcome, Shown, run};
    use crate::site_browser::steps::Action;
    use crate::site_browser::testing::{
        HeadlessBrowser, RealHost, Reply, Request, Server, test_video,
    };

    /// Mimics X's composer as `docs/apis/x.md` describes it: the caption
    /// comes in the address, the Post button is live as soon as there is
    /// text, the video's preview shows a moment after the file is given,
    /// and the button is off while the video uploads.
    ///
    /// The user is part of the page: `PRESSES` is replaced by whether they
    /// press Post once the upload is done. Every press of the button is
    /// reported with whether it came from the driver's mouse, which it
    /// never should.
    const COMPOSER_PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Compose</title></head><body>
<div data-testid="tweetTextarea_0" contenteditable="true" style="min-height: 40px"></div>
<input type="file" data-testid="fileInput" accept="video/*" style="display: none">
<div data-testid="attachments" style="display: none">video</div>
<button data-testid="tweetButton">Post</button>
<div id="notices"></div>
<script>
  const box = document.querySelector('[data-testid=tweetTextarea_0]');
  const input = document.querySelector('[data-testid=fileInput]');
  const attached = document.querySelector('[data-testid=attachments]');
  const post = document.querySelector('[data-testid=tweetButton]');
  box.textContent = new URLSearchParams(location.search).get('text');
  let uploaded = false;
  let mousePresses = 0;
  input.addEventListener('change', () => {
    const file = input.files[0];
    setTimeout(async () => {
      attached.style.display = 'block';
      post.setAttribute('aria-disabled', 'true');
      await fetch('/file?name=' + encodeURIComponent(file.name), { method: 'POST', body: file });
      setTimeout(() => {
        post.removeAttribute('aria-disabled');
        uploaded = true;
        if (PRESSES) setTimeout(() => post.click(), 400);
      }, 500);
    }, 400);
  });
  post.addEventListener('click', async (e) => {
    if (e.isTrusted) mousePresses += 1;
    if (post.getAttribute('aria-disabled')) return;
    const report = { caption: box.innerText, uploaded, mousePresses };
    await fetch('/post', { method: 'POST', body: JSON.stringify(report) });
    document.querySelector('#notices').innerHTML =
      '<div data-testid="toast">Your post was sent. <a href="/someone/status/42">View</a></div>';
  });
</script>
</body></html>"#;

    /// X as a page on loopback, with a user who presses Post or does not.
    fn mimic(presses: Arc<AtomicBool>) -> Server {
        Server::start(move |request: &Request| {
            let path = request.path.split('?').next().unwrap_or_default();
            let presses = presses.load(Ordering::Relaxed);
            match (request.method.as_str(), path) {
                ("GET", "/intent/tweet") => {
                    Reply::html(&COMPOSER_PAGE.replace("PRESSES", &presses.to_string()))
                }
                ("POST", "/file") | ("POST", "/post") => Reply::empty(),
                _ => Reply::not_found(),
            }
        })
    }

    fn post<'a>(file: &'a Path, caption: &'a str) -> Post<'a> {
        Post { file, caption }
    }

    #[test]
    fn the_real_list_opens_xs_composer_with_the_caption_in_the_address() {
        let steps = (X.steps)(&post(Path::new("clip.mp4"), "gg wp #Deadlock"));
        assert_eq!(
            steps[0].action,
            Action::GoTo("https://x.com/intent/tweet?text=gg%20wp%20%23Deadlock".into())
        );
    }

    #[test]
    fn no_step_presses_post_and_only_the_last_shows_the_window() {
        let steps = (X.steps)(&post(Path::new("clip.mp4"), "gg"));
        assert!(
            steps
                .iter()
                .all(|step| !matches!(step.action, Action::Click(_) | Action::Type { .. })),
            "the user presses Post, and the caption comes in the address"
        );
        let shown: Vec<_> = steps.iter().filter(|step| step.shown).collect();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].name, PRESS_POST);
        assert_eq!(shown[0].wait, Wait::User);
        assert_eq!(steps.last().unwrap().name, PRESS_POST);
        assert!(steps.iter().all(|step| !step.optional));
    }

    #[test]
    fn a_video_is_attached_and_the_post_counts_on_xs_own_notice() {
        let server = mimic(Arc::new(AtomicBool::new(true)));
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("x", &server.host());
        let caption = "gg wp #Deadlock #gaming";

        let steps = steps_at(&server.address(""), &post(&video, caption));
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(
            outcome,
            Outcome::Posted {
                link: Some(server.address("/someone/status/42"))
            }
        );
        let files = server.requests("/file");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].body, std::fs::read(&video).unwrap());

        let posts = server.requests("/post");
        assert_eq!(posts.len(), 1);
        let report: Value = serde_json::from_slice(&posts[0].body).unwrap();
        assert_eq!(report["caption"], caption);
        assert_eq!(report["uploaded"], true);
        assert_eq!(report["mousePresses"], 0, "the app never presses Post");

        // The window came up for the final button and went away after.
        assert_eq!(host.window, [Some(Shown::Step), None]);
        assert_eq!(*host.steps.last().unwrap(), PRESS_POST);
    }

    #[test]
    fn a_post_the_user_never_sends_is_not_counted() {
        let server = mimic(Arc::new(AtomicBool::new(false)));
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("x", &server.host());
        let steps = steps_at(&server.address(""), &post(&video, "gg"));
        let (upload, wait_for_post) = steps.split_at(steps.len() - 1);

        assert_eq!(
            run(&site, upload, &mut page, &mut host),
            Outcome::Posted { link: None }
        );
        // The user's half hour passes in a few polls.
        host.hurry = Duration::from_secs(10 * 60);
        let outcome = run(&site, wait_for_post, &mut page, &mut host);

        assert_eq!(outcome, Outcome::NeedsYou { step: PRESS_POST });
        assert!(server.requests("/post").is_empty());
        assert_eq!(*host.window.last().unwrap(), Some(Shown::HandOver));
    }

    #[test]
    fn after_a_hand_over_the_post_still_counts_only_on_the_notice() {
        let steps = (X.confirm)();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0], sent());
    }
}
