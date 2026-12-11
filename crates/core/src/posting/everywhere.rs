//! Posting everywhere (#57): one video to X, TikTok and Instagram
//! together, with one caption and one cut.
//!
//! The rules here need no window, no video and no browser:
//!
//! - which sites "everywhere" is ([`sites`]); YouTube is not one;
//! - the longest part every one of them takes ([`longest`]);
//! - the files to make ([`files`]): one for each picture size the sites
//!   end up with, so that two sites that take the same picture share a
//!   file;
//! - a site's row: its state in a word or two ([`state`]) and the one
//!   thing the user can do about it ([`action`]);
//! - the line over the rows ([`summary`]) and the share panel's note
//!   ([`note`]).

use std::time::Duration;

use super::copy;
use super::stage::{NotPosted, Stage};
use crate::share::{Cut, Plan, Source, Work};
use crate::site_browser::sites::{self, Limits, Listed};

/// What the copies made for every site at once are named after, where a
/// copy for one site has the site's name.
pub const NAME: &str = "everywhere";

/// The sites a post everywhere goes to, in the order of their rows.
pub fn sites() -> Vec<&'static Listed> {
    vec![
        &sites::x::X,
        &sites::tiktok::TIKTOK,
        &sites::instagram::INSTAGRAM,
    ]
}

/// The longest part that every site takes: the strictest of their limits.
pub fn longest(limits: &[Limits]) -> Duration {
    limits
        .iter()
        .map(|limits| limits.longest)
        .min()
        .unwrap_or_default()
}

/// One file that is posted, and the sites it goes to.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    /// How the file is made. `Work::AsIs` is the video's own file.
    pub plan: Plan,
    /// The most bytes the file may have: the least any of its sites takes.
    pub largest: u64,
    /// The sites it goes to, by their place in the limits given.
    pub sites: Vec<usize>,
}

impl File {
    /// What tells this file's copy from the others made of the same part:
    /// the pixels on its picture's shorter side.
    pub fn name(&self, source: &Source) -> String {
        let (width, height) = picture(&self.plan, source);
        format!("{NAME} {}", width.min(height))
    }
}

/// The picture a plan's file has.
fn picture(plan: &Plan, source: &Source) -> (u32, u32) {
    match plan.work {
        Work::Encode(encode) => (encode.width, encode.height),
        Work::AsIs | Work::CutOut => (source.width, source.height),
    }
}

/// The files to make for a post of `cut` to sites that take `limits`, in
/// the order they are made: one for each picture size. `plays_everywhere`
/// is `copy::plan`'s.
///
/// Sites whose copies would have the same picture share one file, made
/// the strictest way any of them asks for, so that it fits them all.
pub fn files(source: &Source, plays_everywhere: bool, cut: Cut, limits: &[Limits]) -> Vec<File> {
    let cut = cut.last(longest(limits));
    let mut files: Vec<File> = Vec::new();
    for (site, limits) in limits.iter().enumerate() {
        let plan = copy::plan(source, plays_everywhere, cut, limits);
        let size = picture(&plan, source);
        match files
            .iter_mut()
            .find(|file| picture(&file.plan, source) == size)
        {
            Some(file) => {
                file.plan.work = stricter(file.plan.work, plan.work);
                file.largest = file.largest.min(limits.largest);
                file.sites.push(site);
            }
            None => files.push(File {
                plan,
                largest: limits.largest,
                sites: vec![site],
            }),
        }
    }
    files
}

/// Of two ways to make a file with the same picture, the one whose file
/// fits both.
fn stricter(one: Work, other: Work) -> Work {
    match (one, other) {
        (Work::Encode(mut one), Work::Encode(other)) => {
            if other.video_bits < one.video_bits {
                one.video_bits = other.video_bits;
                one.sound = other.sound;
            }
            one.frames_per_second = one.frames_per_second.min(other.frames_per_second);
            one.stricter |= other.stricter;
            Work::Encode(one)
        }
        (Work::Encode(encode), _) | (_, Work::Encode(encode)) => Work::Encode(encode),
        (Work::CutOut, _) | (_, Work::CutOut) => Work::CutOut,
        (Work::AsIs, Work::AsIs) => Work::AsIs,
    }
}

/// A site's row, in a word or two.
pub fn state(stage: &Stage) -> String {
    match stage {
        Stage::Waiting => "Waiting".into(),
        Stage::Preparing { percent } => format!("Preparing {percent}%"),
        Stage::Step { name } => (*name).to_string(),
        Stage::Wants(_) | Stage::HandedOver { .. } => "Needs you".into(),
        Stage::Posted { .. } => "Posted".into(),
        Stage::NotPosted(_) => "Not posted".into(),
        Stage::Cancelled => "Cancelled".into(),
    }
}

/// The one thing the user can do about a site's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Opens the finished post in the user's browser.
    Open,
    /// Brings the site's window up.
    Show,
    /// Brings the site's window up and shows the file to drag in, for a
    /// post handed over.
    Finish,
    /// Posts to this site once more.
    TryAgain,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Show => "Show",
            Self::Finish => "Finish",
            Self::TryAgain => "Try again",
        }
    }
}

/// The action that fits a row in this stage, if there is one.
pub fn action(stage: &Stage) -> Option<Action> {
    match stage {
        Stage::Posted { link: Some(_) } => Some(Action::Open),
        Stage::Wants(_) => Some(Action::Show),
        Stage::HandedOver { .. } => Some(Action::Finish),
        // What becomes of a post in the user's own browser the app cannot
        // know: it is not tried again here.
        Stage::NotPosted(NotPosted::SignInRefused) => None,
        Stage::NotPosted(_) => Some(Action::TryAgain),
        Stage::Waiting
        | Stage::Preparing { .. }
        | Stage::Step { .. }
        | Stage::Posted { link: None }
        | Stage::Cancelled => None,
    }
}

/// The line over the rows, for sites in these stages.
pub fn summary(stages: &[Stage]) -> String {
    let all = stages.len();
    let count = |is: fn(&Stage) -> bool| stages.iter().filter(|stage| is(stage)).count();
    let posted = count(|stage| matches!(stage, Stage::Posted { .. }));
    let needs_you = count(Stage::needs_you);
    if stages.iter().any(|stage| !stage.over()) {
        return match needs_you {
            0 => format!("Posting everywhere: {posted} of {all} posted."),
            1 => format!("Posting everywhere: {posted} of {all} posted. One site needs you."),
            n => format!("Posting everywhere: {posted} of {all} posted. {n} sites need you."),
        };
    }
    if posted == all {
        "Posted everywhere.".into()
    } else if count(|stage| matches!(stage, Stage::Cancelled)) == all {
        "Posting everywhere was cancelled.".into()
    } else {
        format!("Posted to {posted} of {all} sites.")
    }
}

/// What the share panel says under its main button with Everywhere
/// chosen: where the video goes, and what is left for the user to do.
pub fn note(sites: &[&Listed]) -> String {
    let labels = |sites: &[&Listed]| {
        let labels: Vec<&str> = sites.iter().map(|site| site.label).collect();
        match labels.as_slice() {
            [] => String::new(),
            [one] => (*one).to_string(),
            [most @ .., last] => format!("{} and {last}", most.join(", ")),
        }
    };
    let yours: Vec<&Listed> = sites
        .iter()
        .copied()
        .filter(|site| !site.posts_by_itself())
        .collect();
    let mut note = format!("One video goes to {}.", labels(sites));
    if yours.is_empty() {
        note.push_str(" There is nothing for you to press.");
    } else if yours.len() == sites.len() {
        note.push_str(" You press Post on each.");
    } else {
        note.push_str(&format!(
            " You press Post on {}; the rest is posted for you.",
            labels(&yours)
        ));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::{SourceSound, Work};
    use crate::site_browser::driver::Shown;
    use crate::site_browser::sites::{instagram, tiktok, x, youtube};

    const MB: u64 = 1024 * 1024;

    fn seconds(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    /// A recording that every site plays as it is, if its picture fits.
    fn recording(width: u32, height: u32, length: f64, bytes: u64) -> Source {
        Source {
            bytes,
            length: seconds(length),
            width,
            height,
            frames_per_second: 60.,
            sound: Some(SourceSound {
                aac: true,
                bits_per_second: 160_000,
            }),
        }
    }

    fn the_sites_limits() -> Vec<Limits> {
        sites().iter().map(|site| site.limits).collect()
    }

    #[test]
    fn everywhere_is_x_tiktok_and_instagram_and_not_youtube() {
        let names: Vec<&str> = sites().iter().map(|site| site.name).collect();
        assert_eq!(names, ["x", "tiktok", "instagram"]);
        assert!(!names.contains(&youtube::YOUTUBE.name));
    }

    #[test]
    fn the_part_is_as_long_as_the_strictest_site_takes() {
        // X's 2:20, under Instagram's 3 minutes and TikTok's 10.
        assert_eq!(longest(&the_sites_limits()), seconds(140.));
        assert_eq!(longest(&[tiktok::LIMITS, instagram::LIMITS]), seconds(180.));
    }

    #[test]
    fn a_video_every_site_takes_as_it_is_is_one_file_for_all_three() {
        let source = recording(1920, 1080, 60., 80 * MB);
        let whole = Cut::whole(source.length);

        let files = files(&source, true, whole, &the_sites_limits());

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].plan.work, Work::AsIs);
        assert_eq!(files[0].sites, [0, 1, 2]);
        assert_eq!(files[0].largest, x::LIMITS.largest);
    }

    #[test]
    fn a_picture_too_tall_for_x_is_made_smaller_for_x_alone() {
        let source = recording(2560, 1440, 60., 80 * MB);
        let whole = Cut::whole(source.length);

        let files = files(&source, true, whole, &the_sites_limits());

        // X's file first: it is the one that takes making.
        assert_eq!(files.len(), 2);
        let Work::Encode(for_x) = files[0].plan.work else {
            panic!("X's file is not re-encoded: {:?}", files[0].plan.work);
        };
        assert_eq!((for_x.width, for_x.height), (1920, 1080));
        assert_eq!(files[0].sites, [0]);
        assert_eq!(files[0].name(&source), "everywhere 1080");
        // TikTok and Instagram share the video's own file.
        assert_eq!(files[1].plan.work, Work::AsIs);
        assert_eq!(files[1].sites, [1, 2]);
        assert_eq!(files[1].name(&source), "everywhere 1440");
        assert_eq!(files[1].largest, u64::MAX);
    }

    #[test]
    fn every_file_holds_the_same_part_under_the_strictest_limit() {
        let source = recording(2560, 1440, 600., 800 * MB);
        let whole = Cut::whole(source.length);

        let files = files(&source, true, whole, &the_sites_limits());

        let last_140 = Cut {
            start: seconds(460.),
            end: seconds(600.),
        };
        assert_eq!(files.len(), 2);
        for file in &files {
            assert_eq!(file.plan.cut, last_140);
            assert!(matches!(file.plan.work, Work::Encode(_)));
        }
    }

    #[test]
    fn sites_with_the_same_picture_share_the_file_that_fits_them_all() {
        // A video that is not H.264 is re-encoded for every site, at one
        // picture size: one file.
        let source = recording(1920, 1080, 60., 80 * MB);
        let whole = Cut::whole(source.length);
        let one = files(&source, false, whole, &the_sites_limits());
        assert_eq!(one.len(), 1);
        assert!(matches!(one[0].plan.work, Work::Encode(_)));
        assert_eq!(one[0].sites, [0, 1, 2]);

        // One site asks for a smaller file of the same picture: the file
        // made is the smaller one.
        let small = Limits {
            largest: 60 * MB,
            ..tiktok::LIMITS
        };
        let shared = files(&source, true, whole, &[tiktok::LIMITS, small]);
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].largest, 60 * MB);
        assert_eq!(
            shared[0].plan.work,
            copy::plan(&source, true, whole, &small).work
        );
        assert!(matches!(shared[0].plan.work, Work::Encode(_)));
    }

    #[test]
    fn a_row_says_how_far_its_site_is_in_a_word_or_two() {
        let rows = [
            (Stage::Waiting, "Waiting", None),
            (Stage::Preparing { percent: 40 }, "Preparing 40%", None),
            (Stage::Step { name: "upload" }, "upload", None),
            (Stage::Wants(Shown::Step), "Needs you", Some("Show")),
            (Stage::Wants(Shown::SignIn), "Needs you", Some("Show")),
            (
                Stage::HandedOver { step: "upload" },
                "Needs you",
                Some("Finish"),
            ),
            (
                Stage::Posted {
                    link: Some("https://x.com/somebody/status/1".into()),
                },
                "Posted",
                Some("Open"),
            ),
            // TikTok and Instagram show no link to open.
            (Stage::Posted { link: None }, "Posted", None),
            (
                Stage::NotPosted(NotPosted::NotConfirmed),
                "Not posted",
                Some("Try again"),
            ),
            (
                Stage::NotPosted(NotPosted::NoCopy("no room".into())),
                "Not posted",
                Some("Try again"),
            ),
            (Stage::Cancelled, "Cancelled", None),
        ];
        for (stage, said, offered) in rows {
            assert_eq!(state(&stage), said, "{stage:?}");
            assert_eq!(action(&stage).map(Action::label), offered, "{stage:?}");
        }
    }

    #[test]
    fn the_line_over_the_rows_counts_the_sites() {
        let posted = || Stage::Posted { link: None };
        let failed = || Stage::NotPosted(NotPosted::NotConfirmed);
        assert_eq!(
            summary(&[Stage::Waiting, Stage::Preparing { percent: 3 }, posted()]),
            "Posting everywhere: 1 of 3 posted."
        );
        assert_eq!(
            summary(&[Stage::Wants(Shown::Step), posted(), posted()]),
            "Posting everywhere: 2 of 3 posted. One site needs you."
        );
        assert_eq!(
            summary(&[
                Stage::Wants(Shown::Step),
                Stage::HandedOver { step: "share" },
                failed()
            ]),
            "Posting everywhere: 0 of 3 posted. 2 sites need you."
        );
        assert_eq!(
            summary(&[posted(), posted(), posted()]),
            "Posted everywhere."
        );
        assert_eq!(
            summary(&[posted(), failed(), posted()]),
            "Posted to 2 of 3 sites."
        );
        assert_eq!(
            summary(&[Stage::Cancelled, Stage::Cancelled, Stage::Cancelled]),
            "Posting everywhere was cancelled."
        );
        // A site that was posted to before Cancel was pressed stays posted.
        assert_eq!(
            summary(&[posted(), Stage::Cancelled, Stage::Cancelled]),
            "Posted to 1 of 3 sites."
        );
    }

    #[test]
    fn the_note_says_where_the_video_goes_and_what_is_left_to_press() {
        assert_eq!(
            note(&sites()),
            "One video goes to X, TikTok and Instagram. You press Post on X; the rest is \
             posted for you."
        );
        assert_eq!(
            note(&[&tiktok::TIKTOK, &instagram::INSTAGRAM]),
            "One video goes to TikTok and Instagram. There is nothing for you to press."
        );
        assert_eq!(
            note(&[&x::X]),
            "One video goes to X. You press Post on each."
        );
    }
}
