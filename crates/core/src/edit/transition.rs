//! Transitions: a cut that is not a jump from one picture to the next.
//!
//! A [`Transition`] sits on a cut: it is kept by the part that starts
//! there, so the first part's is never used. It has a [`Kind`] and a
//! length, from [`SHORTEST`] to [`LONGEST`] seconds.
//!
//! A transition changes no time. The edit is as long with it as without,
//! the sound is cut where it was, and the transition plays around the
//! cut: half its length before, half after. Before the cut the part that
//! ends still moves and the part that starts stands still on its first
//! picture; after the cut it is the other way round, with the last
//! picture of the part that ended. So a transition needs one picture
//! besides the one that plays, never a second video running beside it.
//!
//! A transition is never longer than either of the parts it joins, so
//! two transitions never meet in the part between them.
//!
//! [`Edit::shown_transition`] is the one place that says what a frame at
//! a time is mixed from, for the preview and the export alike.

use serde::{Deserialize, Serialize};

use super::Edit;

/// The shortest a transition lasts, in seconds.
pub const SHORTEST: f64 = 0.2;
/// The longest.
pub const LONGEST: f64 = 2.0;
/// How long one lasts until another length is chosen.
pub const USUAL: f64 = 0.6;
/// How far before the cut the last picture of the part that ends is
/// looked for, in seconds: less than any picture stays up.
const BEFORE_THE_CUT: f64 = 0.001;

/// How one part gives way to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The next part shows through the one that ends, more and more.
    Fade,
    /// The part that ends darkens to black, and the next comes out of it.
    ThroughBlack,
    /// The next part is uncovered from the left edge to the right.
    Wipe,
    /// The next part comes in from the right and pushes the other out to
    /// the left.
    Slide,
}

impl Kind {
    /// Every kind, in the order they are offered.
    pub const ALL: [Self; 4] = [Self::Fade, Self::ThroughBlack, Self::Wipe, Self::Slide];

    /// What the kind is called.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fade => "Fade",
            Self::ThroughBlack => "Through black",
            Self::Wipe => "Wipe",
            Self::Slide => "Slide",
        }
    }
}

/// A transition on a cut.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: Kind,
    /// How long it lasts, in seconds.
    pub length: f64,
}

impl Transition {
    /// A transition of `kind` of the usual length.
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            length: USUAL,
        }
    }

    /// The same transition lasting `length` seconds, or as near to that
    /// as the rules allow.
    pub fn lasting(self, length: f64) -> Self {
        let length = if length.is_finite() { length } else { USUAL };
        Self {
            length: length.clamp(SHORTEST, LONGEST),
            ..self
        }
    }
}

/// A picture that stands still during a transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Still {
    /// The time in the source at which the picture is on show.
    pub source: f64,
    /// The time in the edit at which it is.
    pub edit: f64,
}

/// What a frame inside a transition is mixed from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub kind: Kind,
    /// How far the transition has come, from 0 (only the part that ends)
    /// to 1 (only the part that starts).
    pub progress: f64,
    /// The picture mixed with the one that plays.
    pub still: Still,
    /// Whether the picture that plays is the part that starts, and the
    /// still the part that ended. Before the cut it is the other way
    /// round.
    pub after_the_cut: bool,
}

/// A transition placed in the edit.
struct Placed {
    kind: Kind,
    /// The edit times it runs from and to, and the cut between them.
    from: f64,
    cut: f64,
    to: f64,
    /// The first picture of the part that starts, and the last of the
    /// part that ends.
    first: Still,
    last: Still,
}

impl Edit {
    /// The edit time of every cut. The cut at place `n` here is where the
    /// part at place `n + 1` starts.
    pub fn cuts(&self) -> Vec<f64> {
        self.starts().into_iter().skip(1).collect()
    }

    /// The cut nearest the edit time `at`, as the place of the part that
    /// starts there. `None` when the edit has no cut.
    pub fn nearest_cut(&self, at: f64) -> Option<usize> {
        let cuts = self.cuts();
        let mut nearest: Option<(usize, f64)> = None;
        for (place, cut) in cuts.iter().enumerate() {
            let apart = (cut - at).abs();
            if nearest.is_none_or(|(_, least)| apart < least) {
                nearest = Some((place + 1, apart));
            }
        }
        nearest.map(|(place, _)| place)
    }

    /// The transition on the cut where the part at `place` starts.
    pub fn transition_on(&self, place: usize) -> Option<Transition> {
        if place == 0 {
            return None;
        }
        self.parts.get(place)?.transition
    }

    /// Gives the cuts where the parts at `places` start `transition`, or
    /// with `None` takes theirs away. Returns whether that changed
    /// anything. The first part starts at no cut.
    pub fn transit(&mut self, places: &[usize], transition: Option<Transition>) -> bool {
        let transition = transition.map(|transition| transition.lasting(transition.length));
        let mut changed = false;
        for (place, part) in self.parts.iter_mut().enumerate().skip(1) {
            if places.contains(&place) && part.transition != transition {
                part.transition = transition;
                changed = true;
            }
        }
        changed
    }

    /// Gives every cut `transition`, or with `None` takes them all away.
    /// Returns whether that changed anything.
    pub fn transit_all(&mut self, transition: Option<Transition>) -> bool {
        let places: Vec<usize> = (1..self.parts.len()).collect();
        self.transit(&places, transition)
    }

    /// Whether any cut has a transition.
    pub fn has_transitions(&self) -> bool {
        self.parts
            .iter()
            .skip(1)
            .any(|part| part.transition.is_some())
    }

    /// What the frame at the edit time `at` is mixed from, when a
    /// transition plays then.
    pub fn shown_transition(&self, at: f64) -> Option<Shown> {
        let placed = self
            .placed()
            .into_iter()
            .find(|placed| placed.from <= at && at < placed.to)?;
        let after_the_cut = at >= placed.cut;
        Some(Shown {
            kind: placed.kind,
            progress: ((at - placed.from) / (placed.to - placed.from)).clamp(0.0, 1.0),
            still: if after_the_cut {
                placed.last
            } else {
                placed.first
            },
            after_the_cut,
        })
    }

    /// The pictures that stand still in the transitions that play at some
    /// time from `from` to `to`, both edit times: what is worth having
    /// ready before it is needed.
    pub fn transition_stills(&self, from: f64, to: f64) -> Vec<Still> {
        self.placed()
            .into_iter()
            .filter(|placed| placed.from <= to && from < placed.to)
            .flat_map(|placed| [placed.first, placed.last])
            .collect()
    }

    /// Every transition where it plays.
    fn placed(&self) -> Vec<Placed> {
        // Each part as long as it plays, at its speed, held or backwards
        // (#64).
        let (starts, lengths) = (self.starts(), self.lengths());
        let mut placed = Vec::new();
        for place in 1..self.parts.len() {
            let Some(transition) = self.parts[place].transition else {
                continue;
            };
            let length = transition
                .length
                .min(lengths[place - 1])
                .min(lengths[place])
                .max(0.0);
            if length <= 0.0 {
                continue;
            }
            let cut = starts[place];
            // The pictures the parts show there: a part played backwards
            // starts on the end of its footage (#64).
            let last = (cut - BEFORE_THE_CUT).max(starts[place - 1]);
            placed.push(Placed {
                kind: transition.kind,
                from: cut - length / 2.0,
                cut,
                to: cut + length / 2.0,
                first: Still {
                    source: self.source_time(cut),
                    edit: cut,
                },
                last: Still {
                    source: self.source_time(last),
                    edit: last,
                },
            });
        }
        placed
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;
    use crate::edit::export::{Plan, plan};

    /// A ten-second video cut at 2 s, 5 s and 8 s.
    fn four_parts() -> Edit {
        let mut edit = Edit::of(Path::new("video.mp4"), Duration::from_secs(10));
        for cut in [2.0, 5.0, 8.0] {
            assert!(edit.split(cut));
        }
        edit
    }

    fn kinds(edit: &Edit) -> Vec<Option<Kind>> {
        (0..edit.parts.len())
            .map(|place| edit.transition_on(place).map(|t| t.kind))
            .collect()
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_four_kinds_are_offered_in_order() {
        let names: Vec<&str> = Kind::ALL.iter().map(|kind| kind.name()).collect();
        assert_eq!(names, ["Fade", "Through black", "Wipe", "Slide"]);
    }

    #[test]
    fn a_transition_lasts_six_tenths_of_a_second_until_told_otherwise() {
        assert_eq!(Transition::new(Kind::Fade).length, 0.6);
        assert_eq!(Transition::new(Kind::Wipe).lasting(1.5).length, 1.5);
    }

    #[test]
    fn a_length_is_kept_between_a_fifth_of_a_second_and_two_seconds() {
        let fade = Transition::new(Kind::Fade);
        assert_eq!(fade.lasting(0.05).length, 0.2);
        assert_eq!(fade.lasting(9.0).length, 2.0);
        assert_eq!(fade.lasting(f64::NAN).length, 0.6);

        // Whatever it is handed, the edit keeps a length the rules allow.
        let mut edit = four_parts();
        let long = Transition {
            kind: Kind::Fade,
            length: 30.0,
        };
        assert!(edit.transit(&[1], Some(long)));
        assert_eq!(edit.transition_on(1).unwrap().length, 2.0);
    }

    #[test]
    fn the_nearest_cut_is_the_one_closest_to_the_playhead() {
        let edit = four_parts();

        assert_eq!(edit.cuts(), [2.0, 5.0, 8.0]);
        assert_eq!(edit.nearest_cut(0.0), Some(1));
        assert_eq!(edit.nearest_cut(3.4), Some(1));
        assert_eq!(edit.nearest_cut(3.6), Some(2));
        assert_eq!(edit.nearest_cut(5.0), Some(2));
        assert_eq!(edit.nearest_cut(99.0), Some(3));
    }

    #[test]
    fn an_edit_without_a_cut_has_no_nearest_cut() {
        let edit = Edit::of(Path::new("video.mp4"), Duration::from_secs(10));

        assert_eq!(edit.nearest_cut(4.0), None);
        assert!(edit.cuts().is_empty());
    }

    #[test]
    fn a_cut_gets_a_transition_and_loses_it_again() {
        let mut edit = four_parts();
        assert!(!edit.has_transitions());

        assert!(edit.transit(&[2], Some(Transition::new(Kind::Wipe))));

        assert_eq!(kinds(&edit), [None, None, Some(Kind::Wipe), None]);
        assert!(edit.has_transitions());
        // The same again changes nothing.
        assert!(!edit.transit(&[2], Some(Transition::new(Kind::Wipe))));
        // Another kind takes its place.
        assert!(edit.transit(&[2], Some(Transition::new(Kind::Slide))));
        assert_eq!(kinds(&edit), [None, None, Some(Kind::Slide), None]);

        assert!(edit.transit(&[2], None));

        assert!(!edit.has_transitions());
        assert!(!edit.transit(&[2], None));
    }

    #[test]
    fn the_first_part_starts_at_no_cut() {
        let mut edit = four_parts();

        assert!(!edit.transit(&[0], Some(Transition::new(Kind::Fade))));
        assert!(!edit.transit(&[9], Some(Transition::new(Kind::Fade))));

        assert!(!edit.has_transitions());
    }

    #[test]
    fn one_transition_goes_on_all_cuts() {
        let mut edit = four_parts();
        edit.transit(&[1], Some(Transition::new(Kind::Wipe)));
        let fade = Transition::new(Kind::Fade).lasting(1.0);

        assert!(edit.transit_all(Some(fade)));

        let all: Vec<_> = (1..4).map(|place| edit.transition_on(place)).collect();
        assert_eq!(all, [Some(fade); 3]);
        assert!(!edit.transit_all(Some(fade)));

        assert!(edit.transit_all(None));
        assert!(!edit.has_transitions());
    }

    #[test]
    fn a_split_makes_a_cut_without_a_transition() {
        let mut edit = four_parts();
        edit.transit(&[1], Some(Transition::new(Kind::Fade)));

        // Inside the part that starts with the fade.
        assert!(edit.split(3.0));

        assert_eq!(kinds(&edit), [None, Some(Kind::Fade), None, None, None]);
    }

    #[test]
    fn a_transition_stays_on_the_cut_when_the_part_before_it_is_deleted() {
        let mut edit = four_parts();
        edit.transit(&[2], Some(Transition::new(Kind::Fade)));

        assert!(edit.delete(&[1]));

        assert_eq!(kinds(&edit), [None, Some(Kind::Fade), None]);

        // With the first part gone the part it was on starts the edit,
        // and there is no cut for it.
        assert!(edit.delete(&[0]));
        assert!(!edit.has_transitions());
        assert_eq!(edit.shown_transition(0.0), None);
    }

    #[test]
    fn a_transition_plays_half_before_the_cut_and_half_after() {
        let mut edit = four_parts();
        edit.delete(&[1]);
        // Parts 0..2, 5..8, 8..10: the cut at 2 s joins 2 s and 5 s of
        // the source.
        edit.transit(&[1], Some(Transition::new(Kind::Fade)));

        assert_eq!(edit.shown_transition(1.69), None);
        assert_eq!(edit.shown_transition(2.3), None);
        assert_eq!(edit.shown_transition(6.0), None);

        let before = edit.shown_transition(1.85).unwrap();
        assert_eq!(before.kind, Kind::Fade);
        assert!(near(before.progress, 0.25));
        // The part that ends still moves; the next stands on its first
        // picture.
        assert!(!before.after_the_cut);
        assert!(near(before.still.source, 5.0) && near(before.still.edit, 2.0));

        let on_the_cut = edit.shown_transition(2.0).unwrap();
        assert!(near(on_the_cut.progress, 0.5));
        assert!(on_the_cut.after_the_cut);

        let after = edit.shown_transition(2.15).unwrap();
        assert!(near(after.progress, 0.75));
        // The part that starts moves; the other stands on its last
        // picture, the one on show just before 2 s of the source.
        assert!(after.after_the_cut);
        assert!(after.still.source < 2.0 && after.still.source > 1.99);
        assert!(after.still.edit < 2.0 && after.still.edit > 1.99);
    }

    #[test]
    fn a_transition_is_never_longer_than_the_parts_it_joins() {
        let mut edit = Edit::of(Path::new("video.mp4"), Duration::from_secs(10));
        for cut in [4.0, 4.5, 5.0] {
            assert!(edit.split(cut));
        }
        let long = Transition::new(Kind::Fade).lasting(2.0);
        edit.transit_all(Some(long));

        // Each cut joins a half-second part, so each transition is half
        // a second: the one at 4 s ends at 4.25 s, where the one at 4.5 s
        // starts.
        let first = edit.shown_transition(4.2).unwrap();
        assert!(first.after_the_cut);
        assert!(near(first.progress, 0.9));
        let second = edit.shown_transition(4.3).unwrap();
        assert!(!second.after_the_cut);
        assert!(near(second.progress, 0.1));
        assert!(near(second.still.edit, 4.5));
        assert_eq!(edit.shown_transition(3.7), None);
        // And the length asked for is kept, for when the parts allow it.
        assert_eq!(edit.transition_on(2).unwrap().length, 2.0);
    }

    #[test]
    fn the_stills_of_a_transition_are_known_before_it_plays() {
        let mut edit = four_parts();
        edit.transit(&[2], Some(Transition::new(Kind::Slide)));

        assert!(edit.transition_stills(0.0, 2.0).is_empty());
        assert!(edit.transition_stills(5.4, 9.0).is_empty());

        let stills = edit.transition_stills(3.0, 5.0);
        assert_eq!(stills.len(), 2);
        assert!(near(stills[0].source, 5.0));
        assert!(stills[1].source < 5.0 && stills[1].source > 4.99);
    }

    #[test]
    fn an_edit_with_a_transition_is_encoded() {
        let mut edit = four_parts();
        let key_frame_before = |time: f64| Some(time.floor());
        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);

        edit.transit(&[1], Some(Transition::new(Kind::Fade)));

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Encode);
    }

    #[test]
    fn a_transition_is_stored_with_the_part_that_starts_at_its_cut() {
        let mut edit = Edit::of(Path::new("video.mp4"), Duration::from_secs(10));
        edit.split(4.0);
        let untouched = serde_json::to_string(&edit).unwrap();
        // An edit without one is stored as it was before there were any.
        assert!(!untouched.contains("transition"));
        edit.transit(&[1], Some(Transition::new(Kind::ThroughBlack)));

        let stored = serde_json::to_string(&edit).unwrap();
        let read: Edit = serde_json::from_str(&stored).unwrap();

        assert_eq!(read, edit);
        assert!(stored.contains(r#""transition":{"kind":"through_black","length":0.6}"#));
        let old: Edit = serde_json::from_str(&untouched).unwrap();
        assert!(!old.has_transitions());
    }

    #[test]
    fn a_draft_keeps_its_transitions() {
        use std::time::UNIX_EPOCH;

        let dir = tempfile::TempDir::new().unwrap();
        let video = dir.path().join("a.mp4");
        std::fs::write(&video, b"a video").unwrap();
        let drafts = crate::edit::drafts::Drafts::in_folder(&dir.path().join("drafts"));
        let mut edit = Edit::of(&video, Duration::from_secs(10));
        edit.split(4.0);
        edit.split(7.0);
        edit.transit(&[1], Some(Transition::new(Kind::Slide).lasting(1.2)));

        drafts.save(&edit, UNIX_EPOCH).unwrap();

        assert_eq!(drafts.of(&video, Duration::from_secs(10)), Some(edit));
    }

    #[test]
    fn a_kind_this_version_does_not_know_is_not_read_as_another() {
        let stored = r#"{"start":4.0,"end":10.0,"transition":{"kind":"spin","length":0.6}}"#;

        assert!(serde_json::from_str::<crate::edit::Part>(stored).is_err());
    }

    // Speed, reverse and hold (#64).
    #[test]
    fn a_transition_stands_on_the_pictures_its_parts_show_at_their_paces() {
        let mut edit = Edit::of(Path::new("a.mp4"), Duration::from_secs(10));
        edit.split(4.0);
        edit.reverse(&[1], 60.0);
        edit.hold(4.0);
        // 0 to 4 s, a hold for two seconds of the picture the next part
        // starts on, then 10 to 4 s backwards.
        assert!(edit.transit(&[1], Some(Transition::new(Kind::Fade))));
        assert!(edit.transit(&[2], Some(Transition::new(Kind::Fade))));
        let stills: Vec<(f64, f64)> = edit
            .placed()
            .iter()
            .flat_map(|placed| [placed.first, placed.last])
            .map(|still| (still.source, still.edit))
            .collect();
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        // Into the hold: it stands on its one picture, and the part before
        // it on its last.
        assert!(
            near(stills[0].0, 10.0) && near(stills[0].1, 4.0),
            "{stills:?}"
        );
        assert!(near(stills[1].0, 4.0), "{stills:?}");
        // Out of the hold into the part played backwards, which starts on
        // the end of its footage: the same picture as the hold's.
        assert!(
            near(stills[2].0, 10.0) && near(stills[2].1, 6.0),
            "{stills:?}"
        );
        assert!(near(stills[3].0, 10.0), "{stills:?}");
    }
}
