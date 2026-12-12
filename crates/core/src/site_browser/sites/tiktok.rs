//! TikTok. `docs/apis/tiktok.md` records the page flow relied on.
//!
//! The app opens TikTok Studio's upload page, attaches the video, types
//! the caption over the one TikTok fills in, waits until TikTok says the
//! video is uploaded and presses Post. The user presses nothing.
//!
//! TikTok's Post button is live before the upload has ended, so the list
//! never presses it on the button's word: it waits for TikTok's own
//! "Uploaded" first.

use std::time::Duration;

use super::{Limits, Listed, Post};
use crate::site_browser::steps::{Sign, Step, Target, Wait};

/// What TikTok takes. It enforces no file size.
pub const LIMITS: Limits = Limits {
    longest: Duration::from_secs(10 * 60),
    largest: u64::MAX,
    short_side: 2160,
    frames_per_second: 60.,
};

pub const TIKTOK: Listed = Listed {
    name: "tiktok",
    label: "TikTok",
    host: "tiktok.com",
    // The page that shows a QR code to scan with the phone's TikTok app.
    sign_in: "https://www.tiktok.com/login/qrcode",
    session_cookie: "sessionid",
    by_hand: "https://www.tiktok.com/tiktokstudio/upload",
    limits: LIMITS,
    steps: |post| steps_at("https://www.tiktok.com", post),
    confirm,
};

/// The step that waits for TikTok to say the video is uploaded.
pub const UPLOAD: &str = "upload";
/// The step that presses Post.
pub const PRESS_POST: &str = "press Post";

/// The file input behind the upload page's "Select video" button.
const FILE_INPUT: &str = r#"input[type="file"]"#;
/// The caption editor. It shows once TikTok has the file, already holding
/// the file's name.
const CAPTION: &str = r#"[contenteditable="true"]"#;
/// The status beside the file's name: "Uploading" with a percentage, then
/// [`UPLOADED`].
const UPLOAD_STATUS: &str = r#"[class*="info-status"]"#;
/// What the status says once TikTok has the whole video.
const UPLOADED: &str = "Uploaded";
/// The Post button, when it is not switched off.
const POST: &str = r#"[data-e2e="post_video_button"]:not([disabled]):not([aria-disabled="true"]):not([data-disabled="true"])"#;
/// Where TikTok goes after a post: the list of the account's posts.
const POSTED_ADDRESS: &str = "/tiktokstudio/content";
/// What TikTok says after a post.
const POSTED_TEXT: &str = "has been uploaded";

/// The buttons that send away what TikTok may put over the page once it
/// has the file: the offer to split a long video into parts, and news of
/// its editor. Each is named for the log.
const PROMPTS: [(&str, &str); 2] = [
    ("dismiss the split offer", "Not now"),
    ("dismiss the news", "Got it"),
];
/// The button of "Continue to post?", which TikTok asks when Post is
/// pressed before it has finished checking the video.
const POST_NOW: &str = "Post now";

/// A prompt's button.
fn prompt(button: &str) -> Target {
    Target::css("button").with_text(button)
}

/// A step that presses a prompt's button if the prompt is there.
fn dismiss(name: &'static str, button: &str) -> Step {
    Step::click(name, prompt(button))
        .within(Wait::Prompt)
        .optional()
}

/// The step list for one post, on the site at `base`
/// (`https://www.tiktok.com`; a test points it at a page on loopback).
pub fn steps_at(base: &str, post: &Post) -> Vec<Step> {
    // Twice over: one prompt may lie under another, and a press on a
    // covered button lands on what covers it.
    let prompts = || {
        PROMPTS
            .into_iter()
            .map(|(name, button)| dismiss(name, button))
    };
    let mut steps = vec![
        Step::go_to(
            "open the upload page",
            &format!("{base}/tiktokstudio/upload"),
        ),
        // The input is hidden, so there is nothing to wait for before it:
        // the step is tried until the page has loaded and has one.
        Step::attach("attach the video", Target::css(FILE_INPUT), post.file).within(Wait::PageLoad),
        Step::wait_for("video taken", Target::css(CAPTION)),
    ];
    steps.extend(prompts().chain(prompts()));
    steps.extend([
        // Typing replaces the file's name TikTok put there.
        Step::type_text("caption", Target::css(CAPTION), post.caption),
        // The Post button is live long before this; only TikTok's own
        // word says the video is all there.
        // TikTok may put its prompts over the page while it uploads too.
        Step::wait_for(UPLOAD, Target::css(UPLOAD_STATUS).with_text(UPLOADED))
            .within(Wait::Upload)
            .dismissing(PROMPTS.map(|(_, button)| prompt(button))),
        Step::click(PRESS_POST, Target::css(POST)),
        dismiss("confirm the post", POST_NOW),
        posted().within(Wait::PageLoad),
    ]);
    steps
}

/// Waits for TikTok's own signs that the video was posted.
fn posted() -> Step {
    Step::wait_for_success(
        "posted",
        vec![
            Sign::AddressContains(POSTED_ADDRESS.into()),
            Sign::Text(POSTED_TEXT.into()),
        ],
    )
}

/// After a hand-over the user presses Post, and the post still counts
/// only on TikTok's own signs.
fn confirm() -> Vec<Step> {
    vec![posted().within(Wait::User).shown()]
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use serde_json::Value;

    use super::*;
    use crate::site_browser::Site;
    use crate::site_browser::cdp::CdpPage;
    use crate::site_browser::driver::{Outcome, Shown, run};
    use crate::site_browser::signs::is_sign_in;
    use crate::site_browser::steps::Action;
    use crate::site_browser::testing::{
        HeadlessBrowser, RealHost, Reply, Request, Server, test_video,
    };

    /// Mimics TikTok Studio's upload page as `docs/apis/tiktok.md`
    /// describes it:
    ///
    /// - once a file is chosen the caption editor shows, already holding
    ///   the file's name;
    /// - the Post button is live from that moment, before the upload has
    ///   ended, and pressing it then posts all the same;
    /// - the status beside the file's name says "Uploading" and then
    ///   "Uploaded".
    ///
    /// The server replaces three words: `UPLOAD_ENDS` by whether the upload
    /// ever ends, `PROMPTS` by whether TikTok shows its prompts on the
    /// way: two that cover the page once the file is chosen ("Not now" and
    /// "Got it", the second over the first), and "Post now" in place of
    /// posting at once, and `LATE_NEWS` by whether "Got it" covers the
    /// page later, once the caption is being typed and while the upload
    /// runs.
    ///
    /// What is posted is reported with how it got there, so the test can
    /// tell the driver's keys and mouse from a script's.
    const UPLOAD_PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>TikTok Studio</title>
<style>
  .TUXModal { position: fixed; inset: 0; background: #0008; display: none; }
</style></head><body>
<button data-e2e="select_video_button">Select video</button>
<input type="file" accept="video/*" style="display: none">
<div class="info-status" style="display: none"></div>
<div data-e2e="caption_container">
  <div contenteditable="true" style="display: none; min-height: 40px"></div>
</div>
<div style="height: 2000px"></div>
<button data-e2e="post_video_button" data-disabled="true">Post</button>
<div class="TUXModal" id="split"><p>Split into multiple parts?</p><button><div>Not now</div></button></div>
<div class="TUXModal" id="news"><p>New editing features</p><button>Got it</button></div>
<div class="TUXModal" id="sure"><p>Continue to post?</p><button><div>Post now</div></button></div>
<script>
  const input = document.querySelector('input[type=file]');
  const status = document.querySelector('.info-status');
  const caption = document.querySelector('[contenteditable]');
  const post = document.querySelector('[data-e2e=post_video_button]');
  const modal = (id) => document.querySelector('#' + id);
  let uploaded = false;
  let trustedKeys = 0;
  let scriptedInput = false;
  let trustedClicks = 0;
  let dismissed = [];
  caption.addEventListener('keydown', (e) => { if (e.isTrusted) trustedKeys += 1; });
  caption.addEventListener('beforeinput', (e) => { if (!e.isTrusted) scriptedInput = true; });
  input.addEventListener('change', async () => {
    const file = input.files[0];
    caption.style.display = 'block';
    caption.textContent = file.name;
    status.style.display = 'block';
    status.textContent = 'Uploading 0%';
    post.removeAttribute('data-disabled');
    if (PROMPTS) {
      modal('split').style.display = 'block';
      modal('news').style.display = 'block';
    }
    await fetch('/file?name=' + encodeURIComponent(file.name), { method: 'POST', body: file });
    if (UPLOAD_ENDS && !LATE_NEWS) setTimeout(finish, 1500);
  });
  const finish = () => {
    status.className = 'info-status success';
    status.textContent = 'Uploaded (1.2MB)';
    uploaded = true;
  };
  let typing = false;
  caption.addEventListener('keydown', () => {
    if (!LATE_NEWS || typing) return;
    typing = true;
    setTimeout(() => { modal('news').style.display = 'block'; }, 300);
    if (UPLOAD_ENDS) setTimeout(finish, 1500);
  });
  for (const id of ['split', 'news']) {
    modal(id).querySelector('button').addEventListener('click', (e) => {
      if (!e.isTrusted) return;
      dismissed.push(id);
      modal(id).style.display = 'none';
    });
  }
  const send = async () => {
    const report = {
      caption: caption.innerText, uploaded, trustedKeys, scriptedInput, trustedClicks, dismissed,
    };
    await fetch('/post', { method: 'POST', body: JSON.stringify(report) });
    location.href = '/tiktokstudio/content';
  };
  post.addEventListener('click', (e) => {
    if (post.getAttribute('data-disabled')) return;
    // A press on a covered button lands on what covers it.
    const covers = document.elementFromPoint(e.clientX, e.clientY);
    if (e.isTrusted && covers !== post && !post.contains(covers)) return;
    if (e.isTrusted) trustedClicks += 1;
    if (PROMPTS) modal('sure').style.display = 'block'; else send();
  });
  modal('sure').querySelector('button').addEventListener('click', (e) => {
    if (!e.isTrusted) return;
    dismissed.push('sure');
    send();
  });
</script>
</body></html>"#;

    const CONTENT_PAGE: &str = r#"<!doctype html><html><body>
<h1>Posts</h1><p>Your video has been uploaded.</p></body></html>"#;

    /// How the mimicked TikTok behaves.
    #[derive(Clone, Copy)]
    struct Mimic {
        upload_ends: bool,
        prompts: bool,
        late_news: bool,
    }

    const PLAIN: Mimic = Mimic {
        upload_ends: true,
        prompts: false,
        late_news: false,
    };

    fn mimic(how: Mimic) -> Server {
        Server::start(move |request: &Request| {
            let path = request.path.split('?').next().unwrap_or_default();
            match (request.method.as_str(), path) {
                ("GET", "/tiktokstudio/upload") => Reply::html(
                    &UPLOAD_PAGE
                        .replace("UPLOAD_ENDS", &how.upload_ends.to_string())
                        .replace("PROMPTS", &how.prompts.to_string())
                        .replace("LATE_NEWS", &how.late_news.to_string()),
                ),
                ("GET", "/tiktokstudio/content") => Reply::html(CONTENT_PAGE),
                ("POST", "/file") | ("POST", "/post") => Reply::empty(),
                _ => Reply::not_found(),
            }
        })
    }

    fn post<'a>(file: &'a Path, caption: &'a str) -> Post<'a> {
        Post { file, caption }
    }

    /// A host for which a prompt's few seconds pass in a few looks.
    fn host() -> RealHost {
        let mut host = RealHost::default();
        host.hurry = Duration::from_millis(750);
        host
    }

    #[test]
    fn the_real_list_starts_at_tiktok_studios_upload_page() {
        let steps = (TIKTOK.steps)(&post(Path::new("clip.mp4"), "gg"));
        assert_eq!(
            steps[0].action,
            Action::GoTo("https://www.tiktok.com/tiktokstudio/upload".into())
        );
        assert!(TIKTOK.site().allows_attach(TIKTOK.by_hand));
    }

    #[test]
    fn a_video_is_posted_with_its_caption_and_nothing_for_the_user_to_press() {
        let server = mimic(PLAIN);
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = host();
        let site = Site::new("tiktok", &server.host());
        let caption = "gg wp #Deadlock #gaming";

        let steps = steps_at(&server.address(""), &post(&video, caption));
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::Posted { link: None });
        let files = server.requests("/file");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].body, std::fs::read(&video).unwrap());

        let posts = server.requests("/post");
        assert_eq!(posts.len(), 1);
        let report: Value = serde_json::from_slice(&posts[0].body).unwrap();
        assert_eq!(report["caption"], caption, "typed over the file's name");
        assert_eq!(report["scriptedInput"], false, "typed as keyboard input");
        assert!(report["trustedKeys"].as_u64().unwrap() >= caption.len() as u64);
        assert_eq!(report["trustedClicks"], 1, "Post pressed once, by mouse");
        assert_eq!(report["uploaded"], true);

        assert!(host.window.is_empty(), "the window never came on screen");
    }

    #[test]
    fn the_post_never_goes_out_before_the_upload_has_finished() {
        // TikTok's Post button is live all along, and the upload never ends.
        let server = mimic(Mimic {
            upload_ends: false,
            ..PLAIN
        });
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        // The upload's quarter of an hour passes in a few looks.
        host.hurry = Duration::from_secs(5 * 60);
        let site = Site::new("tiktok", &server.host());

        let steps = steps_at(&server.address(""), &post(&video, "gg"));
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::NeedsYou { step: UPLOAD });
        assert_eq!(server.requests("/file").len(), 1, "the video was given");
        assert!(server.requests("/post").is_empty(), "and never posted");
        assert_eq!(*host.window.last().unwrap(), Some(Shown::HandOver));
    }

    #[test]
    fn post_is_pressed_only_after_tiktok_said_uploaded() {
        let steps = (TIKTOK.steps)(&post(Path::new("clip.mp4"), "gg"));
        let at = |name: &str| steps.iter().position(|step| step.name == name).unwrap();
        assert!(at(UPLOAD) < at(PRESS_POST));
        assert_eq!(steps[at(UPLOAD)].wait, Wait::Upload);
        assert!(!steps[at(UPLOAD)].optional && !steps[at(PRESS_POST)].optional);
        // Nothing in the list is the user's to do.
        assert!(steps.iter().all(|step| !step.shown));
    }

    #[test]
    fn after_a_hand_over_the_post_counts_only_on_tiktoks_own_signs() {
        let steps = (TIKTOK.confirm)();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].wait, Wait::User);
        assert_eq!(
            steps[0].action,
            Action::WaitForSuccess(vec![
                Sign::AddressContains("/tiktokstudio/content".into()),
                Sign::Text("has been uploaded".into()),
            ])
        );
    }

    #[test]
    fn the_sign_in_is_tiktoks_qr_code_page_and_the_driver_knows_it() {
        assert_eq!(TIKTOK.sign_in, "https://www.tiktok.com/login/qrcode");
        assert_eq!(TIKTOK.session_cookie, "sessionid");
        // A signed-out visitor to the upload page is sent to a login page.
        let look = crate::site_browser::page::Look {
            address: "https://www.tiktok.com/login?redirect_url=x".into(),
            ..Default::default()
        };
        assert!(is_sign_in(&look));
    }

    #[test]
    fn prompts_tiktok_shows_on_the_way_are_dismissed() {
        // Two prompts cover the page once the file is chosen, the news
        // over the split offer, and Post asks "Continue to post?" before
        // it posts.
        let server = mimic(Mimic {
            prompts: true,
            ..PLAIN
        });
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = host();
        let site = Site::new("tiktok", &server.host());
        let caption = "gg wp";

        let steps = steps_at(&server.address(""), &post(&video, caption));
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::Posted { link: None });
        let posts = server.requests("/post");
        assert_eq!(posts.len(), 1);
        let report: Value = serde_json::from_slice(&posts[0].body).unwrap();
        assert_eq!(
            report["dismissed"],
            serde_json::json!(["news", "split", "sure"])
        );
        assert_eq!(report["caption"], caption);
        assert_eq!(report["uploaded"], true);
        assert!(host.window.is_empty(), "the user was never needed");
    }

    #[test]
    fn a_prompt_that_covers_the_page_while_the_upload_runs_is_dismissed() {
        let server = mimic(Mimic {
            late_news: true,
            ..PLAIN
        });
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = host();
        let site = Site::new("tiktok", &server.host());

        let steps = steps_at(&server.address(""), &post(&video, "gg"));
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::Posted { link: None });
        let posts = server.requests("/post");
        assert_eq!(posts.len(), 1);
        let report: Value = serde_json::from_slice(&posts[0].body).unwrap();
        assert_eq!(report["dismissed"], serde_json::json!(["news"]));
        assert_eq!(report["uploaded"], true);
    }

    #[test]
    fn a_prompt_that_never_shows_costs_seconds_and_never_the_post() {
        let steps = (TIKTOK.steps)(&post(Path::new("clip.mp4"), "gg"));
        let prompts: Vec<_> = steps.iter().filter(|step| step.optional).collect();
        assert_eq!(prompts.len(), 5);
        for prompt in prompts {
            assert!(matches!(prompt.action, Action::Click(_)), "{}", prompt.name);
            assert!(prompt.wait.timeout() <= Duration::from_secs(5));
        }
    }
}
