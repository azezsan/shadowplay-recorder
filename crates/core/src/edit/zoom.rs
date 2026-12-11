//! Zoom: a part of the edit shows one area of its picture, filling the
//! frame.
//!
//! A part's zoom is the [`Area`] of the picture it shows, or nothing. The
//! area always has the picture's own shape, so nothing is stretched, and
//! it is never smaller than [`SMALLEST_SIDE`] of each side.
//!
//! A zoom is not there at once: over [`EASE`] seconds from the part's
//! start the frame goes from the whole picture to the area, and over the
//! same time before its end back out. [`Edit::shown_area`] is the one
//! place that says what a frame shows at a time, for the preview and the
//! export alike. Parts that a cut only marks (the same zoom on footage
//! that runs on) are one zoom: nothing moves at such a cut.

use serde::{Deserialize, Serialize};

use super::Edit;

/// The smallest area a zoom shows, as a share of each side of the
/// picture.
pub const SMALLEST_SIDE: f64 = 0.1;
/// How long a zoom takes to come in, and to go out again, in seconds. A
/// zoom too short for both spends half its time on each.
pub const EASE: f64 = 0.3;
/// The zooms that are picked rather than drawn: how many times larger
/// the middle of the picture is shown.
pub const TIMES: [f64; 3] = [1.5, 2.0, 3.0];

/// An area of the picture. Every number is a share of the picture's
/// width or height, from 0 to 1, counted from the top left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    /// The whole picture: no zoom.
    pub const WHOLE: Self = Self {
        left: 0.0,
        top: 0.0,
        width: 1.0,
        height: 1.0,
    };

    /// The middle of the picture, shown `times` larger.
    pub fn times(times: f64) -> Self {
        Self::around((0.5, 0.5), 1.0 / times)
    }

    /// The area a drag from one corner to the other asks for. Each point
    /// is a place in the picture, as shares of its width and height. The
    /// area has the picture's shape and holds all of what was drawn, so it
    /// is as large as the longer side drawn; it is never smaller than
    /// [`SMALLEST_SIDE`] and is moved to lie inside the picture. A drag
    /// that left the picture ends at its edge.
    pub fn drawn(from: (f64, f64), to: (f64, f64)) -> Self {
        let inside = |(x, y): (f64, f64)| (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        let (from, to) = (inside(from), inside(to));
        let middle = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        let side = (from.0 - to.0).abs().max((from.1 - to.1).abs());
        Self::around(middle, side)
    }

    /// The area with `side` of each side of the picture, around `middle`
    /// as far as the picture's edges allow.
    fn around(middle: (f64, f64), side: f64) -> Self {
        let side = if side.is_finite() { side } else { 1.0 };
        let side = side.clamp(SMALLEST_SIDE, 1.0);
        let inside = |middle: f64| {
            let middle = if middle.is_finite() { middle } else { 0.5 };
            (middle - side / 2.0).clamp(0.0, 1.0 - side)
        };
        Self {
            left: inside(middle.0),
            top: inside(middle.1),
            width: side,
            height: side,
        }
    }

    /// How many times larger the area is shown than in the whole picture.
    pub fn enlarged(&self) -> f64 {
        1.0 / self.width.max(SMALLEST_SIDE)
    }

    /// Whether this is all of the picture.
    pub fn is_whole(&self) -> bool {
        self.width >= 1.0 - 1e-9 && self.height >= 1.0 - 1e-9
    }

    /// The area `share` of the way from this one to `to`.
    fn towards(self, to: Self, share: f64) -> Self {
        let between = |from: f64, to: f64| from + (to - from) * share;
        Self {
            left: between(self.left, to.left),
            top: between(self.top, to.top),
            width: between(self.width, to.width),
            height: between(self.height, to.height),
        }
    }
}

/// How a zoom of `times` is written: `2×`, `1.5×`, `3.3×`.
pub fn times_text(times: f64) -> String {
    let tenths = (times * 10.0).round() / 10.0;
    if tenths.fract() == 0.0 {
        format!("{tenths:.0}×")
    } else {
        format!("{tenths:.1}×")
    }
}

/// How far a zoom has come in, from 0 to 1, when `share` of its ease has
/// passed: slow at both ends.
fn eased(share: f64) -> f64 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

impl Edit {
    /// The parts a zoom is for: the chosen ones, or with none chosen the
    /// one playing at the edit time `at`.
    pub fn zoom_places(&self, chosen: &[usize], at: f64) -> Vec<usize> {
        let chosen: Vec<usize> = chosen
            .iter()
            .copied()
            .filter(|place| *place < self.parts.len())
            .collect();
        if chosen.is_empty() {
            vec![self.part_at(at)]
        } else {
            chosen
        }
    }

    /// Makes the parts at `places` show `area`, or with `None` all of the
    /// picture again. Returns whether that changed anything.
    pub fn zoom(&mut self, places: &[usize], area: Option<Area>) -> bool {
        // An area is kept as the rules allow it, and all of the picture
        // is no zoom.
        let zoom = area
            .map(|area| {
                let middle = (area.left + area.width / 2.0, area.top + area.height / 2.0);
                Area::around(middle, area.width.max(area.height))
            })
            .filter(|area| !area.is_whole());
        let mut changed = false;
        for (place, part) in self.parts.iter_mut().enumerate() {
            if places.contains(&place) && part.zoom != zoom {
                part.zoom = zoom;
                changed = true;
            }
        }
        changed
    }

    /// Whether any part is zoomed.
    pub fn is_zoomed(&self) -> bool {
        self.parts.iter().any(|part| part.zoom.is_some())
    }

    /// The area of the picture a frame shows at the edit time `at`: all
    /// of it, a part's zoom, or on the way between the two.
    pub fn shown_area(&self, at: f64) -> Area {
        let place = self.part_at(at);
        let Some(zoom) = self.parts[place].zoom else {
            return Area::WHOLE;
        };
        // The zoom runs over every neighbour that carries it on: the same
        // zoom on footage with nothing cut out between.
        let carries_on = |before: usize, after: usize| {
            self.parts[before].end == self.parts[after].start
                && self.parts[before].zoom == self.parts[after].zoom
        };
        let (mut first, mut last) = (place, place);
        while first > 0 && carries_on(first - 1, first) {
            first -= 1;
        }
        while last + 1 < self.parts.len() && carries_on(last, last + 1) {
            last += 1;
        }
        // In the time each part plays for, which its speed or a hold
        // makes another than its footage's (#64).
        let (starts, lengths) = (self.starts(), self.lengths());
        let (start, end) = (starts[first], starts[last] + lengths[last]);
        let ease = EASE.min((end - start) / 2.0);
        if ease <= 0.0 {
            return zoom;
        }
        let from_an_end = (at - start).min(end - at);
        Area::WHOLE.towards(zoom, eased(from_an_end / ease))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    /// An untouched edit of a ten-second video.
    fn ten_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(10))
    }

    fn area(left: f64, top: f64, width: f64, height: f64) -> Area {
        Area {
            left,
            top,
            width,
            height,
        }
    }

    /// Two areas that differ by rounding only.
    fn same(a: Area, b: Area) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        near(a.left, b.left)
            && near(a.top, b.top)
            && near(a.width, b.width)
            && near(a.height, b.height)
    }

    #[test]
    fn a_picked_zoom_shows_the_middle_of_the_picture() {
        assert!(same(Area::times(2.0), area(0.25, 0.25, 0.5, 0.5)));
        assert!(same(
            Area::times(1.5),
            area(1. / 6., 1. / 6., 2. / 3., 2. / 3.)
        ));
        assert!(same(
            Area::times(3.0),
            area(1. / 3., 1. / 3., 1. / 3., 1. / 3.)
        ));
        assert_eq!(TIMES, [1.5, 2.0, 3.0]);
        assert!((Area::times(3.0).enlarged() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn a_zoom_is_written_as_its_times() {
        assert_eq!(times_text(2.0), "2×");
        assert_eq!(times_text(1.5), "1.5×");
        assert_eq!(times_text(Area::times(3.0).enlarged()), "3×");
        assert_eq!(times_text(1.0 / 0.3), "3.3×");
        assert_eq!(times_text(10.0), "10×");
    }

    #[test]
    fn a_drawn_area_takes_the_pictures_shape_around_what_was_drawn() {
        // Wider than high: the width drawn is what must fit.
        let wide = Area::drawn((0.2, 0.4), (0.6, 0.5));
        assert!(same(wide, area(0.2, 0.25, 0.4, 0.4)));
        // Drawn from the bottom right to the top left is the same area.
        assert_eq!(Area::drawn((0.6, 0.5), (0.2, 0.4)), wide);
        // Higher than wide: the height drawn is.
        let high = Area::drawn((0.5, 0.1), (0.6, 0.6));
        assert!(same(high, area(0.3, 0.1, 0.5, 0.5)));
    }

    #[test]
    fn the_smallest_area_is_a_tenth_of_each_side() {
        let small = Area::drawn((0.50, 0.50), (0.52, 0.51));
        assert!(same(small, area(0.46, 0.455, 0.1, 0.1)));
        // A click that draws nothing still asks for the smallest area.
        let click = Area::drawn((0.3, 0.7), (0.3, 0.7));
        assert!(same(click, area(0.25, 0.65, 0.1, 0.1)));
        assert_eq!(SMALLEST_SIDE, 0.1);

        // And what is stored for a part keeps to it too.
        let mut edit = ten_seconds();
        assert!(edit.zoom(&[0], Some(area(0.5, 0.5, 0.01, 0.02))));
        let kept = edit.parts[0].zoom.unwrap();
        assert!(same(kept, area(0.455, 0.46, 0.1, 0.1)));
        assert!((kept.enlarged() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn an_area_drawn_at_the_edge_is_moved_inside_the_picture() {
        let corner = Area::drawn((0.9, 0.9), (1.0, 1.0));
        assert!(same(corner, area(0.9, 0.9, 0.1, 0.1)));
        let near = Area::drawn((0.0, 0.0), (0.02, 0.4));
        assert!(same(near, area(0.0, 0.0, 0.4, 0.4)));
        // A drag that left the picture ends at its edge.
        let outside = Area::drawn((0.5, 0.5), (1.4, 0.6));
        assert!(same(outside, area(0.5, 0.3, 0.5, 0.5)));
    }

    #[test]
    fn a_zoom_is_for_the_chosen_parts_or_the_one_playing() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(5.0);

        assert_eq!(edit.zoom_places(&[], 3.0), [1]);
        assert_eq!(edit.zoom_places(&[0, 2], 3.0), [0, 2]);
        // A place that is no part is not zoomed.
        assert_eq!(edit.zoom_places(&[9], 6.0), [2]);

        assert!(edit.zoom(&[0, 2], Some(Area::times(2.0))));
        let zooms: Vec<bool> = edit.parts.iter().map(|p| p.zoom.is_some()).collect();
        assert_eq!(zooms, [true, false, true]);
        assert!(edit.is_zoomed());
    }

    #[test]
    fn remove_zoom_shows_all_of_the_picture_again() {
        let mut edit = ten_seconds();
        let untouched = edit.clone();
        assert!(!edit.zoom(&[0], None), "there was no zoom to remove");

        assert!(edit.zoom(&[0], Some(Area::times(3.0))));
        assert!(!edit.zoom(&[0], Some(Area::times(3.0))), "the same again");
        assert!(edit.zoom(&[0], None));

        assert_eq!(edit, untouched);
        assert!(!edit.is_zoomed());
        assert_eq!(edit.shown_area(5.0), Area::WHOLE);
    }

    #[test]
    fn a_zoom_to_all_of_the_picture_is_no_zoom() {
        let mut edit = ten_seconds();

        assert!(!edit.zoom(&[0], Some(Area::WHOLE)));
        assert!(!edit.zoom(&[0], Some(Area::times(1.0))));

        assert!(!edit.is_zoomed());
    }

    #[test]
    fn a_zoom_eases_in_and_out_over_three_tenths_of_a_second() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(6.0);
        let zoom = area(0.5, 0.0, 0.5, 0.5);
        edit.zoom(&[1], Some(zoom));

        // Before and after the part nothing is zoomed.
        assert_eq!(edit.shown_area(1.99), Area::WHOLE);
        assert_eq!(edit.shown_area(6.0), Area::WHOLE);
        // It starts from all of the picture, is half way after half the
        // ease, and there after all of it.
        assert_eq!(edit.shown_area(2.0), Area::WHOLE);
        assert!(same(edit.shown_area(2.15), area(0.25, 0.0, 0.75, 0.75)));
        assert!(same(edit.shown_area(2.3), zoom));
        assert!(same(edit.shown_area(4.0), zoom));
        // And goes out the same way before the part ends.
        assert!(same(edit.shown_area(5.7), zoom));
        assert!(same(edit.shown_area(5.85), area(0.25, 0.0, 0.75, 0.75)));
        assert_eq!(EASE, 0.3);
    }

    #[test]
    fn the_ease_is_slow_at_both_ends() {
        let mut edit = ten_seconds();
        edit.zoom(&[0], Some(Area::times(2.0)));

        // A tenth of the way through the ease, far less than a tenth of
        // the zoom is there; nine tenths through, far more than nine.
        let early = edit.shown_area(0.03).width;
        let late = edit.shown_area(0.27).width;
        assert!((early - (1.0 - 0.5 * 0.028)).abs() < 1e-9, "{early}");
        assert!((late - (1.0 - 0.5 * 0.972)).abs() < 1e-9, "{late}");
    }

    #[test]
    fn a_zoom_shorter_than_both_eases_goes_half_in_and_half_out() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(2.4);
        edit.zoom(&[1], Some(Area::times(2.0)));

        assert_eq!(edit.shown_area(2.0), Area::WHOLE);
        assert!(same(edit.shown_area(2.2), Area::times(2.0)));
        assert!(same(edit.shown_area(2.1), area(0.125, 0.125, 0.75, 0.75)));
        assert!(same(edit.shown_area(2.3), area(0.125, 0.125, 0.75, 0.75)));
    }

    #[test]
    fn a_cut_that_only_marks_does_not_move_the_zoom() {
        let mut edit = ten_seconds();
        edit.zoom(&[0], Some(Area::times(2.0)));

        // Both halves of a split part keep its zoom, and it holds across
        // the cut.
        assert!(edit.split(5.0));
        assert_eq!(edit.parts[1].zoom, Some(Area::times(2.0)));
        assert!(same(edit.shown_area(4.95), Area::times(2.0)));
        assert!(same(edit.shown_area(5.0), Area::times(2.0)));
        assert!(same(edit.shown_area(5.05), Area::times(2.0)));

        // Another zoom after the cut is its own: each eases by itself.
        edit.zoom(&[1], Some(Area::times(3.0)));
        assert_eq!(edit.shown_area(5.0), Area::WHOLE);
        assert!(edit.shown_area(4.95).width > 0.5);
    }

    #[test]
    fn where_footage_was_cut_out_each_side_eases_by_itself() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.split(6.0);
        edit.zoom(&[0, 1, 2], Some(Area::times(2.0)));
        edit.delete(&[1]);

        assert_eq!(edit.shown_area(4.0), Area::WHOLE);
        assert!(same(edit.shown_area(3.0), Area::times(2.0)));
        assert!(same(edit.shown_area(5.0), Area::times(2.0)));
    }

    #[test]
    fn a_draft_keeps_its_zoom() {
        use std::time::UNIX_EPOCH;

        let dir = tempfile::TempDir::new().unwrap();
        let video = dir.path().join("a.mp4");
        std::fs::write(&video, b"a video").unwrap();
        let drafts = crate::edit::drafts::Drafts::in_folder(&dir.path().join("drafts"));
        let mut edit = Edit::of(&video, Duration::from_secs(10));
        edit.split(4.0);
        edit.zoom(&[1], Some(Area::drawn((0.1, 0.2), (0.4, 0.3))));

        drafts.save(&edit, UNIX_EPOCH).unwrap();

        assert_eq!(drafts.of(&video, Duration::from_secs(10)), Some(edit));
    }

    #[test]
    fn a_zoom_is_stored_with_its_part_and_an_older_edit_still_reads() {
        let mut edit = ten_seconds();
        edit.zoom(&[0], Some(Area::times(2.0)));

        let stored = serde_json::to_string(&edit).unwrap();
        let read: Edit = serde_json::from_str(&stored).unwrap();
        assert_eq!(read, edit);
        assert!(
            stored.contains(r#""zoom":{"left":0.25,"top":0.25,"width":0.5,"height":0.5}"#),
            "{stored}"
        );

        let older = r#"{"source":"video.mp4","parts":[{"start":0.0,"end":10.0}]}"#;
        let read: Edit = serde_json::from_str(older).unwrap();
        assert_eq!(read, ten_seconds());
    }
}
