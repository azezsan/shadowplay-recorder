//! Streamable, where a temporary link is made. `docs/apis/streamable.md`
//! records the page flow relied on.
//!
//! The app opens Streamable's own page as a guest, gives the video to the
//! page's file input and waits for the page to show the video's link with
//! its "Uploading..." gone. Nothing is typed or pressed, and there is no
//! account: a guest's video is deleted by Streamable after two days.
//!
//! Streamable is written as a [`Listed`] so that the copy, the driver and
//! the status line treat it as they treat a site. It is not in
//! [`ALL`](super::ALL): there is no account to sign in to, so it has no
//! row on the accounts page and no caption.

use std::time::Duration;

use super::{Limits, Listed, Post};
use crate::site_browser::steps::{Sign, Step, Target, Wait};

/// What Streamable takes from a guest.
pub const LIMITS: Limits = Limits {
    longest: Duration::from_secs(10 * 60),
    largest: 250 * 1024 * 1024,
    short_side: 1080,
    frames_per_second: 60.,
};

pub const STREAMABLE: Listed = Listed {
    name: "streamable",
    label: "Streamable",
    host: "streamable.com",
    // Never opened by the app: a link needs no account.
    sign_in: "https://streamable.com/login",
    // Never looked for.
    session_cookie: "",
    by_hand: "https://streamable.com/",
    limits: LIMITS,
    steps: |post| steps_at("https://streamable.com", post),
    confirm,
};

/// The page's file inputs. They are hidden, behind its upload button.
const FILE_INPUT: &str = r#"input[type="file"]"#;
/// The uploaded video's link, as the page shows it beside "Copy Link".
const LINK: &str = "a#video-url-input, .video-url a[href]";
/// What the page says over a video that is not all there yet.
const UPLOADING: [&str; 3] = ["Upload queued", "Uploading...", "Still working..."];

/// The step that reads the link, and its name in the status line.
pub const READ_THE_LINK: &str = "read the link";

/// The step list for one link, on the site at `base`
/// (`https://streamable.com`; a test points it at a page on loopback). The
/// caption is not used: a link has none.
pub fn steps_at(base: &str, post: &Post) -> Vec<Step> {
    let mut steps = vec![
        Step::go_to("open the page", &format!("{base}/")),
        Step::attach("attach the video", Target::css(FILE_INPUT), post.file),
        // The page shows the link as soon as the upload starts.
        Step::wait_for("upload started", Target::css(LINK)).within(Wait::PageLoad),
    ];
    steps.extend(uploaded());
    steps
}

/// Waits for the page's "Uploading..." to go, then reads the link.
fn uploaded() -> [Step; 2] {
    [
        Step::wait_until_gone("upload", &UPLOADING).within(Wait::Upload),
        Step::wait_for_success(READ_THE_LINK, vec![Sign::Element(Target::css(LINK))]),
    ]
}

/// After a hand-over the user gives the video to the page themselves. The
/// link still counts only once the page shows it with the upload done.
fn confirm() -> Vec<Step> {
    let mut steps =
        vec![Step::wait_for("upload started", Target::css(LINK)).within(Wait::User)];
    steps.extend(uploaded());
    steps
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::site_browser::Site;
    use crate::site_browser::cdp::CdpPage;
    use crate::site_browser::driver::{Outcome, run};
    use crate::site_browser::steps::Action;
    use crate::site_browser::testing::{
        HeadlessBrowser, RealHost, Reply, Request, Server, test_video,
    };

    /// Mimics Streamable's page for a guest as `docs/apis/streamable.md`
    /// describes it: a hidden file input, and once a file is given, the
    /// video's link at once with "Uploading..." over the video until the
    /// file has gone up, then "Processing...". Any press of the mouse or a
    /// key from the driver is reported: there should be none.
    const PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Upload Video</title></head><body>
<div class="anon-bar">You are using Streamable as a guest. Videos expire after 2 days.</div>
<form style="display: none"><input type="file" multiple></form>
<button id="pick">Upload video</button>
<div id="videos"></div>
<script>
  const input = document.querySelector('input[type=file]');
  let touched = 0;
  for (const kind of ['mousedown', 'keydown'])
    document.addEventListener(kind, (e) => { if (e.isTrusted) touched += 1; });
  input.addEventListener('change', () => {
    const file = input.files[0];
    const link = location.origin + '/ab12cd';
    document.querySelector('#videos').innerHTML =
      '<div class="progress-overlay">Upload queued.</div>' +
      '<div class="video-url"><a id="video-url-input" href="' + link + '">' + link + '</a>' +
      '<button>Copy Link</button></div>';
    const says = document.querySelector('.progress-overlay');
    setTimeout(() => { says.textContent = 'Uploading... 12.0 Mbps'; }, 300);
    setTimeout(async () => {
      await fetch('/upload?touched=' + touched, { method: 'POST', body: file });
      says.textContent = 'Processing...';
    }, 900);
  });
</script>
</body></html>"#;

    /// Streamable as a page on loopback.
    fn mimic() -> Server {
        Server::start(|request: &Request| {
            let path = request.path.split('?').next().unwrap_or_default();
            match (request.method.as_str(), path) {
                ("GET", "/") => Reply::html(PAGE),
                ("POST", "/upload") => Reply::empty(),
                _ => Reply::not_found(),
            }
        })
    }

    fn post(file: &Path) -> Post<'_> {
        Post { file, caption: "" }
    }

    #[test]
    fn the_real_list_opens_streamables_own_page_and_presses_nothing() {
        let steps = (STREAMABLE.steps)(&post(Path::new("clip.mp4")));
        assert_eq!(
            steps[0].action,
            Action::GoTo("https://streamable.com/".into())
        );
        assert!(
            steps
                .iter()
                .all(|step| !matches!(step.action, Action::Click(_) | Action::Type { .. }))
        );
        // Nothing asks for the user, so the window never comes up by a step.
        assert!(steps.iter().all(|step| !step.shown && !step.optional));
        assert_eq!(steps.last().unwrap().name, READ_THE_LINK);
        assert!(STREAMABLE.site().allows_attach("https://streamable.com/"));
    }

    #[test]
    fn a_guest_gets_what_streamable_gives_without_an_account() {
        assert_eq!(LIMITS.longest, Duration::from_secs(600));
        assert_eq!(LIMITS.largest, 250 * 1024 * 1024);
        assert_eq!(LIMITS.short_side, 1080);
        // Streamable has no row on the accounts page and no tile as a site.
        assert!(super::super::named("streamable").is_none());
    }

    #[test]
    fn the_link_is_read_only_once_the_video_has_gone_up() {
        let server = mimic();
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("streamable", &server.host());

        let steps = steps_at(&server.address(""), &post(&video));
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(
            outcome,
            Outcome::Posted {
                link: Some(server.address("/ab12cd"))
            }
        );
        // The link showed before the upload began; the driver waited.
        let uploads = server.requests("/upload");
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].body, std::fs::read(&video).unwrap());
        assert!(uploads[0].path.ends_with("touched=0"), "nothing is pressed");
        // The window never came up.
        assert!(host.window.iter().all(Option::is_none));
        assert_eq!(*host.steps.last().unwrap(), READ_THE_LINK);
    }

    #[test]
    fn after_a_hand_over_the_link_still_waits_for_the_upload() {
        let steps = confirm();
        assert_eq!(steps[0].wait, Wait::User);
        assert_eq!(steps[1..], uploaded());
    }
}
