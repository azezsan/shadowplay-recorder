//! Instagram. `docs/apis/instagram.md` records the page flow relied on.
//!
//! The app makes the post itself: Create, Post, the file, the crop set to
//! "Original", Next twice, the caption, Share. The user presses nothing.
//!
//! Instagram keeps the caption only when its field is left, so the list
//! leaves the field after typing and presses Share only after that. A post
//! never goes out with an empty caption.

use std::time::Duration;

use super::{Limits, Listed, Post};
use crate::site_browser::steps::{Sign, Step, Target, Wait};

/// What Instagram takes. It enforces no size for a video, so no copy is
/// made smaller for it.
pub const LIMITS: Limits = Limits {
    longest: Duration::from_secs(3 * 60),
    largest: u64::MAX,
    short_side: 2160,
    frames_per_second: 60.,
};

pub const INSTAGRAM: Listed = Listed {
    name: "instagram",
    label: "Instagram",
    host: "instagram.com",
    sign_in: "https://www.instagram.com/accounts/login/",
    session_cookie: "sessionid",
    by_hand: "https://www.instagram.com/",
    limits: LIMITS,
    steps: |post| steps_at("https://www.instagram.com", post),
    confirm,
};

/// Create, in the bar at the side.
const CREATE: &str =
    r#"svg[aria-label="New post"], a[role="link"]:has(svg[aria-label="New post"])"#;
/// Post, in the menu Create opens.
const CREATE_POST: &str = r#"svg[aria-label="Post"], a[role="link"]:has(svg[aria-label="Post"])"#;
/// The file input of the "Create new post" dialog, behind its "Select from
/// computer" button.
const FILE_INPUT: &str = r#"div[role="dialog"] input[type="file"], form input[type="file"], input[type="file"][accept*="video"]"#;
/// The button on the crop screen that opens the list of shapes.
const SELECT_CROP: &str =
    r#"svg[aria-label="Select crop"], div[role="dialog"] button:has(svg[aria-label*="crop" i])"#;
/// Anything in a dialog that is pressed: found by its words.
const DIALOG_BUTTON: &str = r#"div[role="dialog"] div[role="button"], div[role="dialog"] button"#;
/// Any part of a dialog: found by its words.
const IN_DIALOG: &str = r#"div[role="dialog"] div, div[role="dialog"] span"#;
/// The caption's field on the last screen.
const CAPTION: &str = r#"div[aria-label="Write a caption..."], div[role="dialog"] div[role="textbox"][contenteditable="true"], div[role="dialog"] [contenteditable="true"]"#;
/// The tick Instagram draws once the post is shared.
const TICK: &str = r#"img[alt="Animated checkmark"]"#;

/// The step that waits for Instagram's own word that the post is shared,
/// and its name in the status line.
pub const SHARED: &str = "shared";
/// The step that makes sure the caption is in its field before Share.
pub const CAPTION_WRITTEN: &str = "caption written";

/// The step list for one post, on the site at `base`
/// (`https://www.instagram.com`; a test points it at a page on loopback).
pub fn steps_at(base: &str, post: &Post) -> Vec<Step> {
    let button = |words: &str| Target::css(DIALOG_BUTTON).with_text(words);
    // The caption's first word, which its field must show before Share is
    // pressed. A field shows spaces and line ends in its own way, so the
    // whole caption is not looked for.
    let first_word = post.caption.split_whitespace().next().unwrap_or_default();
    vec![
        Step::go_to("open Instagram", &format!("{base}/")),
        Step::click("create", Target::css(CREATE)),
        // Create opens a menu with Post in it. Where it opens the dialog
        // itself, there is nothing to press.
        Step::click("choose Post", Target::css(CREATE_POST))
            .within(Wait::Prompt)
            .optional(),
        Step::attach("attach the video", Target::css(FILE_INPUT), post.file),
        Step::wait_for("crop screen", Target::css(SELECT_CROP)),
        // An account's first video brings up a notice over the dialog.
        Step::click("reels notice", button("OK"))
            .within(Wait::Prompt)
            .optional(),
        // A video starts as a square.
        Step::click("open the crops", Target::css(SELECT_CROP)),
        Step::click("keep the original crop", button("Original")),
        Step::click("next", button("Next")),
        // A Next pressed while the screen changes is lost, so the second
        // one waits for the screen it is on. Skipped if the words changed.
        Step::wait_for(
            "edit screen",
            Target::css(IN_DIALOG).with_text("Cover photo"),
        )
        .optional(),
        Step::click("next again", button("Next")),
        Step::type_text("caption", Target::css(CAPTION), post.caption),
        Step::leave_field("save the caption"),
        Step::wait_for(CAPTION_WRITTEN, Target::css(CAPTION).with_text(first_word)),
        Step::click("share", button("Share")),
        shared().within(Wait::Upload),
    ]
}

/// Waits for Instagram's own word that the post is shared. "shared" alone
/// is not it: the reels notice says that too.
fn shared() -> Step {
    Step::wait_for_success(
        SHARED,
        vec![
            Sign::Text("has been shared".into()),
            Sign::Text("Reel shared".into()),
            Sign::Text("Post shared".into()),
            Sign::Element(Target::css(TICK)),
        ],
    )
}

/// After a hand-over the user finishes in the window, and the post still
/// counts only on the same signs.
fn confirm() -> Vec<Step> {
    vec![shared().within(Wait::User).shown()]
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use serde_json::Value;

    use super::*;
    use crate::posting::copy::plan;
    use crate::share::{Cut, Source, SourceSound, Work};
    use crate::site_browser::Site;
    use crate::site_browser::cdp::CdpPage;
    use crate::site_browser::driver::{Outcome, Shown, run};
    use crate::site_browser::steps::Action;
    use crate::site_browser::testing::{
        HeadlessBrowser, RealHost, Reply, Request, Server, test_video,
    };

    /// Mimics Instagram's "Create new post" flow as `docs/apis/instagram.md`
    /// describes it. What the page is known for is in it:
    ///
    /// - Create opens a menu with Post in it (`MENU`), or, as it once did,
    ///   the dialog itself;
    /// - a video's shape starts as a square, and "Original" is in a list
    ///   behind a button;
    /// - the first video of an account brings up "Video posts are now
    ///   shared as reels" over the dialog (`NOTICE`);
    /// - a screen takes a moment to change (`DELAY` ms), and a press of
    ///   Next in that moment is lost;
    /// - the caption is kept only when its field is left, and pressing
    ///   Share does not leave it;
    /// - a field that takes no typing (`DEAF`) stays empty.
    ///
    /// The page reports what it shared: the caption it kept, the shape, and
    /// whether its input came from real keys and real clicks.
    const PAGE: &str = r##"<!doctype html>
<html><head><meta charset="utf-8"><title>Instagram</title>
<style>
  [hidden] { display: none !important; }
  #notice { position: fixed; inset: 0; background: #000; z-index: 10; }
</style></head><body>
<nav>
  <a href="#" role="link" id="create"><svg aria-label="New post" role="img" width="24" height="24"><rect width="24" height="24"></rect></svg> Create</a>
  <div id="menu" hidden>
    <a href="#" role="link" id="menu-post"><svg aria-label="Post" role="img" width="24" height="24"><rect width="24" height="24"></rect></svg> Post</a>
  </div>
</nav>
<div role="dialog" id="dialog" hidden>
  <div>
    <div role="heading" id="title"></div>
    <div role="button" id="next" hidden>Next</div>
    <div role="button" id="share" hidden>Share</div>
  </div>
  <section id="select" hidden>
    <form><input type="file" accept="image/jpeg,image/png,video/mp4,video/quicktime" style="display: none"></form>
    <button type="button">Select from computer</button>
  </section>
  <section id="crop" hidden>
    <button type="button" id="crop-button"><svg aria-label="Select crop" role="img" width="16" height="16"><rect width="16" height="16"></rect></svg></button>
    <div id="crops" hidden>
      <div role="button" data-crop="original"><span>Original</span></div>
      <div role="button" data-crop="1:1"><span>1:1</span></div>
      <div role="button" data-crop="9:16"><span>9:16</span></div>
      <div role="button" data-crop="16:9"><span>16:9</span></div>
    </div>
  </section>
  <section id="edit" hidden><div><span>Cover photo</span> <span>Trim</span></div></section>
  <section id="details" hidden>
    <div aria-label="Write a caption..." role="textbox" contenteditable="true" style="min-height: 40px"></div>
  </section>
  <section id="sharing" hidden><span>Sharing</span></section>
  <section id="done" hidden>
    <img alt="Animated checkmark" width="96" height="96" src="data:image/gif;base64,R0lGODlhAQABAAAAACwAAAAAAQABAAACAkQBADs=">
    <span>Your reel has been shared.</span>
  </section>
</div>
<div role="dialog" id="notice" hidden>
  <h2>Video posts are now shared as reels</h2>
  <button type="button">OK</button>
</div>
<script>
  const $ = (selector) => document.querySelector(selector);
  const later = (then) => setTimeout(then, DELAY);
  const input = $('input[type=file]');
  const box = $('[role=textbox]');
  let screen = null;
  let file = null;
  let crop = '1:1';
  let kept = '';
  let trustedKeys = 0;
  let scriptedInput = false;
  let scriptedClicks = 0;
  document.addEventListener('click', (e) => { if (!e.isTrusted) scriptedClicks += 1; }, true);

  function to(id) {
    screen = id;
    for (const section of document.querySelectorAll('#dialog section')) section.hidden = section.id !== id;
    $('#title').textContent = { select: 'Create new post', crop: 'Crop', edit: 'Edit', details: 'New reel', sharing: 'Sharing', done: 'Reel shared' }[id];
    $('#next').hidden = id !== 'crop' && id !== 'edit';
    $('#share').hidden = id !== 'details';
  }
  function create() { $('#dialog').hidden = false; to('select'); }

  $('#create').addEventListener('click', (e) => {
    e.preventDefault();
    if (MENU) $('#menu').hidden = false; else later(create);
  });
  $('#menu-post').addEventListener('click', (e) => {
    e.preventDefault();
    $('#menu').hidden = true;
    later(create);
  });
  input.addEventListener('change', () => {
    file = input.files[0];
    later(() => { to('crop'); if (NOTICE) $('#notice').hidden = false; });
  });
  $('#notice button').addEventListener('click', () => { $('#notice').hidden = true; });
  $('#crop-button').addEventListener('click', () => { $('#crops').hidden = !$('#crops').hidden; });
  for (const choice of document.querySelectorAll('[data-crop]')) {
    choice.addEventListener('click', () => { crop = choice.dataset.crop; $('#crops').hidden = true; });
  }
  let changing = false;
  $('#next').addEventListener('click', () => {
    if (changing) return;
    changing = true;
    const from = screen;
    later(() => { changing = false; to(from === 'crop' ? 'edit' : 'details'); });
  });

  box.addEventListener('keydown', (e) => { if (e.isTrusted) trustedKeys += 1; });
  box.addEventListener('beforeinput', (e) => {
    if (!e.isTrusted) scriptedInput = true;
    if (DEAF) e.preventDefault();
  });
  box.addEventListener('blur', () => { kept = box.innerText; });
  // Share takes the click without taking the keyboard from the caption.
  $('#share').addEventListener('mousedown', (e) => e.preventDefault());
  $('#share').addEventListener('click', async () => {
    // What goes out is what was kept when Share was pressed.
    const caption = kept;
    to('sharing');
    await fetch('/file?name=' + encodeURIComponent(file.name), { method: 'POST', body: file });
    const report = { caption, crop, trustedKeys, scriptedInput, scriptedClicks, language: navigator.language };
    await fetch('/post', { method: 'POST', body: JSON.stringify(report) });
    later(() => to('done'));
  });
</script>
</body></html>"##;

    /// How the page of one test behaves.
    #[derive(Clone, Copy)]
    struct Mimic {
        menu: bool,
        notice: bool,
        deaf: bool,
        delay: u32,
    }

    /// Instagram as it is now, for an account's first video.
    const NOW: Mimic = Mimic {
        menu: true,
        notice: true,
        deaf: false,
        delay: 300,
    };

    fn mimic(page: Mimic) -> Server {
        let html = PAGE
            .replace("MENU", &page.menu.to_string())
            .replace("NOTICE", &page.notice.to_string())
            .replace("DEAF", &page.deaf.to_string())
            .replace("DELAY", &page.delay.to_string());
        Server::start(move |request: &Request| {
            let path = request.path.split('?').next().unwrap_or_default();
            match (request.method.as_str(), path) {
                ("GET", "/") => Reply::html(&html),
                ("POST", "/file") | ("POST", "/post") => Reply::empty(),
                _ => Reply::not_found(),
            }
        })
    }

    fn post<'a>(file: &'a Path, caption: &'a str) -> Post<'a> {
        Post { file, caption }
    }

    fn report(server: &Server) -> Value {
        let posts = server.requests("/post");
        assert_eq!(posts.len(), 1);
        serde_json::from_slice(&posts[0].body).unwrap()
    }

    #[test]
    fn instagram_takes_three_minutes_at_up_to_2160_and_no_size_is_enforced() {
        // A long 4K recording of 6 GB: only its length is held.
        let source = Source {
            bytes: 6 * 1024 * 1024 * 1024,
            length: Duration::from_secs(300),
            width: 3840,
            height: 2160,
            frames_per_second: 60.,
            sound: Some(SourceSound {
                aac: true,
                bits_per_second: 160_000,
            }),
        };
        let plan = plan(&source, true, Cut::whole(source.length), &INSTAGRAM.limits);
        assert_eq!(
            plan.cut,
            Cut {
                start: Duration::from_secs(120),
                end: Duration::from_secs(300),
            }
        );
        let Work::Encode(encode) = plan.work else {
            panic!("a part that does not start the video is re-encoded");
        };
        assert_eq!((encode.width, encode.height), (3840, 2160));
        assert_eq!(encode.frames_per_second, 60.);
        assert_eq!(encode.video_bits, 48_000_000, "12 Mb/s at 1080p, by pixels");

        // A video that already fits goes as it is, whatever its size.
        let short = Source {
            length: Duration::from_secs(170),
            ..source
        };
        let plan = plan_of(&short);
        assert_eq!(plan, Work::AsIs);
    }

    fn plan_of(source: &Source) -> Work {
        plan(source, true, Cut::whole(source.length), &INSTAGRAM.limits).work
    }

    #[test]
    fn the_real_list_starts_at_instagram_and_shows_the_window_for_nothing() {
        let steps = (INSTAGRAM.steps)(&post(Path::new("clip.mp4"), "gg wp #Deadlock"));
        assert_eq!(
            steps[0].action,
            Action::GoTo("https://www.instagram.com/".into())
        );
        assert!(steps.iter().all(|step| !step.shown), "nothing to press");
        let last = steps.last().unwrap();
        assert_eq!(last.name, SHARED);
        assert!(matches!(last.action, Action::WaitForSuccess(_)));
        assert_eq!(last.wait, Wait::Upload, "the video uploads after Share");
    }

    #[test]
    fn share_is_pressed_only_after_the_caption_is_typed_and_its_field_left() {
        let steps = (INSTAGRAM.steps)(&post(Path::new("clip.mp4"), "gg wp #Deadlock"));
        let at = |wanted: &dyn Fn(&Step) -> bool| steps.iter().position(wanted).unwrap();
        let typed = at(
            &|step| matches!(&step.action, Action::Type { text, .. } if text == "gg wp #Deadlock"),
        );
        let left = at(&|step| step.action == Action::LeaveField);
        let written = at(&|step| step.name == CAPTION_WRITTEN);
        let share = at(
            &|step| matches!(&step.action, Action::Click(target) if target.text.as_deref() == Some("Share")),
        );
        assert!(typed < left && left < written && written < share);
        for step in &steps[typed..=share] {
            assert!(
                !step.optional,
                "{}: a caption that is not kept hands the post over",
                step.name
            );
        }
    }

    #[test]
    fn a_video_is_posted_in_its_own_shape_with_its_caption() {
        let server = mimic(NOW);
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("instagram", &server.host());
        let caption = "gg wp #Deadlock #gaming";

        let steps = steps_at(&server.address(""), &post(&video, caption));
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::Posted { link: None });
        let files = server.requests("/file");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].body, std::fs::read(&video).unwrap());

        let report = report(&server);
        assert_eq!(report["caption"], caption);
        assert_eq!(report["crop"], "original");
        assert_eq!(report["scriptedInput"], false);
        assert_eq!(report["scriptedClicks"], 0);
        assert!(report["trustedKeys"].as_u64().unwrap() >= caption.len() as u64);
        assert_eq!(report["language"], "en-US");

        assert_eq!(host.window, [], "the window never came up");
        assert_eq!(*host.steps.last().unwrap(), SHARED);
    }

    #[test]
    fn the_page_keeps_no_caption_from_a_list_that_does_not_leave_the_field() {
        // The page's own rule, which the list above is written for.
        let server = mimic(NOW);
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("instagram", &server.host());

        let mut steps = steps_at(&server.address(""), &post(&video, "gg wp"));
        steps.retain(|step| step.action != Action::LeaveField);
        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(report(&server)["caption"], "");
    }

    #[test]
    fn a_caption_the_page_does_not_take_is_handed_over_and_nothing_is_shared() {
        let server = mimic(Mimic { deaf: true, ..NOW });
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("instagram", &server.host());
        let steps = steps_at(&server.address(""), &post(&video, "gg wp"));
        let written = steps
            .iter()
            .position(|step| step.name == CAPTION_WRITTEN)
            .unwrap();
        let (before, rest) = steps.split_at(written);

        assert_eq!(
            run(&site, before, &mut page, &mut host),
            Outcome::Posted { link: None }
        );
        // The step's 20 seconds pass in a few polls.
        host.hurry = Duration::from_secs(5);
        let outcome = run(&site, rest, &mut page, &mut host);

        assert_eq!(
            outcome,
            Outcome::NeedsYou {
                step: CAPTION_WRITTEN
            }
        );
        assert!(server.requests("/post").is_empty());
        assert_eq!(*host.window.last().unwrap(), Some(Shown::HandOver));
    }

    #[test]
    fn a_page_without_the_menu_or_the_reels_notice_is_posted_to_as_well() {
        let server = mimic(Mimic {
            menu: false,
            notice: false,
            delay: 0,
            ..NOW
        });
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("instagram", &server.host());
        let steps = steps_at(&server.address(""), &post(&video, "gg wp"));
        // The seconds a step that is not there is waited for pass in a few
        // polls.
        host.hurry = Duration::from_secs(5);

        let outcome = run(&site, &steps, &mut page, &mut host);

        assert_eq!(outcome, Outcome::Posted { link: None });
        let report = report(&server);
        assert_eq!(report["caption"], "gg wp");
        assert_eq!(report["crop"], "original");
        assert_eq!(report["scriptedClicks"], 0);
    }

    #[test]
    fn after_a_hand_over_the_post_counts_only_on_instagrams_own_word() {
        let steps = (INSTAGRAM.confirm)();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].name, SHARED);
        assert_eq!(steps[0].wait, Wait::User);
        assert!(steps[0].shown, "the user finishes in the window");
        let Action::WaitForSuccess(signs) = &steps[0].action else {
            panic!("not a wait for success");
        };
        assert!(signs.contains(&Sign::Text("has been shared".into())));
        assert!(signs.contains(&Sign::Element(Target::css(TICK))));
        // "Video posts are now shared as reels" is not a post.
        assert!(!signs.contains(&Sign::Text("shared".into())));
    }
}
