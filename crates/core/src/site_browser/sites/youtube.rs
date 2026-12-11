//! YouTube. `docs/apis/youtube.md` records the page flow relied on.
//!
//! The app opens YouTube's upload page, attaches the video and writes the
//! title from the caption. The user chooses the audience and the
//! visibility and presses Publish. The post counts only when Studio's own
//! dialog shows the video's link: an upload dialog closed by hand leaves a
//! draft, which is not a post.
//!
//! YouTube signs in through Google, which may refuse to sign in inside an
//! app's own browser. The driver knows that page (`signs::is_refused`) and
//! ends the post with it; the app then hands the video to the user's own
//! browser.

use std::time::Duration;

use super::{Limits, Listed, Post};
use crate::site_browser::steps::{Sign, Step, Target, Wait};

/// What YouTube takes from an account that has not been verified by phone.
/// It names no largest file below 256 GB.
pub const LIMITS: Limits = Limits {
    longest: Duration::from_secs(15 * 60),
    largest: 256 * 1024 * 1024 * 1024,
    short_side: 2160,
    frames_per_second: 60.,
};

pub const YOUTUBE: Listed = Listed {
    name: "youtube",
    label: "YouTube",
    host: "youtube.com",
    // Studio is only for the signed in: a visitor is sent to Google's
    // sign-in and comes back here.
    sign_in: "https://studio.youtube.com/",
    session_cookie: "LOGIN_INFO",
    by_hand: "https://www.youtube.com/upload",
    limits: LIMITS,
    steps: |post| steps_at("https://www.youtube.com", post),
    confirm,
};

/// The most a title holds, counted as YouTube counts: in UTF-16 units.
pub const TITLE_LENGTH: usize = 100;

/// The part of the upload dialog that takes the file, shown before one is
/// chosen.
const FILE_PICKER: &str = "ytcp-uploads-file-picker";
/// The file input behind the dialog's "Select files" button.
const FILE_INPUT: &str =
    r#"ytcp-uploads-file-picker input[type="file"], input[type="file"][name="Filedata"]"#;
/// The title's box in the details of the upload. YouTube fills it with the
/// file's name.
const TITLE: &str = "#title-textarea #textbox";
/// The video's link in the dialog Studio shows once the video is
/// published, saved or scheduled. The upload dialog shows the link too,
/// while nothing is published yet: only the one in this dialog counts.
const PUBLISHED_LINK: &str =
    r#"ytcp-video-share-dialog a#share-url, ytcp-video-share-dialog a[href*="youtu"]"#;

/// The step that waits for the user to publish, and its name in the
/// status line.
pub const PUBLISH: &str = "press Publish";
/// What the status line asks of the user while that step waits.
pub const LAST_STEP: &str = "Choose the audience and the visibility and press Publish there.";
/// What the share panel says under the main button with YouTube chosen.
pub const NOTE: &str = "The video is put in YouTube's own page with its title. You choose the \
                        audience and the visibility and press Publish there.";

/// The title a caption makes: one line, without `<` and `>`, which YouTube
/// refuses, and at most [`TITLE_LENGTH`] long. Empty for a caption with
/// nothing in it; YouTube's own title, the file's name, then stays.
pub fn title(caption: &str) -> String {
    let allowed: String = caption
        .chars()
        .filter(|c| !matches!(c, '<' | '>'))
        .collect();
    let one_line = allowed.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut title = String::new();
    let mut length = 0;
    for c in one_line.chars() {
        length += c.len_utf16();
        if length > TITLE_LENGTH {
            break;
        }
        title.push(c);
    }
    title.trim_end().to_string()
}

/// The step list for one post, on the site at `base`
/// (`https://www.youtube.com`; a test points it at a page on loopback).
pub fn steps_at(base: &str, post: &Post) -> Vec<Step> {
    let title = title(post.caption);
    let mut steps = vec![
        Step::go_to("open the upload page", &format!("{base}/upload")),
        // The address leads through Studio, which takes its time.
        Step::wait_for("upload page", Target::css(FILE_PICKER)).within(Wait::PageLoad),
        Step::attach("attach the video", Target::css(FILE_INPUT), post.file),
        Step::wait_for("details", Target::css(TITLE)).within(Wait::PageLoad),
    ];
    if !title.is_empty() {
        steps.push(Step::type_text("title", Target::css(TITLE), &title));
    }
    steps.push(published());
    steps
}

/// Waits, with the window up, for Studio's own word that the video is
/// published. The video uploads meanwhile.
fn published() -> Step {
    Step::wait_for_success(PUBLISH, vec![Sign::Element(Target::css(PUBLISHED_LINK))])
        .within(Wait::User)
        .shown()
}

fn confirm() -> Vec<Step> {
    vec![published()]
}

// ---- Vertical 9:16 (#67) ----

/// The longest 9:16 video YouTube takes as a Short.
pub const SHORTS_LONGEST: Duration = Duration::from_secs(3 * 60);
/// What marks a video as a Short in its title.
pub const SHORTS: &str = "#Shorts";

/// The caption of a 9:16 post to YouTube: one whose [`title`] ends with
/// [`SHORTS`], shortened to leave it room. A caption whose title already
/// says it is left as it is.
pub fn shorts_caption(caption: &str) -> String {
    let title = title(caption);
    if title.to_lowercase().contains(&SHORTS.to_lowercase()) {
        return caption.to_string();
    }
    let room = TITLE_LENGTH - SHORTS.len() - 1;
    let mut kept = String::new();
    let mut length = 0;
    for c in title.chars() {
        length += c.len_utf16();
        if length > room {
            break;
        }
        kept.push(c);
    }
    match kept.trim_end() {
        "" => SHORTS.to_string(),
        kept => format!("{kept} {SHORTS}"),
    }
}

#[cfg(test)]
mod shorts_tests {
    use super::*;

    #[test]
    fn a_vertical_posts_title_ends_with_shorts() {
        assert_eq!(
            title(&shorts_caption("Ace #deadlock")),
            "Ace #deadlock #Shorts"
        );
        assert_eq!(title(&shorts_caption("")), "#Shorts");
        // A title that says it already is left alone.
        assert_eq!(shorts_caption("Ace #shorts"), "Ace #shorts");
    }

    #[test]
    fn a_long_caption_is_shortened_to_leave_room_for_shorts() {
        let long = "word ".repeat(40);
        let shorts = title(&shorts_caption(&long));
        assert!(shorts.ends_with(" #Shorts"), "{shorts}");
        assert!(shorts.encode_utf16().count() <= TITLE_LENGTH);
    }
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
    use crate::site_browser::steps::Action;
    use crate::site_browser::testing::{
        HeadlessBrowser, RealHost, Reply, Request, Server, test_video,
    };

    /// Mimics Studio's upload dialog as `docs/apis/youtube.md` describes
    /// it: a hidden file input in the file picker; once a file is chosen,
    /// the details with the title's box, filled with the file's name; the
    /// video's link beside them from the start; and, once the user
    /// publishes, the share dialog with the link again.
    ///
    /// The user is part of the page: `PRESSES` is replaced by whether they
    /// press Publish, which they do once the video is up and the title has
    /// been left alone for a moment. The page reports how the title
    /// arrived and every press of Publish that came from the driver's
    /// mouse, which none should.
    const UPLOAD_PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><title>Channel content</title></head><body>
<ytcp-uploads-dialog>
  <ytcp-uploads-file-picker id="picker" style="display: block">
    <button id="select-files-button">Select files</button>
    <input type="file" name="Filedata" style="display: none">
  </ytcp-uploads-file-picker>
  <div id="details" style="display: none">
    <ytcp-social-suggestions-textbox id="title-textarea">
      <div id="textbox" contenteditable="true" style="min-height: 30px"></div>
    </ytcp-social-suggestions-textbox>
    <span class="video-url-fadeable"><a href="/draft-link">the video's link</a></span>
    <button id="done-button">Publish</button>
  </div>
</ytcp-uploads-dialog>
<div id="dialogs"></div>
<script>
  const input = document.querySelector('input[type=file]');
  const title = document.querySelector('#title-textarea #textbox');
  const publish = document.querySelector('#done-button');
  let uploaded = false, published = false;
  let trustedKeys = 0, lastKey = 0, scriptedInput = false, mousePresses = 0;
  title.addEventListener('keydown', (e) => {
    if (e.isTrusted) { trustedKeys += 1; lastKey = Date.now(); }
  });
  title.addEventListener('beforeinput', (e) => { if (!e.isTrusted) scriptedInput = true; });
  input.addEventListener('change', () => {
    const file = input.files[0];
    setTimeout(async () => {
      document.querySelector('#picker').style.display = 'none';
      document.querySelector('#details').style.display = 'block';
      title.textContent = file.name.replace(/\.[^.]*$/, '');
      await fetch('/file?name=' + encodeURIComponent(file.name), { method: 'POST', body: file });
      setTimeout(() => { uploaded = true; }, 300);
    }, 300);
  });
  if (PRESSES) setInterval(() => {
    if (uploaded && !published && trustedKeys > 0 && Date.now() - lastKey > 700) publish.click();
  }, 100);
  publish.addEventListener('click', async (e) => {
    if (e.isTrusted) mousePresses += 1;
    if (published) return;
    published = true;
    const report = { title: title.innerText, uploaded, trustedKeys, scriptedInput, mousePresses };
    await fetch('/publish', { method: 'POST', body: JSON.stringify(report) });
    document.querySelector('#dialogs').innerHTML =
      '<ytcp-video-share-dialog><h1>Video published</h1>' +
      '<a id="share-url" href="/published-link">the video\'s link</a></ytcp-video-share-dialog>';
  });
</script>
</body></html>"#;

    /// YouTube as a page on loopback, with a user who presses Publish or
    /// does not.
    fn mimic(presses: bool) -> Server {
        Server::start(move |request: &Request| {
            let path = request.path.split('?').next().unwrap_or_default();
            match (request.method.as_str(), path) {
                ("GET", "/upload") => {
                    Reply::html(&UPLOAD_PAGE.replace("PRESSES", &presses.to_string()))
                }
                ("POST", "/file") | ("POST", "/publish") => Reply::empty(),
                _ => Reply::not_found(),
            }
        })
    }

    fn post<'a>(file: &'a Path, caption: &'a str) -> Post<'a> {
        Post { file, caption }
    }

    #[test]
    fn a_title_is_the_caption_on_one_line_without_angle_brackets() {
        assert_eq!(title("gg wp #Deadlock #gaming"), "gg wp #Deadlock #gaming");
        assert_eq!(
            title("  1 > 0,\n<b>what</b> a\tround  "),
            "1 0, bwhat/b a round"
        );
        assert_eq!(title(""), "");
        assert_eq!(title(" <>\n"), "");
    }

    #[test]
    fn a_title_is_at_most_100_characters_as_youtube_counts_them() {
        let long = "abcdefghi ".repeat(12);
        let cut = title(&long);
        // Ten times the ten, less the space the cut left at the end.
        assert_eq!(cut, "abcdefghi ".repeat(10).trim_end());
        assert_eq!(cut.len(), 99);
        assert_eq!(title(&"a".repeat(100)).len(), 100);
        assert_eq!(title(&"a".repeat(101)).len(), 100);
        // YouTube counts a character outside the basic plane as two, and
        // none is cut in half: 49 of them and one letter are 99.
        let faces = format!("a{}", "😀".repeat(60));
        let cut = title(&faces);
        assert_eq!(cut.chars().count(), 50);
        assert_eq!(cut.encode_utf16().count(), 99);
    }

    #[test]
    fn the_real_list_opens_youtubes_upload_page_and_types_the_title() {
        let caption = format!("what a <round> {}", "x".repeat(120));
        let steps = (YOUTUBE.steps)(&post(Path::new("clip.mp4"), &caption));
        assert_eq!(
            steps[0].action,
            Action::GoTo("https://www.youtube.com/upload".into())
        );
        let typed: Vec<_> = steps
            .iter()
            .filter_map(|step| match &step.action {
                Action::Type { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(typed, [format!("what a round {}", "x".repeat(87))]);
    }

    #[test]
    fn a_caption_with_nothing_in_it_leaves_youtubes_own_title() {
        let steps = (YOUTUBE.steps)(&post(Path::new("clip.mp4"), " \n"));
        assert!(
            steps
                .iter()
                .all(|step| !matches!(step.action, Action::Type { .. }))
        );
        assert_eq!(steps.last().unwrap().name, PUBLISH);
    }

    #[test]
    fn no_step_clicks_and_only_the_last_shows_the_window() {
        let steps = (YOUTUBE.steps)(&post(Path::new("clip.mp4"), "gg"));
        assert!(
            steps
                .iter()
                .all(|step| !matches!(step.action, Action::Click(_))),
            "the user chooses the audience and the visibility and presses Publish"
        );
        let shown: Vec<_> = steps.iter().filter(|step| step.shown).collect();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].name, PUBLISH);
        assert_eq!(shown[0].wait, Wait::User);
        assert_eq!(steps.last().unwrap().name, PUBLISH);
        assert!(steps.iter().all(|step| !step.optional));
    }

    #[test]
    fn what_youtube_takes_is_the_sharing_references() {
        assert_eq!(LIMITS.longest, Duration::from_secs(900));
        assert_eq!(LIMITS.short_side, 2160);
        assert_eq!(LIMITS.frames_per_second, 60.);
    }

    #[test]
    fn a_video_is_attached_its_title_typed_and_the_post_counts_on_studios_dialog() {
        let server = mimic(true);
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("youtube", &server.host());
        let caption = "what a <round>\n#Deadlock #gaming";

        let steps = steps_at(&server.address(""), &post(&video, caption));
        let outcome = run(&site, &steps, &mut page, &mut host);

        // The link is the share dialog's, not the one the upload dialog
        // shows before anything is published.
        assert_eq!(
            outcome,
            Outcome::Posted {
                link: Some(server.address("/published-link"))
            }
        );
        let files = server.requests("/file");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].body, std::fs::read(&video).unwrap());

        let published = server.requests("/publish");
        assert_eq!(published.len(), 1);
        let report: Value = serde_json::from_slice(&published[0].body).unwrap();
        // The file's name YouTube put there is gone.
        assert_eq!(report["title"], "what a round #Deadlock #gaming");
        assert_eq!(report["uploaded"], true);
        assert!(report["trustedKeys"].as_u64().unwrap() >= 30, "{report}");
        assert_eq!(report["scriptedInput"], false);
        assert_eq!(report["mousePresses"], 0, "the app never presses Publish");

        // The window came up for the user's part and went away after.
        assert_eq!(host.window, [Some(Shown::Step), None]);
        assert_eq!(*host.steps.last().unwrap(), PUBLISH);
    }

    #[test]
    fn a_video_the_user_never_publishes_is_not_counted() {
        let server = mimic(false);
        let folder = tempfile::tempdir().unwrap();
        let video = test_video(folder.path());
        let browser = HeadlessBrowser::launch();
        let mut page = CdpPage::new(browser.page());
        let mut host = RealHost::default();
        let site = Site::new("youtube", &server.host());
        let steps = steps_at(&server.address(""), &post(&video, "gg"));
        let (upload, wait_for_publish) = steps.split_at(steps.len() - 1);

        assert_eq!(
            run(&site, upload, &mut page, &mut host),
            Outcome::Posted { link: None }
        );
        // The user's half hour passes in a few polls. The link beside the
        // details is there all along and is not Studio's word.
        host.hurry = Duration::from_secs(10 * 60);
        let outcome = run(&site, wait_for_publish, &mut page, &mut host);

        assert_eq!(outcome, Outcome::NeedsYou { step: PUBLISH });
        assert!(server.requests("/publish").is_empty());
        assert_eq!(*host.window.last().unwrap(), Some(Shown::HandOver));
    }

    #[test]
    fn after_a_hand_over_the_post_still_counts_only_on_studios_dialog() {
        let steps = (YOUTUBE.confirm)();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0], published());
    }
}
