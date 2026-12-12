//! The temporary link: a part of a video uploaded to Streamable as a
//! guest, whose link is pasted where the file itself is too big to send.
//!
//! - The step list is `site_browser::sites::streamable`, and what a guest
//!   may upload is its `LIMITS`. The copy is planned as a site's is
//!   (`posting::copy::plan`) and kept where a site's is.
//! - [`address`] is the check a link read from Streamable's page must
//!   pass before it is copied, shown or remembered.
//! - [`Link`] is a link with the time Streamable deletes the video, which
//!   is [`GOOD_FOR`] after the upload. Streamable does not say when: the
//!   app counts from the moment it read the link. The library's index
//!   remembers the links (`library::Index::keep_link`), so that the same
//!   part of the same video is offered its live link again.
//! - [`text`] is the status line of an upload.
//!
//! A link is never logged: whoever has it can watch the video.

use std::time::{Duration, SystemTime};

use crate::posting::stage::{HELD_BACK, NotPosted, Stage};
use crate::site_browser::driver::Shown;

/// How long Streamable keeps a guest's video.
pub const GOOD_FOR: Duration = Duration::from_secs(2 * 24 * 60 * 60);
/// The tile's name.
pub const TILE: &str = "Temporary link";
/// The note under the tile: where the video goes and who can watch it.
pub const NOTE: &str = "The video is uploaded to Streamable. Anyone with the link can watch \
                        it. The link stops working after 2 days.";
/// The main button once the tile is chosen.
pub const UPLOAD: &str = "Upload and copy link";
/// The button that copies a link that is there.
pub const COPY: &str = "Copy the link";
/// Said once the link is on the clipboard.
pub const COPIED: &str = "Link copied. It expires in 2 days.";
/// Said when the link was made and not copied: the panel was closed.
pub const READY: &str = "The link is ready. It expires in 2 days.";
/// Send to phone's way out when the phone's page did not open.
pub const FOR_PHONE: &str = "Didn't open? Open it with a link (2 days)";

/// The host a link is on.
const HOST: &str = "streamable.com";
/// A video's id is this many letters and digits at most.
const LONGEST_ID: usize = 32;
/// Pages of Streamable's own, which are not videos.
const NOT_VIDEOS: [&str; 12] = [
    "login",
    "signup",
    "pricing",
    "terms",
    "privacy",
    "blog",
    "clipper",
    "upload",
    "settings",
    "documentation",
    "about",
    "contact",
];

/// A link to an uploaded video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// `https://streamable.com/<id>`.
    pub address: String,
    /// When Streamable deletes the video.
    pub expires: SystemTime,
}

impl Link {
    /// The link read at `now`.
    pub fn made(address: String, now: SystemTime) -> Self {
        Self {
            address,
            expires: now + GOOD_FOR,
        }
    }

    /// How long the link still works, or `None` once it does not.
    pub fn left(&self, now: SystemTime) -> Option<Duration> {
        self.expires
            .duration_since(now)
            .ok()
            .filter(|left| !left.is_zero())
    }
}

/// The video's link, if `found` on Streamable's page is one: exactly
/// `https://streamable.com/<id>`, the id letters and digits. Anything else
/// the page showed is not copied anywhere.
pub fn address(found: &str) -> Option<String> {
    address_on(found, "https", HOST)
}

/// As [`address`], for Streamable at another scheme and host: a test's
/// page on loopback.
pub fn address_on(found: &str, scheme: &str, host: &str) -> Option<String> {
    let rest = found.strip_prefix(scheme)?.strip_prefix("://")?;
    let (authority, path) = rest.split_once('/')?;
    let authority = authority.to_ascii_lowercase();
    if authority != host && authority.strip_prefix("www.") != Some(host) {
        return None;
    }
    let id = path.split(['?', '#']).next().unwrap_or_default();
    let is_id = !id.is_empty()
        && id.len() <= LONGEST_ID
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && !NOT_VIDEOS.contains(&id.to_ascii_lowercase().as_str());
    is_id.then(|| format!("{scheme}://{host}/{id}"))
}

/// How long a link still works, in words: `1 day 3 hours`, `5 hours`,
/// `42 minutes`.
pub fn left_text(left: Duration) -> String {
    let count = |n: u64, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let minutes = left.as_secs() / 60;
    let (days, hours) = (minutes / (24 * 60), minutes / 60 % 24);
    match (days, hours) {
        (0, 0) if minutes == 0 => "less than a minute".to_string(),
        (0, 0) => count(minutes, "minute"),
        (0, hours) => count(hours, "hour"),
        (days, 0) => count(days, "day"),
        (days, hours) => format!("{} {}", count(days, "day"), count(hours, "hour")),
    }
}

/// What the panel says of a part that already has a live link.
pub fn offer_text(left: Duration) -> String {
    format!(
        "This part already has a link. It works for {} more.",
        left_text(left)
    )
}

/// The status line of an upload for a link. `copied` says the finished
/// link is on the clipboard; `held_back` that Streamable's window is
/// wanted and kept away because a game is running.
pub fn text(stage: &Stage, copied: bool, held_back: bool) -> String {
    const SITE: &str = "Streamable";
    let text = match stage {
        Stage::Preparing { percent } => {
            return format!("Preparing the video for the link: {percent}%");
        }
        Stage::Step { name } => return format!("Uploading to {SITE}: {name}"),
        // #57: an upload for a link is one file, made at once; it never
        // waits for another.
        Stage::Waiting => return "Waiting to prepare the video for the link.".to_string(),
        Stage::Posted { .. } if copied => return COPIED.to_string(),
        Stage::Posted { .. } => return READY.to_string(),
        Stage::Cancelled => return "The link was cancelled.".to_string(),
        Stage::NotPosted(why) => {
            return match why {
                NotPosted::NotSignedIn | NotPosted::SignInRefused => {
                    format!("No link was made: {SITE} asked for a sign-in.")
                }
                NotPosted::NotConfirmed => {
                    format!("No link was made: {SITE} never showed one.")
                }
                NotPosted::NoCopy(why) => format!("No link was made: {why}"),
            };
        }
        Stage::Wants(Shown::SignIn) => format!("{SITE} asks you to sign in."),
        Stage::Wants(Shown::Captcha) => format!("{SITE} asks you to solve a captcha."),
        Stage::Wants(Shown::Step | Shown::HandOver) | Stage::HandedOver { .. } => format!(
            "{SITE} needs you to give it the video in its window. The video is ready to \
             drag in."
        ),
    };
    if held_back {
        format!("{text} {HELD_BACK}")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hours(hours: f64) -> Duration {
        Duration::from_secs_f64(hours * 3600.)
    }

    #[test]
    fn only_a_videos_own_address_on_streamable_is_a_link() {
        assert_eq!(
            address("https://streamable.com/ab12cd").as_deref(),
            Some("https://streamable.com/ab12cd")
        );
        // What follows the id is dropped, and `www` is the same site.
        assert_eq!(
            address("https://www.Streamable.com/Ab12cd?src=upload#t").as_deref(),
            Some("https://streamable.com/Ab12cd")
        );
        for not_a_link in [
            "",
            "https://streamable.com/",
            "https://streamable.com/login",
            "https://streamable.com/signup?signup_src=guest-banner",
            "https://streamable.com/e/ab12cd",
            "https://streamable.com/ab12cd/extra",
            "https://streamable.com/ab-12",
            "http://streamable.com/ab12cd",
            "https://streamable.com.evil.example/ab12cd",
            "https://evil.example/streamable.com/ab12cd",
            "https://streamable.com@evil.example/ab12cd",
            "javascript:alert(1)",
            "https://streamable.com/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert_eq!(address(not_a_link), None, "{not_a_link}");
        }
    }

    #[test]
    fn a_link_is_good_for_two_days_from_when_it_was_read() {
        let now = SystemTime::UNIX_EPOCH + hours(1000.);
        let link = Link::made("https://streamable.com/ab12cd".into(), now);
        assert_eq!(link.expires, now + hours(48.));
        assert_eq!(link.left(now), Some(hours(48.)));
        assert_eq!(link.left(now + hours(47.)), Some(hours(1.)));
        assert_eq!(link.left(now + hours(48.)), None);
        assert_eq!(link.left(now + hours(500.)), None);
    }

    #[test]
    fn the_time_a_link_has_left_is_said_in_its_two_largest_parts() {
        assert_eq!(left_text(hours(48.)), "2 days");
        assert_eq!(left_text(hours(27.5)), "1 day 3 hours");
        assert_eq!(left_text(hours(25.)), "1 day 1 hour");
        assert_eq!(left_text(hours(5.9)), "5 hours");
        assert_eq!(left_text(hours(0.7)), "42 minutes");
        assert_eq!(left_text(Duration::from_secs(60)), "1 minute");
        assert_eq!(left_text(Duration::from_secs(20)), "less than a minute");
        assert_eq!(
            offer_text(hours(27.5)),
            "This part already has a link. It works for 1 day 3 hours more."
        );
    }

    #[test]
    fn the_tile_says_where_the_video_goes_and_who_can_watch() {
        assert!(NOTE.contains("uploaded to Streamable"));
        assert!(NOTE.contains("Anyone with the link can watch"));
        assert!(NOTE.contains("2 days"));
    }

    #[test]
    fn the_status_line_follows_the_upload_and_never_holds_the_link() {
        let link = "https://streamable.com/ab12cd";
        let posted = Stage::Posted {
            link: Some(link.into()),
        };
        let says = |stage: &Stage| text(stage, false, false);
        assert_eq!(
            says(&Stage::Preparing { percent: 40 }),
            "Preparing the video for the link: 40%"
        );
        assert_eq!(
            says(&Stage::Step { name: "upload" }),
            "Uploading to Streamable: upload"
        );
        assert_eq!(
            text(&posted, true, false),
            "Link copied. It expires in 2 days."
        );
        assert_eq!(says(&posted), "The link is ready. It expires in 2 days.");
        assert_eq!(says(&Stage::Cancelled), "The link was cancelled.");
        assert_eq!(
            says(&Stage::NotPosted(NotPosted::NotConfirmed)),
            "No link was made: Streamable never showed one."
        );
        assert_eq!(
            says(&Stage::NotPosted(NotPosted::NoCopy(
                "the part is too long.".into()
            ))),
            "No link was made: the part is too long."
        );
        assert_eq!(
            text(&Stage::Wants(Shown::Captcha), false, true),
            "Streamable asks you to solve a captcha. Its window stays away while a game is \
             running."
        );
        assert!(says(&Stage::HandedOver { step: "upload" }).contains("in its window"));
    }
}
