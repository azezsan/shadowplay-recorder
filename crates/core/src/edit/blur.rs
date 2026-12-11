//! Blur: a box over the picture that hides what is under it, for a while.
//!
//! A [`Blur`] is the [`Area`] of the picture it covers and the stretch of
//! the source it covers it for. Like a part's, its `start` and `end` are
//! times in the source, so it stays on its footage: cutting footage away
//! before it does not move it off what it hides. Everything the editor
//! does to it is given in edit time, which is what the timeline shows;
//! [`Edit::blur_span`] goes the other way.
//!
//! [`Edit::blurs_at`] is what the renderer blurs at a time: the boxes on
//! show there. A box is a place in the picture, not in the frame, so a
//! zoomed part carries it along with what it hides. How strong the blur
//! is is not a choice: what is under a box is averaged over squares
//! [`SQUARE`] of the box's shorter side, which leaves nothing in it that
//! can be read, whatever its size.

use serde::{Deserialize, Serialize};

use super::{Area, Edit, Part, pace};

/// How long a new blur lasts, in seconds.
pub const BLUR_LENGTH: f64 = 5.0;
/// No blur lasts less than this, in seconds.
pub const SHORTEST_BLUR: f64 = 0.1;
/// The smallest side of a box, as a share of that side of the picture.
pub const SMALLEST_SIDE: f64 = 0.02;
/// A drag shorter than this both ways, as a share of the picture, is a
/// click and makes no box.
pub const A_CLICK: f64 = 0.005;
/// What is under a box is averaged over squares this share of the box's
/// shorter side, and those are blended into each other.
pub const SQUARE: f64 = 0.5;
/// How many blurs an edit holds at most: as many as the renderer blurs
/// in one frame.
pub const MOST_BLURS: usize = 16;

/// A box that hides what is under it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Blur {
    /// The box, in shares of the picture.
    pub area: Area,
    /// Where in the source it starts to hide, in seconds.
    pub start: f64,
    /// Where in the source it stops hiding, in seconds.
    pub end: f64,
    /// The video it hides on, counted as a part's: 0 is the edit's
    /// source, and any other number counts into [`Edit::joined`] from one.
    #[serde(default, skip_serializing_if = "super::sound::is_the_source")]
    pub video: usize,
}

/// One end of a blur's time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// The box a drag from one corner to the other asks for. Each point is a
/// place in the picture, as shares of its width and height. The box is
/// what was drawn, ended at the picture's edge where the drag left it,
/// with no side under [`SMALLEST_SIDE`]. `None` for a click: a drag
/// shorter than [`A_CLICK`] both ways.
pub fn drawn(from: (f64, f64), to: (f64, f64)) -> Option<Area> {
    let all_there = [from.0, from.1, to.0, to.1].iter().all(|v| v.is_finite());
    if !all_there {
        return None;
    }
    let inside = |(x, y): (f64, f64)| (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    let (from, to) = (inside(from), inside(to));
    let (width, height) = ((from.0 - to.0).abs(), (from.1 - to.1).abs());
    if width < A_CLICK && height < A_CLICK {
        return None;
    }
    Some(kept(Area {
        left: from.0.min(to.0),
        top: from.1.min(to.1),
        width,
        height,
    }))
}

/// `area` as the rules allow a box: inside the picture, with no side
/// under [`SMALLEST_SIDE`]. A side that is too short grows about its
/// middle.
fn kept(area: Area) -> Area {
    let side = |from: f64, length: f64| {
        let (from, length) = if from.is_finite() && length.is_finite() {
            (from, length.abs())
        } else {
            (0.0, 1.0)
        };
        let kept = length.clamp(SMALLEST_SIDE, 1.0);
        let from = (from - (kept - length) / 2.0).clamp(0.0, 1.0 - kept);
        (from, kept)
    };
    let (left, width) = side(area.left, area.width);
    let (top, height) = side(area.top, area.height);
    Area {
        left,
        top,
        width,
        height,
    }
}

impl Edit {
    /// The video that plays at the edit time `at`.
    pub(super) fn video_at(&self, at: f64) -> usize {
        self.parts
            .get(self.part_at(at))
            .map_or(0, |part| part.video)
    }

    /// The time in `video` from which something put on it at the edit
    /// time `at` shows. Where another video plays at `at`, it is where
    /// `video` plays next, or, when it plays no more, where it stopped.
    pub(super) fn source_from(&self, video: usize, at: f64) -> f64 {
        if self.video_at(at) == video {
            return self.source_time(at);
        }
        let starts = self.starts();
        let next = self
            .parts
            .iter()
            .zip(&starts)
            .find(|(part, start)| part.video == video && **start > at);
        match next {
            Some((part, _)) => first_shown(part),
            None => self.last_of(video),
        }
    }

    /// How much of `video` before its time `source` is kept, in seconds:
    /// the edit time at which that time plays, or, for a time that was cut
    /// out, at which the next footage of it kept does.
    fn kept_before(&self, video: usize, source: f64) -> f64 {
        // As each part plays: at its speed, held or backwards (#64).
        pace::edit_time_in(self, video, source)
    }

    /// The time in `video` at which something on it that shows until the
    /// edit time `at` ends. A time on a cut belongs to the part before
    /// it: what ends at a cut ends with the footage before the cut, not
    /// at the start of the footage after it. Where another video plays
    /// there, it ends where `video` last played before `at`.
    /// Texts end with it too.
    pub(super) fn source_until(&self, video: usize, at: f64) -> f64 {
        // Speed, reverse and hold (#64): each part as long as it plays,
        // and its footage ends where it stops playing.
        let (starts, lengths) = (self.starts(), self.lengths());
        let ending = self.parts.iter().enumerate().find_map(|(place, part)| {
            let end = starts[place] + lengths[place];
            (at <= end + 1e-9).then_some((place, part, end))
        });
        if let Some((place, part, end)) = ending.filter(|(_, part, _)| part.video == video) {
            if at >= end - 1e-9 && at > starts[place] {
                return last_shown(part);
            }
            return self.source_time(at.max(starts[place]));
        }
        let before = self
            .parts
            .iter()
            .zip(&starts)
            .rev()
            .find(|(part, start)| part.video == video && **start < at);
        match before {
            Some((part, _)) => last_shown(part),
            None => self
                .parts
                .iter()
                .find(|part| part.video == video)
                .map_or(0.0, first_shown),
        }
    }

    /// Where the footage of `video` that the edit keeps last ends.
    fn last_of(&self, video: usize) -> f64 {
        let last = self.parts.iter().rev().find(|part| part.video == video);
        last.map_or(0.0, last_shown)
    }

    /// Makes the blur at `place` hide from the edit time `start` to the
    /// edit time `end`.
    fn set_blur_span(&mut self, place: usize, start: f64, end: f64) -> bool {
        let video = self.blurs[place].video;
        let (start, end) = (
            self.source_from(video, start),
            self.source_until(video, end),
        );
        let blur = &mut self.blurs[place];
        let changed = blur.start != start || blur.end != end;
        (blur.start, blur.end) = (start, end);
        changed
    }

    /// When the blur at `place` hides, as a start and an end in edit
    /// time. `None` for a blur that is not there or whose footage was all
    /// cut away.
    pub fn blur_span(&self, place: usize) -> Option<(f64, f64)> {
        let blur = self.blurs.get(place)?;
        let (start, end) = (
            self.kept_before(blur.video, blur.start),
            self.kept_before(blur.video, blur.end),
        );
        (end - start > 1e-9).then_some((start, end))
    }

    /// Adds a blur over `area` that hides from the edit time `at` for
    /// [`BLUR_LENGTH`], or to the end of the edit when that comes first.
    /// Returns its place among the blurs, or `None` when the edit already
    /// holds [`MOST_BLURS`].
    pub fn add_blur(&mut self, at: f64, area: Area) -> Option<usize> {
        if self.blurs.len() >= MOST_BLURS {
            return None;
        }
        let length = self.length();
        let end = (at.max(0.0) + BLUR_LENGTH).min(length);
        let start = at.clamp(0.0, (end - SHORTEST_BLUR).max(0.0));
        self.blurs.push(Blur {
            area: kept(area),
            start: 0.0,
            end: 0.0,
            video: self.video_at(start),
        });
        let place = self.blurs.len() - 1;
        self.set_blur_span(place, start, end);
        Some(place)
    }

    /// Moves the blur at `place` so that it starts to hide at the edit
    /// time `to`, for as long as before. It stays inside the edit.
    /// Returns whether anything changed.
    pub fn move_blur(&mut self, place: usize, to: f64) -> bool {
        let Some((start, end)) = self.blur_span(place) else {
            return false;
        };
        let lasts = end - start;
        let to = to.clamp(0.0, (self.length() - lasts).max(0.0));
        let video = self.video_at(to);
        if (to - start).abs() < 1e-9 && video == self.blurs[place].video {
            return false;
        }
        // It hides on the video it is moved onto.
        self.blurs[place].video = video;
        self.set_blur_span(place, to, to + lasts)
    }

    /// Moves one edge of the blur at `place` to the edit time `to`. The
    /// blur stays inside the edit and at least [`SHORTEST_BLUR`] long.
    /// Returns whether anything changed.
    pub fn trim_blur(&mut self, place: usize, edge: Edge, to: f64) -> bool {
        let Some((start, end)) = self.blur_span(place) else {
            return false;
        };
        let (new_start, new_end) = match edge {
            Edge::Start => (to.clamp(0.0, (end - SHORTEST_BLUR).max(0.0)), end),
            Edge::End => (
                start,
                to.clamp((start + SHORTEST_BLUR).min(self.length()), self.length()),
            ),
        };
        if (new_start - start).abs() < 1e-9 && (new_end - end).abs() < 1e-9 {
            return false;
        }
        self.set_blur_span(place, new_start, new_end)
    }

    /// Removes the blur at `place`. Returns whether there was one.
    pub fn delete_blur(&mut self, place: usize) -> bool {
        if place >= self.blurs.len() {
            return false;
        }
        self.blurs.remove(place);
        true
    }

    /// Whether the edit has a blur the renderer would draw.
    pub fn draws_blur(&self) -> bool {
        (0..self.blurs.len()).any(|place| self.blur_span(place).is_some())
    }

    /// The boxes blurred in the frame at the edit time `at`, each a place
    /// in the picture.
    pub fn blurs_at(&self, at: f64) -> Vec<Area> {
        if self.blurs.is_empty() {
            return Vec::new();
        }
        let (video, source) = (self.video_at(at), self.source_time(at));
        self.blurs
            .iter()
            .filter(|blur| blur.video == video)
            .filter(|blur| blur.start - 1e-9 <= source && source < blur.end)
            .map(|blur| blur.area)
            .collect()
    }
}

/// The time of the first picture `part` shows.
fn first_shown(part: &Part) -> f64 {
    match part.reversed && !part.is_hold() {
        true => part.end,
        false => part.start,
    }
}

/// The time where the footage `part` shows ends.
fn last_shown(part: &Part) -> f64 {
    match part.reversed || part.is_hold() {
        true => part.start,
        false => part.end,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    /// An untouched edit of a twenty-second video.
    fn twenty_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(20))
    }

    fn area(left: f64, top: f64, width: f64, height: f64) -> Area {
        Area {
            left,
            top,
            width,
            height,
        }
    }

    /// A box over a name in the top left of the picture.
    const NAME: Area = Area {
        left: 0.1,
        top: 0.1,
        width: 0.3,
        height: 0.05,
    };

    /// A box over the chat in the bottom left.
    const BOTTOM: Area = Area {
        left: 0.05,
        top: 0.8,
        width: 0.3,
        height: 0.1,
    };

    /// Two areas that differ by rounding only.
    fn same(a: Area, b: Area) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        near(a.left, b.left)
            && near(a.top, b.top)
            && near(a.width, b.width)
            && near(a.height, b.height)
    }

    fn near(span: Option<(f64, f64)>, start: f64, end: f64) -> bool {
        span.is_some_and(|(a, b)| (a - start).abs() < 1e-9 && (b - end).abs() < 1e-9)
    }

    #[test]
    fn a_drag_makes_the_box_that_was_drawn() {
        let wide = drawn((0.2, 0.4), (0.6, 0.5)).unwrap();
        assert!(same(wide, area(0.2, 0.4, 0.4, 0.1)));
        // Drawn from the bottom right to the top left is the same box.
        assert_eq!(drawn((0.6, 0.5), (0.2, 0.4)), Some(wide));
        // A drag that left the picture ends at its edge.
        let outside = drawn((0.5, 0.5), (1.4, -0.2)).unwrap();
        assert!(same(outside, area(0.5, 0.0, 0.5, 0.5)));
    }

    #[test]
    fn a_click_makes_no_box_and_a_thin_box_is_given_its_smallest_side() {
        assert_eq!(drawn((0.3, 0.7), (0.3, 0.7)), None);
        assert_eq!(drawn((0.3, 0.7), (0.303, 0.704)), None);
        assert_eq!(drawn((f64::NAN, 0.7), (0.5, 0.9)), None);

        // A line drawn across is a box of the smallest height around it.
        let line = drawn((0.2, 0.5), (0.6, 0.5)).unwrap();
        assert!(same(line, area(0.2, 0.49, 0.4, 0.02)));
        // And at the picture's edge the box is moved inside it.
        let edge = drawn((0.2, 1.0), (0.6, 1.0)).unwrap();
        assert!(same(edge, area(0.2, 0.98, 0.4, 0.02)));
        assert_eq!(SMALLEST_SIDE, 0.02);
    }

    /// A twenty-second edit with a ten-second video joined at its end.
    fn with_a_joined_video() -> Edit {
        let mut edit = twenty_seconds();
        assert!(edit.join(Path::new("other.mp4"), Duration::from_secs(10)));
        edit
    }

    #[test]
    fn a_blur_hides_only_on_the_video_it_was_drawn_on() {
        let mut edit = with_a_joined_video();

        // On the main video from 4 s to 9 s of its footage.
        let main = edit.add_blur(4.0, NAME).unwrap();
        // The joined video's same seconds play from 24 s to 29 s.
        assert_eq!(edit.blurs_at(6.0), [NAME]);
        assert_eq!(edit.blurs_at(26.0), []);
        assert!(near(edit.blur_span(main), 4.0, 9.0));

        // One drawn on the joined video hides there and not on the main
        // video, and its chip is where it plays.
        let joined = edit.add_blur(22.0, BOTTOM).unwrap();
        assert_eq!(edit.blurs[joined].video, 1);
        assert_eq!(edit.blurs_at(23.0), [BOTTOM]);
        assert_eq!(edit.blurs_at(3.0), []);
        assert!(near(edit.blur_span(joined), 22.0, 27.0));

        // Moved onto the main video, it hides there.
        assert!(edit.move_blur(joined, 10.0));
        assert_eq!(edit.blurs[joined].video, 0);
        assert!(near(edit.blur_span(joined), 10.0, 15.0));
        assert_eq!(edit.blurs_at(26.0), []);
    }

    #[test]
    fn a_blur_ends_with_its_video_and_a_draft_without_videos_reads() {
        let mut edit = with_a_joined_video();
        let place = edit.add_blur(18.0, NAME).unwrap();
        // It does not run on into the joined video.
        assert!(near(edit.blur_span(place), 18.0, 20.0));
        assert_eq!(edit.blurs_at(21.0), []);

        // A blur stored before blurs had a video is on the main video.
        let read: Blur = serde_json::from_str(
            r#"{"area":{"left":0.1,"top":0.1,"width":0.3,"height":0.05},"start":1.0,"end":2.0}"#,
        )
        .unwrap();
        assert_eq!(read.video, 0);
    }

    #[test]
    fn a_new_blur_hides_for_five_seconds_from_the_playhead() {
        let mut edit = twenty_seconds();

        assert_eq!(edit.add_blur(4.0, NAME), Some(0));

        assert!(near(edit.blur_span(0), 4.0, 9.0));
        assert_eq!(edit.blurs[0].area, NAME);
        assert_eq!(edit.blurs_at(3.99), []);
        assert_eq!(edit.blurs_at(4.0), [NAME]);
        assert_eq!(edit.blurs_at(8.99), [NAME]);
        assert_eq!(edit.blurs_at(9.0), []);
        assert_eq!(BLUR_LENGTH, 5.0);
    }

    #[test]
    fn a_blur_near_the_end_stops_with_the_edit() {
        let mut edit = twenty_seconds();

        edit.add_blur(18.0, NAME);
        // At the very end there is still the shortest blur.
        edit.add_blur(20.0, NAME);

        assert!(near(edit.blur_span(0), 18.0, 20.0));
        assert!(near(edit.blur_span(1), 19.9, 20.0));
    }

    #[test]
    fn a_box_added_is_kept_as_the_rules_allow_it() {
        let mut edit = twenty_seconds();

        edit.add_blur(0.0, area(0.95, -0.5, 0.5, 0.001));

        let kept = edit.blurs[0].area;
        assert!(kept.left >= 0.0 && kept.left + kept.width <= 1.0 + 1e-9);
        assert!(kept.top >= 0.0 && kept.height >= SMALLEST_SIDE - 1e-9);
    }

    #[test]
    fn an_edit_holds_sixteen_blurs_and_no_more() {
        let mut edit = twenty_seconds();
        for place in 0..MOST_BLURS {
            assert_eq!(edit.add_blur(1.0, NAME), Some(place));
        }
        let full = edit.clone();

        assert_eq!(edit.add_blur(1.0, NAME), None);

        assert_eq!(edit, full);
        assert_eq!(edit.blurs_at(2.0).len(), 16);
    }

    #[test]
    fn a_blur_stays_on_its_footage_when_footage_before_it_is_cut_away() {
        let mut edit = twenty_seconds();
        edit.add_blur(10.0, NAME);
        edit.split(2.0);
        edit.split(6.0);

        edit.delete(&[1]);

        // Four seconds went, so what it hides plays four seconds sooner.
        assert!(near(edit.blur_span(0), 6.0, 11.0));
        assert_eq!(edit.blurs_at(5.9), []);
        assert_eq!(edit.blurs_at(6.0), [NAME]);
    }

    #[test]
    fn a_blur_whose_footage_is_partly_cut_away_hides_what_is_left() {
        let mut edit = twenty_seconds();
        edit.add_blur(4.0, NAME);
        edit.split(6.0);
        edit.split(12.0);

        edit.delete(&[1]);

        // 4 s to 6 s is kept; 6 s to 9 s went with the part.
        assert!(near(edit.blur_span(0), 4.0, 6.0));
        assert_eq!(edit.blurs_at(5.9), [NAME]);
        assert_eq!(edit.blurs_at(6.0), []);
        assert!(edit.draws_blur());
    }

    #[test]
    fn a_blur_whose_footage_is_all_cut_away_hides_nowhere() {
        let mut edit = twenty_seconds();
        edit.add_blur(4.0, NAME);
        edit.split(3.0);
        edit.split(10.0);

        edit.delete(&[1]);

        assert_eq!(edit.blur_span(0), None);
        assert!(!edit.draws_blur());
        assert_eq!(edit.blur_rows(3), [None]);
        assert!(!edit.move_blur(0, 1.0));
        assert!(!edit.trim_blur(0, Edge::End, 5.0));
    }

    #[test]
    fn a_blur_is_moved_along_the_edit_and_stays_inside_it() {
        let mut edit = twenty_seconds();
        edit.add_blur(4.0, NAME);

        assert!(edit.move_blur(0, 10.0));
        assert!(near(edit.blur_span(0), 10.0, 15.0));
        assert!(!edit.move_blur(0, 10.0), "it is there already");

        assert!(edit.move_blur(0, 19.0));
        assert!(near(edit.blur_span(0), 15.0, 20.0));
        assert!(edit.move_blur(0, -3.0));
        assert!(near(edit.blur_span(0), 0.0, 5.0));
        assert!(!edit.move_blur(7, 1.0), "there is no such blur");
    }

    #[test]
    fn a_blur_moved_over_a_cut_lasts_as_long_as_before() {
        let mut edit = twenty_seconds();
        edit.split(5.0);
        edit.split(10.0);
        edit.delete(&[1]);
        edit.add_blur(0.0, NAME);

        // The edit is 0 to 5 s and 10 to 20 s of the source; the blur now
        // lies over the cut.
        assert!(edit.move_blur(0, 3.0));

        assert!(near(edit.blur_span(0), 3.0, 8.0));
        assert_eq!(edit.blurs_at(4.9), [NAME]);
        assert_eq!(edit.blurs_at(5.0), [NAME]);
        assert_eq!(edit.blurs_at(7.9), [NAME]);
        assert_eq!(edit.blurs_at(8.0), []);
    }

    #[test]
    fn a_blur_ending_on_a_cut_ends_with_the_footage_before_it() {
        let mut edit = twenty_seconds();
        edit.split(5.0);
        edit.split(10.0);
        edit.delete(&[1]);

        edit.add_blur(0.0, NAME);

        // Not at the start of the footage after the cut: bringing the
        // part back would otherwise stretch the blur over it.
        assert_eq!(edit.blurs[0].end, 5.0);
        assert!(near(edit.blur_span(0), 0.0, 5.0));
    }

    #[test]
    fn each_edge_of_a_blur_is_trimmed_by_itself() {
        let mut edit = twenty_seconds();
        edit.add_blur(4.0, NAME);

        assert!(edit.trim_blur(0, Edge::Start, 2.0));
        assert!(near(edit.blur_span(0), 2.0, 9.0));
        assert!(edit.trim_blur(0, Edge::End, 12.5));
        assert!(near(edit.blur_span(0), 2.0, 12.5));
        assert!(!edit.trim_blur(0, Edge::End, 12.5), "it ends there already");
    }

    #[test]
    fn a_trimmed_blur_stays_a_tenth_of_a_second_long_and_inside_the_edit() {
        let mut edit = twenty_seconds();
        edit.add_blur(4.0, NAME);

        // An edge dragged past the other stops short of it.
        assert!(edit.trim_blur(0, Edge::Start, 15.0));
        assert!(near(edit.blur_span(0), 8.9, 9.0));
        assert!(!edit.trim_blur(0, Edge::End, 0.0));
        assert!(near(edit.blur_span(0), 8.9, 9.0));
        // And one dragged off the edit stops at its end.
        assert!(edit.trim_blur(0, Edge::End, 99.0));
        assert!(near(edit.blur_span(0), 8.9, 20.0));
        assert!(edit.trim_blur(0, Edge::Start, -1.0));
        assert!(near(edit.blur_span(0), 0.0, 20.0));
        assert_eq!(SHORTEST_BLUR, 0.1);
    }

    #[test]
    fn a_deleted_blur_is_gone_and_the_others_stay() {
        let mut edit = twenty_seconds();
        edit.add_blur(1.0, NAME);
        edit.add_blur(2.0, area(0.5, 0.5, 0.2, 0.2));

        assert!(edit.delete_blur(0));

        assert_eq!(edit.blurs.len(), 1);
        assert!(near(edit.blur_span(0), 2.0, 7.0));
        assert!(!edit.delete_blur(1), "there is no such blur");
    }

    #[test]
    fn every_box_on_show_at_a_time_is_blurred() {
        let mut edit = twenty_seconds();
        let face = area(0.5, 0.5, 0.2, 0.2);
        edit.add_blur(1.0, NAME);
        edit.add_blur(4.0, face);

        assert_eq!(edit.blurs_at(0.5), []);
        assert_eq!(edit.blurs_at(2.0), [NAME]);
        assert_eq!(edit.blurs_at(5.0), [NAME, face]);
        assert_eq!(edit.blurs_at(7.0), [face]);
    }

    #[test]
    fn chips_that_overlap_go_in_rows_of_their_own_up_to_three() {
        let mut edit = twenty_seconds();
        edit.add_blur(0.0, NAME);
        edit.add_blur(5.0, NAME);
        edit.add_blur(2.0, NAME);
        edit.add_blur(3.0, NAME);
        edit.add_blur(4.0, NAME);

        // The second follows the first in its row; the third and fourth
        // overlap what is there; the fifth finds every row taken.
        assert_eq!(
            edit.blur_rows(3),
            [Some(0), Some(0), Some(1), Some(2), Some(2)]
        );
    }

    #[test]
    fn a_blur_is_stored_with_the_edit_and_an_older_edit_still_reads() {
        let mut edit = twenty_seconds();
        edit.add_blur(4.0, NAME);

        let stored = serde_json::to_string(&edit).unwrap();
        let read: Edit = serde_json::from_str(&stored).unwrap();
        assert_eq!(read, edit);
        assert!(
            stored.contains(
                r#""blurs":[{"area":{"left":0.1,"top":0.1,"width":0.3,"height":0.05},"start":4.0,"end":9.0}]"#
            ),
            "{stored}"
        );

        let older = r#"{"source":"video.mp4","parts":[{"start":0.0,"end":20.0}]}"#;
        let read: Edit = serde_json::from_str(older).unwrap();
        assert_eq!(read, twenty_seconds());
    }

    #[test]
    fn a_draft_keeps_its_blurs_and_leaves_out_one_it_cannot_read() {
        use std::time::UNIX_EPOCH;

        let dir = tempfile::TempDir::new().unwrap();
        let video = dir.path().join("a.mp4");
        std::fs::write(&video, b"a video").unwrap();
        let folder = dir.path().join("drafts");
        let drafts = crate::edit::drafts::Drafts::in_folder(&folder);
        let length = Duration::from_secs(20);
        let mut edit = Edit::of(&video, length);
        edit.add_blur(4.0, NAME);
        edit.add_blur(6.0, area(0.5, 0.5, 0.2, 0.2));

        drafts.save(&edit, UNIX_EPOCH).unwrap();
        assert_eq!(drafts.of(&video, length), Some(edit.clone()));

        // A later version's blur, of a shape this one does not know: the
        // draft still opens, without it.
        let file = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        let stored = std::fs::read_to_string(file.path()).unwrap();
        let mut later: serde_json::Value = serde_json::from_str(&stored).unwrap();
        *later.pointer_mut("/edit/blurs/0/area/left").unwrap() = "far".into();
        std::fs::write(file.path(), later.to_string()).unwrap();

        edit.blurs.remove(0);
        assert_eq!(drafts.of(&video, length), Some(edit));
    }

    #[test]
    fn a_blur_stays_on_its_footage_when_its_part_plays_faster() {
        let mut edit = twenty_seconds();
        let place = edit.add_blur(2.0, area(0.1, 0.1, 0.2, 0.2)).unwrap();
        // Two to seven seconds of footage, played at twice the speed:
        // one to three and a half seconds of the edit.
        edit.set_speed(&[], 2.0);
        assert!(near(edit.blur_span(place), 1.0, 3.5));
        assert_eq!(edit.blurs_at(1.5).len(), 1);
        assert!(edit.blurs_at(3.6).is_empty());
        // Moved, it hides the same length of the edit.
        assert!(edit.move_blur(place, 5.0));
        assert!(near(edit.blur_span(place), 5.0, 7.5));
    }
}
