//! Speed, reverse and hold: how fast and which way each part plays.
//!
//! A part plays at a speed from [`SLOWEST`] to [`FASTEST`] times as fast as
//! it was recorded, forwards or backwards, or it is a hold: one picture of
//! the source that stays for a while. Two neighbouring parts that play
//! forwards at different speeds can ease into each other, when either is
//! marked `smooth`: for up to [`LONGEST_EASE`] around the cut the speed
//! goes in a straight line from the one to the other.
//!
//! All of it comes down to [`Edit::runs`]: the edit as stretches of time
//! in which the source goes by at a steady or steadily changing speed.
//! Everything that asks "which moment of the source plays when" is
//! answered from the runs, here and in the media crate, which decodes the
//! pictures and the sound of a run (`recorder_media::PacedDecoder`). So
//! the preview and the export cannot disagree.

use super::{CUTS_APART, Edit, Part};

/// The speed of a part that plays as it was recorded.
pub const NORMAL: f64 = 1.0;
/// The slowest and the fastest a part plays.
pub const SLOWEST: f64 = 0.25;
pub const FASTEST: f64 = 4.0;
/// The speeds offered as one click.
pub const PRESETS: [f64; 6] = [0.25, 0.5, 1.0, 1.5, 2.0, 3.0];
/// How long a new hold stays, in seconds, and how short and long one can
/// be made.
pub const HOLD: f64 = 2.0;
pub const SHORTEST_HOLD: f64 = 0.2;
pub const LONGEST_HOLD: f64 = 10.0;
/// The longest an ease between two speeds takes, in seconds: half of it on
/// each side of the cut.
pub const LONGEST_EASE: f64 = 0.5;
/// How many bytes of pictures a part played backwards may come to, each
/// picture counted at a byte and a half per pixel. About 16 seconds of
/// 1920 by 1080 at 60 pictures a second.
pub const REVERSE_LIMIT: f64 = 3_000_000_000.0;
/// A hold at the very end of the edit, or before a part that plays
/// backwards, shows the picture on show this long before that part's end,
/// in seconds: its last one, whatever the frame rate.
const BEFORE_THE_END: f64 = 0.001;

pub(super) fn normal() -> f64 {
    NORMAL
}

// The three below are serde's: what is left out of a stored edit.
pub(super) fn is_normal(speed: &f64) -> bool {
    *speed == NORMAL
}

pub(super) fn is_off(on: &bool) -> bool {
    !*on
}

pub(super) fn is_nothing(seconds: &f64) -> bool {
    *seconds == 0.0
}

/// A stretch of the edit in which the source goes by in one way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    /// The edit time at which it starts, in seconds.
    pub at: f64,
    /// How long it plays for, in seconds.
    pub length: f64,
    /// The time in the source at which it starts playing.
    pub source: f64,
    /// The time in the source it has reached when it ends: before
    /// `source` for a run that plays backwards, and `source` for a hold.
    pub until: f64,
    pub way: Way,
}

/// How the source goes by during a run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    /// Forwards, at a speed that goes in a straight line from `from` to
    /// `to` over the run. The two are the same outside an ease.
    Forward { from: f64, to: f64 },
    /// Backwards at a steady speed, in silence.
    Backward { speed: f64 },
    /// One picture stays, in silence.
    Hold,
}

impl Run {
    /// The time in the source that plays `time` seconds into the run.
    pub fn source_at(&self, time: f64) -> f64 {
        let time = time.clamp(0.0, self.length);
        match self.way {
            Way::Forward { from, to } if from == to => (self.source + from * time).min(self.until),
            Way::Forward { from, to } => {
                let gained = (to - from) * time * time / (2.0 * self.length);
                (self.source + from * time + gained).min(self.until)
            }
            Way::Backward { speed } => (self.source - speed * time).max(self.until),
            Way::Hold => self.source,
        }
    }

    /// How many seconds into the run the source's time `source` plays.
    pub fn time_of(&self, source: f64) -> f64 {
        let time = match self.way {
            Way::Forward { from, to } if from == to => (source - self.source) / from,
            Way::Forward { from, to } => {
                // The source gone by after a time t is from*t + a*t*t.
                let a = (to - from) / (2.0 * self.length);
                let gone = (source - self.source).max(0.0);
                (-from + (from * from + 4.0 * a * gone).max(0.0).sqrt()) / (2.0 * a)
            }
            Way::Backward { speed } => (self.source - source) / speed,
            Way::Hold => 0.0,
        };
        time.clamp(0.0, self.length)
    }
}

impl Part {
    /// Whether it is a hold: one picture that stays.
    pub fn is_hold(&self) -> bool {
        self.hold > 0.0
    }

    /// A hold of the picture the source shows at `source`.
    fn held(source: f64, video: usize) -> Self {
        Self {
            hold: HOLD,
            video,
            ..Self::new(source, source)
        }
    }

    /// Whether it plays its stretch of the source forwards.
    fn plays_forward(&self) -> bool {
        !self.is_hold() && !self.reversed
    }
}

/// The speed two neighbouring parts meet at, if they ease into each
/// other: both play forwards, at different speeds, and either is smooth.
fn meet(before: &Part, after: &Part) -> Option<f64> {
    let eased = before.plays_forward()
        && after.plays_forward()
        && (before.smooth || after.smooth)
        && (before.speed - after.speed).abs() > 1e-9;
    eased.then_some((before.speed + after.speed) / 2.0)
}

/// `runs` of one video, in order, with neighbours that go on from each
/// other in the source at the same steady speed made one.
pub(super) fn joined<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Vec<Run> {
    let mut joined: Vec<Run> = Vec::new();
    for run in runs.into_iter().copied() {
        let steady = |run: &Run| match run.way {
            Way::Forward { from, to } if from == to => Some(from),
            _ => None,
        };
        match joined.last_mut() {
            Some(last)
                if last.until == run.source
                    && steady(last).is_some()
                    && steady(last) == steady(&run) =>
            {
                last.length += run.length;
                last.until = run.until;
            }
            _ => joined.push(run),
        }
    }
    joined
}

/// The runs of each part, with the edit time each starts at.
pub(super) fn part_runs(edit: &Edit) -> Vec<Vec<Run>> {
    let parts = &edit.parts;
    let mut at = 0.0;
    let mut all = Vec::with_capacity(parts.len());
    for (place, part) in parts.iter().enumerate() {
        let mut runs = Vec::new();
        let mut run = |length: f64, source: f64, until: f64, way: Way| {
            if length > 0.0 {
                runs.push(Run {
                    at,
                    length,
                    source,
                    until,
                    way,
                });
                at += length;
            }
        };
        let speed = part.speed;
        if part.is_hold() {
            run(part.hold, part.start, part.start, Way::Hold);
        } else if part.reversed {
            let way = Way::Backward { speed };
            run(part.length() / speed, part.end, part.start, way);
        } else {
            // An ease takes at most half of its share of the time, and at
            // most half of the part, so that two never overlap.
            let ease = |with: Option<f64>| {
                with.map(|met| {
                    let mean = (speed + met) / 2.0;
                    let source = (LONGEST_EASE / 2.0 * mean).min(part.length() / 2.0);
                    (met, source, source / mean)
                })
            };
            let before = place.checked_sub(1).and_then(|before| parts.get(before));
            let eased_in = ease(before.and_then(|before| meet(before, part)));
            let eased_out = ease(parts.get(place + 1).and_then(|after| meet(part, after)));
            let steady_from = part.start + eased_in.map_or(0.0, |(_, source, _)| source);
            let steady_to = part.end - eased_out.map_or(0.0, |(_, source, _)| source);
            if let Some((met, _, time)) = eased_in {
                let way = Way::Forward {
                    from: met,
                    to: speed,
                };
                run(time, part.start, steady_from, way);
            }
            let way = Way::Forward {
                from: speed,
                to: speed,
            };
            run(
                (steady_to - steady_from) / speed,
                steady_from,
                steady_to,
                way,
            );
            if let Some((met, _, time)) = eased_out {
                let way = Way::Forward {
                    from: speed,
                    to: met,
                };
                run(time, steady_to, part.end, way);
            }
        }
        all.push(runs);
    }
    all
}

pub(super) fn source_time(edit: &Edit, at: f64) -> f64 {
    let place = edit.part_at(at);
    let runs = &part_runs(edit)[place];
    let run = runs.iter().rev().find(|run| run.at <= at).or(runs.first());
    match run {
        Some(run) => run.source_at(at - run.at),
        None => edit.parts[place].start,
    }
}

pub(super) fn edit_time(edit: &Edit, source: f64) -> f64 {
    edit_time_in(edit, 0, source)
}

/// The edit time at which the time `source` of the video `video` plays
/// (#70): as [`edit_time`], among the parts of that video only. A time
/// after its last part gives the start of what follows it.
pub(super) fn edit_time_in(edit: &Edit, video: usize, source: f64) -> f64 {
    let all = part_runs(edit);
    let mut end = 0.0;
    for (part, runs) in edit.parts.iter().zip(&all) {
        let Some(first) = runs.first() else {
            continue;
        };
        if part.video > video {
            return first.at;
        }
        if part.video == video && !part.is_hold() && source < part.end {
            if source <= part.start {
                // Cut out: the next part that is kept, from where it
                // starts. A part played backwards ends on this time.
                return match part.reversed {
                    true => first.at + first.length,
                    false => first.at,
                };
            }
            let inside = |run: &&Run| source < run.source.max(run.until);
            let run = runs.iter().find(inside).unwrap_or(first);
            return run.at + run.time_of(source);
        }
        end = runs.last().map_or(end, |last| last.at + last.length);
    }
    end
}

/// The longest stretch of a video, in seconds, that can be played
/// backwards within [`REVERSE_LIMIT`], for a picture of this size at this
/// many pictures a second.
pub fn longest_reverse(width: u32, height: u32, pictures_a_second: f64) -> f64 {
    let picture = f64::from(width.max(1)) * f64::from(height.max(1)) * 1.5;
    REVERSE_LIMIT / (picture * pictures_a_second.max(1.0))
}

impl Edit {
    /// The edit as runs, in the order they play. Neighbours that go on
    /// from each other in the source at the same steady speed are one run:
    /// where a cut changed nothing, nothing shows. Two edits with the same
    /// runs show the same pictures and play the same sound.
    pub fn runs(&self) -> Vec<Run> {
        // Joined videos (#70): runs of two videos are never one.
        let all = part_runs(self);
        let mut runs = Vec::new();
        let mut from = 0;
        for place in 1..=self.parts.len() {
            if place == self.parts.len() || self.parts[place].video != self.parts[from].video {
                runs.extend(joined(all[from..place].iter().flatten()));
                from = place;
            }
        }
        runs
    }

    /// How long each part plays for, in seconds.
    pub fn lengths(&self) -> Vec<f64> {
        let lengths = |runs: Vec<Run>| runs.iter().map(|run| run.length).sum();
        part_runs(self).into_iter().map(lengths).collect()
    }

    /// Whether every part plays forwards as it was recorded: nothing here
    /// changes a picture or a sound of the source.
    pub fn plays_as_recorded(&self) -> bool {
        self.parts
            .iter()
            .all(|part| part.plays_forward() && part.speed == NORMAL)
    }

    /// Makes the parts at `places` play at `speed` times the speed they
    /// were recorded at, or every part when `places` is empty. The speed
    /// is kept between [`SLOWEST`] and [`FASTEST`]; a hold has none.
    /// Returns whether anything changed.
    pub fn set_speed(&mut self, places: &[usize], speed: f64) -> bool {
        if !speed.is_finite() {
            return false;
        }
        let speed = speed.clamp(SLOWEST, FASTEST);
        self.each(places, |part| {
            let changes = !part.is_hold() && part.speed != speed;
            if changes {
                part.speed = speed;
            }
            changes
        })
    }

    /// Plays the parts at `places` backwards, or forwards again when all
    /// of them already play backwards. A part that holds more than
    /// `longest` seconds of the source is left as it is
    /// ([`longest_reverse`]), and so is a hold. Returns whether anything
    /// changed.
    pub fn reverse(&mut self, places: &[usize], longest: f64) -> bool {
        if places.is_empty() {
            return false;
        }
        let all_reversed = (self.parts.iter().enumerate())
            .filter(|(place, part)| places.contains(place) && !part.is_hold())
            .all(|(_, part)| part.reversed);
        self.each(places, |part| {
            let reversed = !all_reversed && (part.reversed || part.length() <= longest + 1e-9);
            let changes = !part.is_hold() && part.reversed != reversed;
            if changes {
                part.reversed = reversed;
            }
            changes
        })
    }

    /// Whether [`reverse`](Self::reverse) of the parts at `places` would
    /// leave one out for holding more than `longest` seconds.
    pub fn too_long_to_reverse(&self, places: &[usize], longest: f64) -> bool {
        (self.parts.iter().enumerate()).any(|(place, part)| {
            places.contains(&place) && part.plays_forward() && part.length() > longest + 1e-9
        })
    }

    /// Adds a hold at the edit time `at`: the picture on show then stays
    /// for [`HOLD`] seconds before the edit plays on. The part playing
    /// there is cut in two around it; on a cut the hold goes between the
    /// two parts. Returns whether it did: a part that cannot be cut there
    /// ([`Edit::split`]) gets no hold.
    pub fn hold(&mut self, at: f64) -> bool {
        let length = self.length();
        let at = at.clamp(0.0, length);
        let mut cuts = self.starts();
        cuts.push(length);
        if let Some(place) = cuts.iter().position(|cut| (cut - at).abs() < CUTS_APART) {
            let source = match place == self.parts.len() {
                // At the very end the last picture is the one on show.
                true => (self.source_time(length) - BEFORE_THE_END).max(0.0),
                // A part that plays backwards starts on the last picture
                // it holds.
                false if self.parts[place].reversed && !self.parts[place].is_hold() => {
                    (self.parts[place].end - BEFORE_THE_END).max(0.0)
                }
                false => self.source_time(cuts[place]),
            };
            // A hold is of the video whose picture it shows.
            let video = self.parts[place.min(self.parts.len() - 1)].video;
            self.parts.insert(place, Part::held(source, video));
            return true;
        }
        let place = self.part_at(at);
        let source = self.source_time(at);
        if !self.split(at) {
            return false;
        }
        let video = self.parts[place].video;
        self.parts.insert(place + 1, Part::held(source, video));
        true
    }

    /// Makes the hold at `place` stay for `seconds`, kept between
    /// [`SHORTEST_HOLD`] and [`LONGEST_HOLD`]. Returns whether anything
    /// changed: a part that is not a hold has no such length.
    pub fn set_hold(&mut self, place: usize, seconds: f64) -> bool {
        let Some(part) = self.parts.get_mut(place).filter(|part| part.is_hold()) else {
            return false;
        };
        if !seconds.is_finite() {
            return false;
        }
        let seconds = seconds.clamp(SHORTEST_HOLD, LONGEST_HOLD);
        let changes = part.hold != seconds;
        part.hold = seconds;
        changes
    }

    /// Where in this edit the playhead belongs when it was at `at` in
    /// `before`, an edit of the same parts that plays them another way:
    /// as far through the part it was in. A part that has turned round
    /// is counted from its other end, which keeps the picture.
    pub fn time_kept(&self, before: &Edit, at: f64) -> f64 {
        let place = before.part_at(at);
        let (Some(was), Some(is)) = (before.parts.get(place), self.parts.get(place)) else {
            return at.min(self.length());
        };
        let (was_at, was_long) = (before.starts()[place], before.lengths()[place]);
        let mut share = match was_long > 0.0 {
            true => ((at - was_at) / was_long).clamp(0.0, 1.0),
            false => 0.0,
        };
        if was.reversed != is.reversed {
            share = 1.0 - share;
        }
        self.starts()[place] + share * self.lengths()[place]
    }

    /// Makes the speed of the parts at `places` ease into a neighbour's
    /// that plays at another, or stops it doing so. Returns whether
    /// anything changed.
    pub fn set_smooth(&mut self, places: &[usize], smooth: bool) -> bool {
        if places.is_empty() {
            return false;
        }
        self.each(places, |part| {
            let changes = !part.is_hold() && part.smooth != smooth;
            if changes {
                part.smooth = smooth;
            }
            changes
        })
    }

    /// Does `change` to each part at `places`, or to every part when
    /// `places` is empty. Returns whether any of them said it changed.
    fn each(&mut self, places: &[usize], mut change: impl FnMut(&mut Part) -> bool) -> bool {
        let mut changed = false;
        for (place, part) in self.parts.iter_mut().enumerate() {
            if places.is_empty() || places.contains(&place) {
                changed |= change(part);
            }
        }
        changed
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

    /// Ten seconds cut at 2 s and at 6 s of the source.
    fn three_parts() -> Edit {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(6.0);
        edit
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_whole_video_at_twice_the_speed_runs_half_as_long() {
        let mut edit = ten_seconds();

        assert!(edit.set_speed(&[], 2.0));

        assert_eq!(edit.length(), 5.0);
        assert_eq!(edit.source_time(1.0), 2.0);
        assert_eq!(edit.edit_time(8.0), 4.0);
    }

    #[test]
    fn a_chosen_part_alone_changes_speed_and_the_parts_after_it_move() {
        let mut edit = three_parts();

        assert!(edit.set_speed(&[1], 0.5));

        // Two seconds as recorded, four seconds at half speed, four more.
        assert_eq!(edit.lengths(), [2.0, 8.0, 4.0]);
        assert_eq!(edit.starts(), [0.0, 2.0, 10.0]);
        assert_eq!(edit.length(), 14.0);
        assert_eq!(edit.source_time(4.0), 3.0);
        assert_eq!(edit.source_time(11.0), 7.0);
        assert_eq!(edit.edit_time(7.0), 11.0);
    }

    #[test]
    fn a_speed_stays_between_a_quarter_and_four_times() {
        let mut edit = ten_seconds();

        edit.set_speed(&[], 0.01);
        assert_eq!(edit.parts[0].speed, 0.25);
        edit.set_speed(&[], 99.0);
        assert_eq!(edit.parts[0].speed, 4.0);

        assert!(!edit.set_speed(&[], 4.0), "nothing changed");
        assert!(!edit.set_speed(&[], f64::NAN));
        assert_eq!(PRESETS, [0.25, 0.5, 1.0, 1.5, 2.0, 3.0]);
    }

    #[test]
    fn a_split_in_a_faster_part_cuts_the_source_where_it_plays() {
        let mut edit = ten_seconds();
        edit.set_speed(&[], 2.0);

        assert!(edit.split(1.5));

        assert_eq!((edit.parts[0].start, edit.parts[0].end), (0.0, 3.0));
        assert_eq!((edit.parts[1].start, edit.parts[1].end), (3.0, 10.0));
        assert_eq!(edit.parts[1].speed, 2.0);
        // The shortest part is a tenth of a second as it plays.
        assert!(!edit.split(1.55));
        assert!(edit.split(1.6));
    }

    #[test]
    fn a_reversed_part_plays_its_source_from_the_end() {
        let mut edit = three_parts();

        assert!(edit.reverse(&[1], 16.0));

        assert!(edit.parts[1].reversed);
        assert_eq!(edit.length(), 10.0);
        // The part holds 2 s to 6 s of the source and plays from 2 s.
        assert_eq!(edit.source_time(2.0), 6.0);
        assert_eq!(edit.source_time(3.0), 5.0);
        assert_eq!(edit.edit_time(5.0), 3.0);
        assert_eq!(
            edit.runs()[1],
            Run {
                at: 2.0,
                length: 4.0,
                source: 6.0,
                until: 2.0,
                way: Way::Backward { speed: 1.0 }
            }
        );

        // Asked again, it plays forwards again.
        assert!(edit.reverse(&[1], 16.0));
        assert!(!edit.parts[1].reversed);
    }

    #[test]
    fn a_reversed_part_at_half_speed_takes_twice_as_long() {
        let mut edit = three_parts();
        edit.reverse(&[1], 16.0);

        edit.set_speed(&[1], 0.5);

        assert_eq!(edit.lengths(), [2.0, 8.0, 4.0]);
        assert_eq!(edit.source_time(4.0), 5.0);
    }

    #[test]
    fn a_part_too_long_for_the_limit_is_not_reversed() {
        let mut edit = three_parts();

        // The middle part holds four seconds.
        assert!(edit.too_long_to_reverse(&[1], 3.9));
        assert!(!edit.reverse(&[1], 3.9));
        assert!(!edit.parts[1].reversed);

        assert!(!edit.too_long_to_reverse(&[1], 4.0));
        assert!(edit.reverse(&[1], 4.0));
        assert!(!edit.reverse(&[], 16.0), "no part was chosen");
    }

    #[test]
    fn the_limit_is_about_sixteen_seconds_of_1080p_at_60() {
        let longest = longest_reverse(1920, 1080, 60.0);
        assert!((16.0..16.2).contains(&longest), "{longest}");

        // Four times the pixels, a quarter of the time.
        assert!(close(longest_reverse(3840, 2160, 60.0), longest / 4.0));
        assert!(close(longest_reverse(1920, 1080, 30.0), longest * 2.0));
    }

    #[test]
    fn a_reversed_part_cannot_be_split() {
        let mut edit = three_parts();
        edit.reverse(&[1], 16.0);

        assert!(!edit.split(4.0));
        assert!(edit.split(8.0), "the part after it can");
    }

    #[test]
    fn a_hold_keeps_the_picture_at_the_playhead_for_two_seconds() {
        let mut edit = ten_seconds();

        assert!(edit.hold(4.0));

        let parts: Vec<(f64, f64, f64)> = edit
            .parts
            .iter()
            .map(|p| (p.start, p.end, p.hold))
            .collect();
        assert_eq!(parts, [(0.0, 4.0, 0.0), (4.0, 4.0, 2.0), (4.0, 10.0, 0.0)]);
        assert_eq!(edit.length(), 12.0);
        assert_eq!(edit.lengths(), [4.0, 2.0, 6.0]);
        // The picture stays while the hold lasts, then the video goes on.
        assert_eq!(edit.source_time(4.0), 4.0);
        assert_eq!(edit.source_time(5.9), 4.0);
        assert_eq!(edit.source_time(7.0), 5.0);
        assert_eq!(edit.runs()[1].way, Way::Hold);
    }

    #[test]
    fn a_hold_on_a_cut_goes_between_the_two_parts() {
        let mut edit = three_parts();

        assert!(edit.hold(2.0));
        assert!(edit.hold(0.0));

        let holds: Vec<bool> = edit.parts.iter().map(Part::is_hold).collect();
        assert_eq!(holds, [true, false, true, false, false]);
        assert_eq!(edit.parts[0].start, 0.0);
        assert_eq!(edit.parts[2].start, 2.0);
    }

    #[test]
    fn a_hold_at_the_end_keeps_the_last_picture() {
        let mut edit = ten_seconds();

        assert!(edit.hold(10.0));

        assert!(edit.parts[1].is_hold());
        // A moment before the end: the last picture is on show then.
        assert!(close(edit.parts[1].start, 9.999));
        assert_eq!(edit.length(), 12.0);
    }

    #[test]
    fn a_hold_on_a_joined_video_holds_a_picture_of_that_video() {
        let mut edit = ten_seconds();
        assert!(edit.join(Path::new("other.mp4"), Duration::from_secs(4)));

        // In the middle of the joined video, on the cut before it, and at
        // the very end.
        assert!(edit.hold(12.0));
        assert!(edit.hold(10.0));
        let length = edit.length();
        assert!(edit.hold(length));

        let holds: Vec<(usize, f64)> = edit
            .parts
            .iter()
            .filter(|part| part.is_hold())
            .map(|part| (part.video, part.start))
            .collect();
        assert_eq!(holds.len(), 3);
        assert!(holds.iter().all(|(video, _)| *video == 1), "{holds:?}");
        assert!(close(holds[0].1, 0.0) && close(holds[1].1, 2.0));
    }

    #[test]
    fn a_hold_before_a_part_that_plays_backwards_keeps_its_first_picture_shown() {
        let mut edit = three_parts();
        edit.reverse(&[1], 16.0);

        assert!(edit.hold(2.0));

        // The part holds 2 s to 6 s and starts on its last picture.
        assert!(close(edit.parts[1].start, 5.999));
    }

    #[test]
    fn a_hold_is_not_added_where_a_part_cannot_be_cut() {
        let mut edit = three_parts();
        edit.reverse(&[1], 16.0);
        let before = edit.clone();

        // In a part that plays backwards.
        assert!(!edit.hold(4.0));
        // Too close to a cut for the piece left over, yet not on it.
        assert!(!edit.hold(0.05));
        assert_eq!(edit, before);

        // In a hold.
        edit.hold(8.0);
        let before = edit.clone();
        assert!(!edit.hold(9.0));
        assert_eq!(edit, before);
    }

    #[test]
    fn a_hold_s_length_is_adjusted_between_a_fifth_of_a_second_and_ten() {
        let mut edit = ten_seconds();
        edit.hold(4.0);

        assert!(edit.set_hold(1, 0.5));
        assert_eq!(edit.length(), 10.5);
        edit.set_hold(1, 0.0);
        assert_eq!(edit.parts[1].hold, 0.2);
        edit.set_hold(1, 60.0);
        assert_eq!(edit.parts[1].hold, 10.0);

        assert!(!edit.set_hold(1, 10.0), "nothing changed");
        assert!(!edit.set_hold(0, 1.0), "not a hold");
        assert!(!edit.set_hold(9, 1.0), "no such part");
    }

    #[test]
    fn a_hold_has_no_speed_and_no_direction_and_is_not_split() {
        let mut edit = ten_seconds();
        edit.hold(4.0);

        edit.set_speed(&[], 2.0);
        assert_eq!(edit.parts[1].speed, 1.0);
        assert_eq!(edit.lengths(), [2.0, 2.0, 3.0]);
        assert!(!edit.reverse(&[1], 16.0));
        assert!(!edit.split(3.0));
    }

    #[test]
    fn deleting_a_hold_joins_the_video_again() {
        let mut edit = ten_seconds();
        edit.hold(4.0);

        assert!(edit.delete(&[1]));

        assert_eq!(edit.length(), 10.0);
        assert_eq!(edit.runs().len(), 1, "one unbroken run");
    }

    #[test]
    fn cuts_that_change_nothing_leave_the_runs_as_they_were() {
        let whole = ten_seconds();
        let cut = three_parts();

        assert_eq!(cut.runs(), whole.runs());
        assert_eq!(
            whole.runs(),
            [Run {
                at: 0.0,
                length: 10.0,
                source: 0.0,
                until: 10.0,
                way: Way::Forward { from: 1.0, to: 1.0 }
            }]
        );
        assert!(whole.plays_as_recorded());
    }

    #[test]
    fn neighbours_at_different_speeds_ease_into_each_other_when_asked() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.set_speed(&[1], 3.0);
        let abrupt = edit.runs();
        assert_eq!(abrupt.len(), 2);

        assert!(edit.set_smooth(&[1], true));

        // They meet at twice the speed, a quarter of a second each side.
        let runs = edit.runs();
        let ways: Vec<Way> = runs.iter().map(|run| run.way).collect();
        assert_eq!(
            ways,
            [
                Way::Forward { from: 1.0, to: 1.0 },
                Way::Forward { from: 1.0, to: 2.0 },
                Way::Forward { from: 2.0, to: 3.0 },
                Way::Forward { from: 3.0, to: 3.0 },
            ]
        );
        assert!(close(runs[1].length, 0.25) && close(runs[2].length, 0.25));
        // A run goes on where the one before it stopped, in both times.
        for pair in runs.windows(2) {
            assert!(close(pair[0].at + pair[0].length, pair[1].at));
            assert_eq!(pair[0].until, pair[1].source);
        }
        assert_eq!((runs[0].source, runs[3].until), (0.0, 10.0));
        // The ease on the slow side covers 0.375 s of the source in a
        // quarter of a second, the one on the fast side 0.625 s.
        assert!(close(runs[1].until - runs[1].source, 0.375));
        assert!(close(runs[2].until - runs[2].source, 0.625));
        assert!(close(edit.length(), runs[3].at + runs[3].length));
    }

    #[test]
    fn inside_an_ease_the_source_goes_by_faster_and_faster() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.set_speed(&[1], 3.0);
        edit.set_smooth(&[0], true);
        let ease = edit.runs()[1];

        // Half-way through the first ease the speed is 1.5: the source
        // gone by is the mean of 1 and 1.5 times an eighth of a second.
        let half = ease.source_at(0.125);
        assert!(close(half - ease.source, 1.25 * 0.125));
        assert!(close(ease.time_of(half), 0.125));
        assert!(close(ease.source_at(ease.length), ease.until));
        // And both ways through the edit.
        for at in [0.5, 3.7, 3.9, 4.0, 4.1, 4.5, 5.0] {
            let source = edit.source_time(at);
            assert!(close(edit.edit_time(source), at), "{at}");
        }
    }

    #[test]
    fn nothing_eases_into_a_hold_or_a_reversed_part_or_the_same_speed() {
        let mut edit = three_parts();
        edit.set_smooth(&[0, 1, 2], true);
        assert_eq!(edit.runs().len(), 1, "one speed throughout");

        edit.set_speed(&[1], 2.0);
        assert_eq!(edit.runs().len(), 7);

        edit.reverse(&[1], 16.0);
        assert_eq!(edit.runs().len(), 3);

        let mut edit = ten_seconds();
        edit.hold(4.0);
        edit.set_speed(&[2], 2.0);
        edit.set_smooth(&[0, 2], true);
        assert_eq!(edit.runs().len(), 3);
    }

    #[test]
    fn an_ease_takes_no_more_than_half_of_a_short_part() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.split(4.2);
        edit.set_speed(&[1], 2.0);
        edit.set_smooth(&[1], true);

        let runs = edit.runs();

        // The short part is all ease: in from 1.5, out to 1.5.
        assert_eq!(runs.len(), 6);
        assert!(close(runs[2].until - runs[2].source, 0.1));
        assert!(close(runs[3].until - runs[3].source, 0.1));
        assert!(close(runs[5].until, 10.0));
    }

    #[test]
    fn an_edit_from_before_speeds_reads_as_recorded_and_new_fields_are_stored() {
        let old = r#"{"source":"video.mp4","parts":[{"start":0.0,"end":2.5}]}"#;
        let read: Edit = serde_json::from_str(old).unwrap();
        assert_eq!(read.parts, [Part::new(0.0, 2.5)]);
        // What is as recorded is left out.
        assert_eq!(serde_json::to_string(&read).unwrap(), old);

        let mut edit = ten_seconds();
        edit.hold(4.0);
        edit.set_speed(&[0], 0.5);
        edit.set_smooth(&[0], true);
        edit.reverse(&[2], 16.0);
        let stored = serde_json::to_string(&edit).unwrap();
        assert_eq!(serde_json::from_str::<Edit>(&stored).unwrap(), edit);
        assert!(stored.contains(r#""speed":0.5"#) && stored.contains(r#""hold":2.0"#));
    }

    #[test]
    fn the_playhead_stays_as_far_through_its_part_when_the_part_plays_another_way() {
        let mut before = Edit::of(Path::new("a.mp4"), Duration::from_secs(4));
        before.split(2.0);
        before.hold(2.0);
        // Two seconds, a hold of two, two seconds.
        let mut longer = before.clone();
        longer.set_hold(1, 5.0);
        assert_eq!(longer.time_kept(&before, 2.0), 2.0);
        assert_eq!(longer.time_kept(&before, 3.0), 4.5);
        assert_eq!(longer.time_kept(&before, 5.0), 8.0);

        let mut faster = before.clone();
        faster.set_speed(&[0], 2.0);
        assert_eq!(faster.time_kept(&before, 1.0), 0.5);
        assert_eq!(faster.time_kept(&before, 5.0), 4.0);

        let mut backwards = before.clone();
        backwards.reverse(&[0], 16.0);
        assert_eq!(backwards.time_kept(&before, 0.5), 1.5);
    }

    #[test]
    fn a_zoom_eases_in_and_out_over_the_time_its_part_plays_for() {
        let mut edit = Edit::of(Path::new("a.mp4"), Duration::from_secs(4));
        edit.parts[0].zoom = Some(crate::edit::Area::times(2.0));
        edit.set_speed(&[], 2.0);
        // Four seconds of footage in two: all of the picture at both
        // ends, and the same way in as out.
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert_eq!(edit.shown_area(1.0), crate::edit::Area::times(2.0));
        let (start, end) = (edit.shown_area(0.1), edit.shown_area(1.9));
        assert!(near(start.enlarged(), end.enlarged()), "{start:?} {end:?}");
        assert!(start.enlarged() < 2.0);
    }
}
