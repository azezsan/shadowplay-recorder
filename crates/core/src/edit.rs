//! The edit: how a video is cut and dressed, as plain data.
//!
//! An [`Edit`] is its source video and the [`Part`]s of it that are kept,
//! in order. Every time is in seconds. A part's `start` and `end` are times
//! in the source; "edit time" is time along the result, where the parts
//! follow each other with nothing between them. [`Edit::source_time`] and
//! [`Edit::edit_time`] go from one to the other.
//!
//! - What is done to an edit is a method that changes it and says whether
//!   it did: [`Edit::split`], [`Edit::delete`]. A change that the rules
//!   refuse leaves the edit as it was.
//! - [`History`] (`history`) makes every change an undo step by keeping the
//!   edit as it was before it. A new kind of change needs nothing there.
//! - `export` says how an edit is written to a file (copied or encoded) and
//!   under which name.
//! - `keys` is what each key asks of the editor.
//! - `text` is the texts laid over the video and their rules.
//! - `drafts` keeps the edit of each video that was not exported, to be
//!   offered again when the video is reopened.
//! - `colours` is how the video or a part is made to look: a look at a
//!   strength and the manual sliders, and the numbers the renderer applies.
//! - `zoom` is a part's zoom: the area it shows, and how the frame eases
//!   to it and back.
//! - `blur` is the boxes that hide what is under them, each for a while.
//! - `transition` is a cut's transition: how one part gives way to the
//!   next, and what a frame around the cut is mixed from.
//! - `vertical` is the 9:16 frame: a crop of the picture, or the picture
//!   over a blurred copy of itself.
//!
//! The renderer (`recorder-render`) draws whatever an edit holds, for the
//! preview and for the export alike. An edit is stored as JSON (serde), and
//! a field added later must have a default so that an older draft still
//! reads.

pub mod export;
mod history;
pub mod keys;
// Drafts (#62).
pub mod drafts;
// Speed, reverse and hold (#64).
pub mod pace;
// Zoom (#66).
pub mod zoom;
// Blur (#69).
pub mod blur;
// Colours (#68).
pub mod colours;
// Text over the video (#65).
pub mod text;
// The chips of blurs and texts, in shared rows (#65).
pub mod chips;

// Export options (#63).
pub mod export_options;
// Sound and joined videos (#70).
pub mod sound;

// Transitions (#71).
pub mod transition;
// Vertical 9:16 (#67).
pub mod vertical;

// A screenshot's edit (#72).
pub mod picture;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use history::History;
pub use zoom::Area;
// Transitions (#71).
pub use transition::Transition;

/// A cut this close to another cut, in seconds, is ignored.
pub const CUTS_APART: f64 = 1.0 / 60.0;
/// No part is shorter than this, in seconds.
pub const SHORTEST_PART: f64 = 0.1;

/// An edit of one source video.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    /// The video the edit is made from.
    pub source: PathBuf,
    /// The stretches of the source that are kept, in the source's order.
    /// Never empty.
    pub parts: Vec<Part>,

    // ---- Blur (#69) ----
    /// The boxes that hide what is under them. See `blur`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blurs: Vec<blur::Blur>,
    // Colours (#68).
    /// How the whole video is made to look.
    #[serde(default, skip_serializing_if = "colours::unset")]
    pub colours: colours::Colours,

    // ---- Sound and joined clips (#70) ----
    /// The level of each recorded sound track, for the whole video. See
    /// `sound`.
    #[serde(default, skip_serializing_if = "sound::Levels::is_untouched")]
    pub levels: sound::Levels,
    /// How long the sound takes to come in at the edit's start, and to go
    /// out at its end, in seconds.
    #[serde(default, skip_serializing_if = "sound::is_nothing")]
    pub fade_in: f64,
    #[serde(default, skip_serializing_if = "sound::is_nothing")]
    pub fade_out: f64,
    /// The sounds added to the edit, each at its own time in the edit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<sound::AddedSound>,
    /// The other videos joined at the end, in the order they were joined.
    /// A part says which one it is a stretch of with its `video`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined: Vec<PathBuf>,
    // ---- Text (#65) ----
    /// The texts laid over the video, the one drawn last on top.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<text::Text>,
    // ---- Vertical 9:16 (#67) ----
    /// How the edit is made vertical. `None` leaves the picture's own
    /// shape. Set with [`Edit::set_vertical`]; see `vertical`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical: Option<vertical::Vertical>,
}

/// One unbroken stretch of the source video.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// Where in the source it starts, in seconds.
    pub start: f64,
    /// Where in the source it ends, in seconds. The picture on show at
    /// this time is not part of it.
    pub end: f64,

    // Speed, reverse and hold (#64). The rules are in `pace`.
    /// How many times as fast as the source it plays: 1 is as recorded.
    #[serde(default = "pace::normal", skip_serializing_if = "pace::is_normal")]
    pub speed: f64,
    /// Whether it plays backwards, from its end to its start, in silence.
    #[serde(default, skip_serializing_if = "pace::is_off")]
    pub reversed: bool,
    /// For a hold, how long its one picture stays, in seconds: the picture
    /// the source shows at `start`. Nothing for a part that plays.
    #[serde(default, skip_serializing_if = "pace::is_nothing")]
    pub hold: f64,
    /// Whether its speed eases into a neighbour's that plays at another.
    #[serde(default, skip_serializing_if = "pace::is_off")]
    pub smooth: bool,
    // ---- Zoom (#66) ----
    /// The area of the picture the part shows, filling the frame. `None`
    /// shows all of it. Set with [`Edit::zoom`]; see `zoom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<Area>,
    // Colours (#68).
    /// How this part is made to look, when not as the whole video is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colours: Option<colours::Colours>,

    // ---- Transitions (#71) ----
    /// The transition on the cut this part starts at. The first part
    /// starts at no cut, so its own is never used. Set with
    /// [`Edit::transit`]; see `transition`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,

    // ---- Sound and joined clips (#70) ----
    /// The part's own levels for the recorded sound tracks. `None` has
    /// the video's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<sound::Levels>,
    /// The video the part is a stretch of: 0 is the edit's source, and
    /// any other number counts into [`Edit::joined`] from one.
    /// Named `clip` in a saved draft.
    #[serde(default, skip_serializing_if = "sound::is_the_source", rename = "clip")]
    pub video: usize,
}

impl Part {
    /// The stretch of the source from `start` to `end`, played as recorded.
    pub fn new(start: f64, end: f64) -> Self {
        Self {
            start,
            end,
            speed: pace::NORMAL,
            reversed: false,
            hold: 0.0,
            smooth: false,
            zoom: None,
            colours: None,
            transition: None,
            levels: None,
            video: 0,
        }
    }

    /// How much of the source it holds, in seconds. How long it plays for
    /// is [`Edit::lengths`]: that depends on its speed.
    pub fn length(&self) -> f64 {
        self.end - self.start
    }

    /// The part as times in the source.
    pub fn range(&self) -> Range<Duration> {
        time(self.start)..time(self.end)
    }
}

/// Seconds as a time. Less than nothing is nothing.
pub fn time(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

impl Edit {
    /// The edit a video of `length` starts with: all of it, untouched.
    pub fn of(source: &Path, length: Duration) -> Self {
        Self {
            source: source.to_path_buf(),
            parts: vec![Part::new(0.0, length.as_secs_f64())],
            blurs: Vec::new(),
            colours: colours::Colours::default(),
            levels: sound::Levels::default(),
            fade_in: 0.0,
            fade_out: 0.0,
            sounds: Vec::new(),
            joined: Vec::new(),
            texts: Vec::new(),
            vertical: None,
        }
    }

    /// How long the result runs, in seconds.
    pub fn length(&self) -> f64 {
        self.lengths().iter().sum()
    }

    /// The edit time at which each part starts.
    pub fn starts(&self) -> Vec<f64> {
        let mut at = 0.0;
        self.lengths()
            .iter()
            .map(|length| {
                let start = at;
                at += length;
                start
            })
            .collect()
    }

    /// Which part plays at the edit time `at`. A time on a cut belongs to
    /// the part after it, and a time past the end to the last part.
    pub fn part_at(&self, at: f64) -> usize {
        let starts = self.starts();
        starts.iter().rposition(|start| *start <= at).unwrap_or(0)
    }

    /// The time in the source that plays at the edit time `at`.
    pub fn source_time(&self, at: f64) -> f64 {
        pace::source_time(self, at)
    }

    /// The edit time at which the source's time `source` plays. A time
    /// that was cut out gives the start of the next part that is kept, and
    /// one after the last part the end of the edit.
    pub fn edit_time(&self, source: f64) -> f64 {
        pace::edit_time(self, source)
    }

    /// Cuts the part playing at the edit time `at` in two there. Returns
    /// whether it did: a cut within [`CUTS_APART`] of another, or one that
    /// would leave a part shorter than [`SHORTEST_PART`], is ignored, and
    /// so is one in a hold or in a part that plays backwards.
    pub fn split(&mut self, at: f64) -> bool {
        let (starts, lengths) = (self.starts(), self.lengths());
        let cuts = starts.iter().copied().chain([self.length()]);
        if cuts.into_iter().any(|cut| (cut - at).abs() < CUTS_APART) {
            return false;
        }
        let place = self.part_at(at);
        let part = self.parts[place];
        if part.is_hold() || part.reversed {
            return false;
        }
        let cut = self.source_time(at);
        // A hair under the shortest part is rounding, not a short part.
        let long_enough = |length: f64| length > SHORTEST_PART - 1e-9;
        let before = at - starts[place];
        if !(long_enough(before) && long_enough(lengths[place] - before)) {
            return false;
        }
        self.parts[place].end = cut;
        let after = Part { start: cut, ..part };
        // Transitions (#71): the new cut has none; the part's own stays
        // on the cut it starts at.
        let after = Part {
            transition: None,
            ..after
        };
        self.parts.insert(place + 1, after);
        true
    }

    /// Removes the parts at `places`; the parts after them move up, so no
    /// gap is left. Returns whether it did: one part always remains, so
    /// removing every part is refused.
    pub fn delete(&mut self, places: &[usize]) -> bool {
        let goes = |place: &usize| places.contains(place);
        let going = (0..self.parts.len()).filter(goes).count();
        if going == 0 || going == self.parts.len() {
            return false;
        }
        let mut place = 0;
        self.parts.retain(|_| {
            place += 1;
            !goes(&(place - 1))
        });
        true
    }

    /// The stretches of the source the result is made of, in order, with
    /// parts that follow each other in the source joined: where a cut
    /// removed nothing, nothing shows.
    pub fn footage(&self) -> Vec<Range<Duration>> {
        let mut footage: Vec<Range<Duration>> = Vec::new();
        // Joined videos (#70): footage of two videos is never one stretch.
        let mut video = 0;
        for part in &self.parts {
            let range = part.range();
            match footage.last_mut() {
                Some(last) if last.end == range.start && video == part.video => {
                    last.end = range.end
                }
                _ => footage.push(range),
            }
            video = part.video;
        }
        footage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An untouched edit of a ten-second video.
    fn ten_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(10))
    }

    fn parts(edit: &Edit) -> Vec<(f64, f64)> {
        edit.parts.iter().map(|p| (p.start, p.end)).collect()
    }

    #[test]
    fn a_video_starts_as_one_part_that_is_all_of_it() {
        let edit = ten_seconds();

        assert_eq!(parts(&edit), [(0.0, 10.0)]);
        assert_eq!(edit.length(), 10.0);
    }

    #[test]
    fn a_split_cuts_the_part_under_it_in_two() {
        let mut edit = ten_seconds();

        assert!(edit.split(4.0));
        assert!(edit.split(7.5));

        assert_eq!(parts(&edit), [(0.0, 4.0), (4.0, 7.5), (7.5, 10.0)]);
        assert_eq!(edit.length(), 10.0);
    }

    #[test]
    fn a_cut_within_a_sixtieth_of_a_second_of_another_is_ignored() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        let before = edit.clone();

        assert!(!edit.split(4.0));
        assert!(!edit.split(4.0 + 1.0 / 100.0));
        assert!(!edit.split(4.0 - 1.0 / 100.0));
        // The edit's two ends count as cuts.
        assert!(!edit.split(0.0));
        assert!(!edit.split(10.0));

        assert_eq!(edit, before);
    }

    #[test]
    fn no_part_is_shorter_than_a_tenth_of_a_second() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        let before = edit.clone();

        assert!(!edit.split(4.05));
        assert!(!edit.split(3.95));
        assert!(!edit.split(9.95));
        assert_eq!(edit, before);

        assert!(edit.split(4.1));
        assert_eq!(parts(&edit), [(0.0, 4.0), (4.0, 4.1), (4.1, 10.0)]);
    }

    #[test]
    fn deleting_parts_closes_the_gap() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(5.0);
        edit.split(8.0);

        assert!(edit.delete(&[1, 3]));

        assert_eq!(parts(&edit), [(0.0, 2.0), (5.0, 8.0)]);
        assert_eq!(edit.length(), 5.0);
        // What played at 5 s of the source now plays right after 2 s.
        assert_eq!(edit.source_time(2.0), 5.0);
    }

    #[test]
    fn one_part_always_remains() {
        let mut edit = ten_seconds();
        edit.split(5.0);

        assert!(!edit.delete(&[0, 1]));
        assert_eq!(edit.parts.len(), 2);

        assert!(edit.delete(&[0]));
        assert!(!edit.delete(&[0]));
        assert_eq!(parts(&edit), [(5.0, 10.0)]);
    }

    #[test]
    fn deleting_nothing_or_a_part_that_is_not_there_changes_nothing() {
        let mut edit = ten_seconds();
        edit.split(5.0);

        assert!(!edit.delete(&[]));
        assert!(!edit.delete(&[7]));
        assert_eq!(edit.parts.len(), 2);
    }

    #[test]
    fn a_split_after_a_deleted_part_cuts_the_source_where_it_plays() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(5.0);
        edit.delete(&[1]);

        // 3 s into the result is 6 s into the source.
        assert!(edit.split(3.0));

        assert_eq!(parts(&edit), [(0.0, 2.0), (5.0, 6.0), (6.0, 10.0)]);
    }

    #[test]
    fn edit_time_and_source_time_go_both_ways() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(5.0);
        edit.delete(&[1]);

        assert_eq!(edit.starts(), [0.0, 2.0]);
        assert_eq!(edit.part_at(1.9), 0);
        assert_eq!(edit.part_at(2.0), 1);
        assert_eq!(edit.part_at(99.0), 1);
        assert_eq!(edit.source_time(1.0), 1.0);
        assert_eq!(edit.source_time(4.0), 7.0);
        assert_eq!(edit.edit_time(7.0), 4.0);
        // A time that was cut out is the start of the next part.
        assert_eq!(edit.edit_time(3.0), 2.0);
        assert_eq!(edit.edit_time(11.0), 7.0);
    }

    #[test]
    fn footage_joins_parts_that_a_cut_only_marks() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(5.0);
        let secs = Duration::from_secs;

        assert_eq!(edit.footage(), [secs(0)..secs(10)]);

        edit.delete(&[1]);

        assert_eq!(edit.footage(), [secs(0)..secs(2), secs(5)..secs(10)]);
    }

    #[test]
    fn an_edit_is_stored_as_json_and_read_back() {
        let mut edit = ten_seconds();
        edit.split(2.5);

        let stored = serde_json::to_string(&edit).unwrap();
        let read: Edit = serde_json::from_str(&stored).unwrap();

        assert_eq!(read, edit);
        assert!(stored.contains(r#""parts":[{"start":0.0,"end":2.5}"#));
    }
}
