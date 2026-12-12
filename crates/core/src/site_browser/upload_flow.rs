//! A whole post, end to end: a step list run by the driver in a real
//! browser against a page on loopback that mimics a site's upload flow.
//!
//! A site's own test (#53 to #58) has this shape: a page that mimics the
//! site, the site's step list pointed at it, and what the page received.

use std::path::Path;

use serde_json::Value;

use super::Site;
use super::cdp::CdpPage;
use super::driver::{Outcome, Shown, run};
use super::page::Page;
use super::signs::{is_captcha, is_sign_in};
use super::steps::{Sign, Step, Target, Wait};
use super::testing::{HeadlessBrowser, RealHost, Reply, Request, Server, test_video};

/// Mimics what the sites' upload pages have in common: a hidden file input
/// behind a button, a caption editor that appears with the file's name in
/// it, a Post button that is disabled until the upload ends, and a
/// confirmation with a link to the post.
///
/// The page reports how its input arrived, so the test can tell a real key
/// press and click from a script's.
const UPLOAD_PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Upload</title></head><body>
<button data-e2e="select">Select video</button>
<input type="file" accept="video/*" style="display: none">
<p class="status"></p>
<div data-e2e="caption" contenteditable="true" style="display: none; min-height: 40px"></div>
<div style="height: 3000px"></div>
<button id="post" disabled>Post</button>
<p id="result"></p>
<script>
  const input = document.querySelector('input[type=file]');
  const status = document.querySelector('.status');
  const caption = document.querySelector('[data-e2e=caption]');
  const post = document.querySelector('#post');
  let trustedKeys = 0;
  let scriptedInput = false;
  caption.addEventListener('keydown', (e) => { if (e.isTrusted) trustedKeys += 1; });
  caption.addEventListener('beforeinput', (e) => { if (!e.isTrusted) scriptedInput = true; });
  input.addEventListener('change', async () => {
    const file = input.files[0];
    caption.style.display = 'block';
    caption.textContent = file.name;
    status.textContent = 'Uploading';
    await fetch('/file?name=' + encodeURIComponent(file.name), { method: 'POST', body: file });
    setTimeout(() => { status.textContent = 'Uploaded'; post.disabled = false; }, 600);
  });
  post.addEventListener('click', async (e) => {
    const report = {
      caption: caption.innerText, trustedClick: e.isTrusted, trustedKeys, scriptedInput,
      language: navigator.language,
    };
    await fetch('/post', { method: 'POST', body: JSON.stringify(report) });
    document.querySelector('#result').innerHTML =
      'Your video has been uploaded. <a class="sent" href="/status/42">View</a>';
  });
</script>
</body></html>"#;

const SIGN_IN_PAGE: &str = r#"<!doctype html><html><body>
<form><input type="text" name="user"><input type="password" name="password"></form>
</body></html>"#;

/// A page with a captcha frame of the given height.
fn captcha_page(height: u32) -> String {
    format!(
        r#"<!doctype html><html><body><p>Check</p>
<iframe src="/frame?captcha" title="captcha" style="width: 300px; height: {height}px; border: 0"></iframe>
</body></html>"#
    )
}

fn mimic(request: &Request) -> Reply {
    let path = request.path.split('?').next().unwrap_or_default();
    match (request.method.as_str(), path) {
        ("GET", "/upload") => Reply::html(UPLOAD_PAGE),
        ("GET", "/accounts/login") | ("GET", "/home") => Reply::html(SIGN_IN_PAGE),
        ("GET", "/challenge") => Reply::html(&captcha_page(300)),
        ("GET", "/badge") => Reply::html(&captcha_page(60)),
        ("GET", "/frame") | ("GET", "/plain") => Reply::html("<p>hello</p>"),
        ("POST", "/file") | ("POST", "/post") => Reply::empty(),
        _ => Reply::not_found(),
    }
}

/// The step list for the mimic page, as a site's would be written.
fn steps(server: &Server, file: &Path, caption: &str) -> Vec<Step> {
    vec![
        Step::go_to("open the upload page", &server.address("/upload")),
        Step::wait_for("upload page", Target::css("[data-e2e=select]")),
        Step::attach("attach the video", Target::css("input[type=file]"), file),
        Step::wait_for("upload", Target::css(".status").with_text("uploaded")).within(Wait::Upload),
        Step::type_text("caption", Target::css("[data-e2e=caption]"), caption),
        Step::click("post", Target::css("button").with_text("Post")),
        Step::wait_for_success(
            "posted",
            vec![
                Sign::Element(Target::css("a[href*=\"/status/\"]")),
                Sign::Text("has been uploaded".into()),
            ],
        ),
    ]
}

#[test]
fn posts_a_generated_video_to_a_page_on_loopback() {
    let server = Server::start(mimic);
    let folder = tempfile::tempdir().unwrap();
    let video = test_video(folder.path());
    let browser = HeadlessBrowser::launch();
    let mut page = CdpPage::new(browser.page());
    let mut host = RealHost::default();
    let site = Site::new("mimic", &server.host());
    let caption = "gg wp #deadlock";

    let outcome = run(
        &site,
        &steps(&server, &video, caption),
        &mut page,
        &mut host,
    );

    assert_eq!(
        outcome,
        Outcome::Posted {
            link: Some(server.address("/status/42"))
        }
    );
    let files = server.requests("/file");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "/file?name=clip.mp4");
    assert_eq!(files[0].body, std::fs::read(&video).unwrap());

    let posts = server.requests("/post");
    assert_eq!(posts.len(), 1);
    let report: Value = serde_json::from_slice(&posts[0].body).unwrap();
    assert_eq!(report["caption"], caption, "typed over the file's name");
    assert_eq!(report["trustedClick"], true, "a real mouse event");
    assert_eq!(report["scriptedInput"], false, "typed as keyboard input");
    assert!(report["trustedKeys"].as_u64().unwrap() >= caption.len() as u64);

    // The browser itself runs in German.
    assert_eq!(report["language"], "en-US");
    let upload_page = &server.requests("/upload")[0];
    assert!(upload_page.headers["accept-language"].starts_with("en-US"));

    assert!(host.window.is_empty(), "the window never came on screen");
}

#[test]
fn a_file_is_not_attached_on_a_host_that_is_not_the_sites() {
    let server = Server::start(mimic);
    let folder = tempfile::tempdir().unwrap();
    let video = test_video(folder.path());
    let browser = HeadlessBrowser::launch();
    let mut page = CdpPage::new(browser.page());
    let mut host = RealHost::default();
    // The page is served from a port that is not the site's.
    let site = Site::new("mimic", "127.0.0.1:1");
    let open = [
        Step::go_to("open the upload page", &server.address("/upload")),
        Step::wait_for("upload page", Target::css("[data-e2e=select]")),
    ];
    let attach = [Step::attach(
        "attach the video",
        Target::css("input[type=file]"),
        &video,
    )];

    assert_eq!(
        run(&site, &open, &mut page, &mut host),
        Outcome::Posted { link: None }
    );
    // The step's 20 seconds pass in a few real polls.
    host.hurry = std::time::Duration::from_secs(5);
    let outcome = run(&site, &attach, &mut page, &mut host);

    assert_eq!(
        outcome,
        Outcome::NeedsYou {
            step: "attach the video"
        }
    );
    // The page uploads a file as soon as it has one.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(server.requests("/file").is_empty());
}

#[test]
fn recognises_a_sign_in_page_and_a_captcha_on_a_real_page() {
    let server = Server::start(mimic);
    let browser = HeadlessBrowser::launch();
    let mut page = CdpPage::new(browser.page());
    let mut look_at = |path: &str| {
        page.go_to(&server.address(path)).unwrap();
        // The address changes before the new page can be read.
        let wanted = server.address(path);
        for _ in 0..200 {
            if let Ok(look) = page.look()
                && look.address == wanted
                && page.has_text("").is_ok()
                && page
                    .find(&Target::css("body *"))
                    .is_ok_and(|found| found.is_some())
            {
                return page.look().unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{path} did not load");
    };

    let plain = look_at("/plain");
    assert!(!is_sign_in(&plain) && !is_captcha(&plain));

    assert!(is_sign_in(&look_at("/accounts/login")), "by its address");
    assert!(is_sign_in(&look_at("/home")), "by its password field");

    let challenge = look_at("/challenge");
    assert!(is_captcha(&challenge));
    assert!(!is_sign_in(&challenge));
    assert!(!is_captcha(&look_at("/badge")), "a 60 px frame is a badge");
}

#[test]
fn a_sign_in_page_brings_the_window_up_on_a_real_page() {
    // Signed out, the site sends the upload page to its sign-in page.
    let server = Server::start(|request| match request.path.as_str() {
        "/upload" => Reply::html(SIGN_IN_PAGE),
        _ => Reply::not_found(),
    });
    let browser = HeadlessBrowser::launch();
    let mut page = CdpPage::new(browser.page());
    let site = Site::new("mimic", &server.host());
    let steps = [
        Step::go_to("open the upload page", &server.address("/upload")),
        Step::wait_for("upload page", Target::css("[data-e2e=select]")),
    ];

    /// Cancels once the driver has shown the window, as a user closing it.
    #[derive(Default)]
    struct UntilShown(RealHost);
    impl super::driver::Host for UntilShown {
        fn now(&mut self) -> std::time::Duration {
            self.0.now()
        }
        fn sleep(&mut self, duration: std::time::Duration) {
            self.0.sleep(duration);
        }
        fn cancelled(&mut self) -> bool {
            !self.0.window.is_empty()
        }
        fn show(&mut self, why: Shown) {
            self.0.show(why);
        }
        fn keep_off_screen(&mut self) {
            self.0.keep_off_screen();
        }
        fn step(&mut self, name: &'static str) {
            self.0.step(name);
        }
    }
    let mut host = UntilShown::default();

    let outcome = run(&site, &steps, &mut page, &mut host);

    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(host.0.window, [Some(Shown::SignIn), None]);
}
