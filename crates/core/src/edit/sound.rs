//! The sound of an edit (#70): the level of each recorded sound track, the
//! fades at the edit's two ends, the sounds added to it, and the videos
//! joined at its end.
//!
//! - **Levels.** A video has a [`Level`] for each of its sound tracks, and
//!   a part can have levels of its own in their place. [`weights`] is the
//!   one place that says what the levels make of a file's tracks: how much
//!   of each goes into what is heard, and how loud each is written to an
//!   export by itself. A recording's first track is its full mix, which
//!   cannot be taken apart: while the tracks after it are untouched the
//!   full mix is what is heard, and once one of them is changed the mix is
//!   made from those tracks instead. The first track's own level is the
//!   level of everything.
//! - **Fades.** The whole edit's sound comes in over
//!   [`Edit::fade_in`] seconds and goes out over [`Edit::fade_out`].
//! - **Added sounds.** An [`AddedSound`] is a sound file heard from a time
//!   in the edit. Removing a part moves the pictures after it and leaves
//!   every added sound where it is.
//! - **Joined videos.** [`Edit::join`] puts another video at the end, as a
//!   part like any other; [`Edit::file_of`] says which video a part is a
//!   stretch of.
//!
//! [`Edit::heard`] is everything that decides what an edit sounds like.
//! The media crate mixes it (`recorder_media::EditSound`), for the preview
//! and for the export alike, and fades every cut for a few milliseconds
//! there so that it does not click.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::pace::{self, Run, Way};
use super::{Edit, Part, time};

/// How many sound tracks of a video have a level: a recording's full mix
/// and the five sound rows that have a track of their own. A track after
/// these is heard as it is.
pub const TRACKS: usize = 6;
/// The loudest a track can be made, as a percentage.
pub const LOUDEST: u16 = 200;
/// The longest a fade can be, in seconds.
pub const LONGEST_FADE: f64 = 10.0;

/// How loud one sound track is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level {
    /// From 0 to [`LOUDEST`]; 100 is as recorded.
    pub percent: u16,
    pub muted: bool,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            percent: 100,
            muted: false,
        }
    }
}

impl Level {
    /// What the track's samples are multiplied by.
    pub fn gain(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            f32::from(self.percent.min(LOUDEST)) / 100.0
        }
    }
}

/// The level of each sound track of a video, first track first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Levels(pub [Level; TRACKS]);

impl Levels {
    /// Whether every track is as recorded.
    pub fn is_untouched(&self) -> bool {
        *self == Self::default()
    }
}

pub(super) fn is_nothing(seconds: &f64) -> bool {
    *seconds == 0.0
}

pub(super) fn is_the_source(video: &usize) -> bool {
    *video == 0
}

/// What levels make of a file's sound tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct Weights {
    /// How much of each track goes into what is heard.
    pub mix: Vec<f32>,
    /// How loud each track is when it is written by itself.
    pub own: Vec<f32>,
}

/// What `levels` make of a file with this many sound `tracks`.
pub fn weights(levels: &Levels, tracks: usize) -> Weights {
    let gain = |track: usize| levels.0.get(track).map_or(1.0, Level::gain);
    let all = if tracks == 0 { 1.0 } else { gain(0) };
    let own: Vec<f32> = (0..tracks)
        .map(|track| if track == 0 { all } else { all * gain(track) })
        .collect();
    let untouched = (1..tracks).all(|track| {
        levels
            .0
            .get(track)
            .is_none_or(|level| *level == Level::default())
    });
    let mix = if untouched {
        // The first track is all there is, or the full mix as recorded.
        (0..tracks)
            .map(|track| if track == 0 { all } else { 0.0 })
            .collect()
    } else {
        (0..tracks)
            .map(|track| if track == 0 { 0.0 } else { own[track] })
            .collect()
    };
    Weights { mix, own }
}

/// A sound file added to an edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddedSound {
    pub file: PathBuf,
    /// When it starts to be heard, as a time in the edit, in seconds.
    pub at: f64,
    /// Where in the file it starts, in seconds.
    #[serde(default, skip_serializing_if = "is_nothing")]
    pub from: f64,
    /// How long it is heard for, in seconds. The edit's end cuts it off.
    pub length: f64,
}

/// A stretch of one video heard at one set of levels, that runs on in the
/// source as it plays (#64): its runs go on from each other, or are all
/// silent. Anything else between two stretches is a cut.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    pub file: PathBuf,
    /// How the source goes by, with edit times.
    pub runs: Vec<Run>,
    pub levels: Levels,
    /// It goes on from the stretch before in the same video, which only
    /// has other levels: no cut is heard there, the levels move.
    pub follows: bool,
}

/// The runs of the parts of one video that follow each other in the
/// edit: what its pictures are decoded from.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoRuns {
    pub file: PathBuf,
    pub runs: Vec<Run>,
}

/// Everything that decides what an edit sounds like.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    /// What is heard of the videos, in order. Parts that a cut only marks,
    /// at the same levels, are one stretch.
    pub stretches: Vec<Stretch>,
    pub fade_in: f64,
    pub fade_out: f64,
    pub added: Vec<AddedSound>,
    /// How long the edit runs, in seconds.
    pub length: f64,
}

impl Edit {
    /// The levels the part at `place` is heard at: its own, or the
    /// video's.
    pub fn levels_of(&self, place: usize) -> Levels {
        let own = self.parts.get(place).and_then(|part| part.levels);
        own.unwrap_or(self.levels)
    }

    /// Sets the level of the sound track `track`, for the parts at
    /// `places` or, with none, for the video. Returns whether that changed
    /// anything.
    pub fn set_level(&mut self, places: &[usize], track: usize, level: Level) -> bool {
        if track >= TRACKS {
            return false;
        }
        let level = Level {
            percent: level.percent.min(LOUDEST),
            ..level
        };
        if places.is_empty() {
            let changed = self.levels.0[track] != level;
            self.levels.0[track] = level;
            return changed;
        }
        let video = self.levels;
        let mut changed = false;
        for (place, part) in self.parts.iter_mut().enumerate() {
            if !places.contains(&place) {
                continue;
            }
            let mut levels = part.levels.unwrap_or(video);
            if levels.0[track] != level {
                levels.0[track] = level;
                part.levels = Some(levels);
                changed = true;
            }
        }
        changed
    }

    /// Gives the parts at `places` the video's levels again. Returns
    /// whether any had its own.
    pub fn as_the_video(&mut self, places: &[usize]) -> bool {
        let mut changed = false;
        for (place, part) in self.parts.iter_mut().enumerate() {
            if places.contains(&place) && part.levels.take().is_some() {
                changed = true;
            }
        }
        changed
    }

    /// Sets how long the sound takes to come in and to go out, each at
    /// most [`LONGEST_FADE`]. Returns whether that changed anything.
    pub fn set_fades(&mut self, fade_in: f64, fade_out: f64) -> bool {
        let allowed = |seconds: f64| {
            if seconds.is_finite() {
                seconds.clamp(0.0, LONGEST_FADE)
            } else {
                0.0
            }
        };
        let fades = (allowed(fade_in), allowed(fade_out));
        let changed = fades != (self.fade_in, self.fade_out);
        (self.fade_in, self.fade_out) = fades;
        changed
    }

    /// Adds the sound `file`, `length` seconds long, to be heard from the
    /// edit time `at`. Returns whether it did: a sound with no length, or
    /// one after the edit's end, is not added.
    pub fn add_sound(&mut self, file: &Path, at: f64, length: f64) -> bool {
        let fine = at.is_finite() && length.is_finite() && length > 0.0 && at < self.length();
        if fine {
            self.sounds.push(AddedSound {
                file: file.to_path_buf(),
                at: at.max(0.0),
                from: 0.0,
                length,
            });
        }
        fine
    }

    /// Removes the added sound at `place` in [`Edit::sounds`].
    pub fn remove_sound(&mut self, place: usize) -> bool {
        let there = place < self.sounds.len();
        if there {
            self.sounds.remove(place);
        }
        there
    }

    /// Joins the video `file`, which runs for `length`, at the end of the
    /// edit. Returns whether it did.
    pub fn join(&mut self, file: &Path, length: Duration) -> bool {
        if length.is_zero() {
            return false;
        }
        self.joined.push(file.to_path_buf());
        self.parts.push(Part {
            video: self.joined.len(),
            ..Part::new(0.0, length.as_secs_f64())
        });
        true
    }

    /// The video `part` is a stretch of.
    pub fn file_of(&self, part: &Part) -> &Path {
        match part.video.checked_sub(1) {
            Some(joined) => self.joined.get(joined).unwrap_or(&self.source),
            None => &self.source,
        }
    }

    /// The parts as runs of the videos they are of, each video's parts
    /// that follow each other in the edit together, in order.
    pub fn video_runs(&self) -> Vec<VideoRuns> {
        let mut videos: Vec<VideoRuns> = Vec::new();
        let mut from = 0;
        let all = pace::part_runs(self);
        for place in 1..=self.parts.len() {
            if place == self.parts.len() || self.parts[place].video != self.parts[from].video {
                videos.push(VideoRuns {
                    file: self.file_of(&self.parts[from]).to_path_buf(),
                    runs: pace::joined(all[from..place].iter().flatten()),
                });
                from = place;
            }
        }
        videos
    }

    /// Where what played at the edit time `at` of `before` plays in this
    /// edit, which `before` was changed into. What is no longer kept gives
    /// the start of the next thing that is, or the end.
    pub fn moved_from(&self, before: &Edit, at: f64) -> f64 {
        let video = before.parts[before.part_at(at)].video;
        pace::edit_time_in(self, video, before.source_time(at))
    }

    /// Everything that decides what the edit sounds like.
    pub fn heard(&self) -> Heard {
        let mut stretches: Vec<Stretch> = Vec::new();
        let mut video = 0;
        for (place, runs) in pace::part_runs(self).into_iter().enumerate() {
            let part = &self.parts[place];
            let levels = self.levels_of(place);
            for run in runs {
                let heard = |run: &Run| matches!(run.way, Way::Forward { .. });
                let (goes_on, follows) = match stretches.last().and_then(|last| last.runs.last()) {
                    Some(last) if video == part.video => match (heard(last), heard(&run)) {
                        (true, true) => (last.until == run.source, last.until == run.source),
                        (false, false) => (true, false),
                        _ => (false, false),
                    },
                    _ => (false, false),
                };
                match stretches.last_mut() {
                    Some(last) if goes_on && last.levels == levels => last.runs.push(run),
                    _ => stretches.push(Stretch {
                        file: self.file_of(part).to_path_buf(),
                        runs: vec![run],
                        levels,
                        follows,
                    }),
                }
                video = part.video;
            }
        }
        Heard {
            stretches,
            fade_in: self.fade_in,
            fade_out: self.fade_out,
            added: self.sounds.clone(),
            length: self.length(),
        }
    }

    /// Whether the edit's sound is anything but its source's own, or its
    /// pictures come from more than its source: an export must then be
    /// mixed and encoded.
    pub fn changes_sound(&self) -> bool {
        !self.levels.is_untouched()
            || self.fade_in > 0.0
            || self.fade_out > 0.0
            || !self.sounds.is_empty()
            || self
                .parts
                .iter()
                .any(|part| part.video != 0 || part.levels.is_some())
    }

    /// Moves every added sound to where it is heard once the first `skip`
    /// seconds of the edit are gone: what was heard before then is left
    /// out, and a sound playing across that time starts part-way in.
    pub fn skip_sounds(&mut self, skip: f64) {
        self.sounds.retain_mut(|sound| {
            let before = (skip - sound.at).max(0.0);
            sound.from += before;
            sound.length -= before;
            sound.at = (sound.at - skip).max(0.0);
            sound.length > 0.0
        });
    }
}

/// A time in seconds, for the media crate.
pub fn duration(seconds: f64) -> Duration {
    time(seconds)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::*;
    use crate::edit::{Edit, export};

    /// An untouched edit of a ten-second video.
    fn ten_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(10))
    }

    fn level(percent: u16) -> Level {
        Level {
            percent,
            muted: false,
        }
    }

    const MUTED: Level = Level {
        percent: 100,
        muted: true,
    };

    #[test]
    fn a_track_s_level_goes_from_nothing_to_twice_as_loud() {
        let mut edit = ten_seconds();

        assert!(edit.set_level(&[], 1, level(50)));
        assert_eq!(edit.levels_of(0).0[1], level(50));
        // More than 200% is 200%.
        assert!(edit.set_level(&[], 1, level(900)));
        assert_eq!(edit.levels_of(0).0[1], level(200));
        // The same again changes nothing, and there is no seventh track.
        assert!(!edit.set_level(&[], 1, level(200)));
        assert!(!edit.set_level(&[], TRACKS, level(50)));

        assert_eq!(level(0).gain(), 0.0);
        assert_eq!(level(50).gain(), 0.5);
        assert_eq!(level(200).gain(), 2.0);
        assert_eq!(MUTED.gain(), 0.0);
    }

    #[test]
    fn a_part_can_have_levels_of_its_own() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.set_level(&[], 2, level(150));

        assert!(edit.set_level(&[1], 1, MUTED));

        // The part starts from the video's levels and keeps its own.
        assert_eq!(edit.levels_of(1).0[1], MUTED);
        assert_eq!(edit.levels_of(1).0[2], level(150));
        assert_eq!(edit.levels_of(0).0[1], level(100));
        // A later change to the video's levels leaves that part alone.
        edit.set_level(&[], 2, level(20));
        assert_eq!(edit.levels_of(0).0[2], level(20));
        assert_eq!(edit.levels_of(1).0[2], level(150));

        assert!(edit.as_the_video(&[1]));
        assert!(!edit.as_the_video(&[1]));
        assert_eq!(edit.levels_of(1).0[1], level(100));
        assert_eq!(edit.levels_of(1).0[2], level(20));
    }

    #[test]
    fn a_split_part_keeps_its_levels_on_both_sides() {
        let mut edit = ten_seconds();
        edit.set_level(&[0], 1, MUTED);

        edit.split(4.0);

        assert_eq!(edit.levels_of(0).0[1], MUTED);
        assert_eq!(edit.levels_of(1).0[1], MUTED);
    }

    #[test]
    fn one_track_is_heard_at_its_level() {
        let mut levels = Levels::default();
        assert_eq!(weights(&levels, 1).mix, [1.0]);

        levels.0[0] = level(150);
        assert_eq!(weights(&levels, 1).mix, [1.5]);
        assert_eq!(weights(&levels, 1).own, [1.5]);

        assert_eq!(weights(&levels, 0).mix, [0.0f32; 0]);
    }

    #[test]
    fn untouched_tracks_are_heard_as_the_full_mix_that_was_recorded() {
        let mut levels = Levels::default();

        assert_eq!(weights(&levels, 3).mix, [1.0, 0.0, 0.0]);
        assert_eq!(weights(&levels, 3).own, [1.0, 1.0, 1.0]);

        // The full mix's own level is the level of everything.
        levels.0[0] = level(50);
        assert_eq!(weights(&levels, 3).mix, [0.5, 0.0, 0.0]);
        assert_eq!(weights(&levels, 3).own, [0.5, 0.5, 0.5]);
    }

    #[test]
    fn a_changed_track_makes_the_mix_out_of_the_tracks_themselves() {
        let mut levels = Levels::default();
        levels.0[1] = MUTED;
        levels.0[2] = level(200);

        // The recorded mix cannot be taken apart, so it is left out.
        assert_eq!(weights(&levels, 4).mix, [0.0, 0.0, 2.0, 1.0]);
        assert_eq!(weights(&levels, 4).own, [1.0, 0.0, 2.0, 1.0]);

        levels.0[0] = level(50);
        assert_eq!(weights(&levels, 4).mix, [0.0, 0.0, 1.0, 0.5]);

        // A level of a track the video does not have changes nothing.
        let mut levels = Levels::default();
        levels.0[5] = MUTED;
        assert_eq!(weights(&levels, 3).mix, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_fade_is_at_most_ten_seconds() {
        let mut edit = ten_seconds();

        assert!(edit.set_fades(1.5, 3.0));
        assert_eq!((edit.fade_in, edit.fade_out), (1.5, 3.0));
        assert!(!edit.set_fades(1.5, 3.0));

        assert!(edit.set_fades(25.0, -2.0));
        assert_eq!((edit.fade_in, edit.fade_out), (10.0, 0.0));
        assert!(edit.set_fades(f64::NAN, 0.0));
        assert_eq!((edit.fade_in, edit.fade_out), (0.0, 0.0));
    }

    #[test]
    fn an_added_sound_stays_at_its_place_when_parts_are_removed() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(4.0);

        assert!(edit.add_sound(Path::new("music.mp3"), 6.0, 3.0));
        assert!(edit.delete(&[1]));

        assert_eq!(edit.length(), 8.0);
        assert_eq!(edit.sounds.len(), 1);
        assert_eq!(edit.sounds[0].at, 6.0);
        assert_eq!(edit.sounds[0].length, 3.0);
        assert_eq!(edit.sounds[0].file, PathBuf::from("music.mp3"));
    }

    #[test]
    fn a_sound_is_added_inside_the_edit_and_can_be_removed() {
        let mut edit = ten_seconds();

        // Not after the end, and not a sound with no length.
        assert!(!edit.add_sound(Path::new("music.mp3"), 10.0, 3.0));
        assert!(!edit.add_sound(Path::new("music.mp3"), 2.0, 0.0));
        assert!(edit.add_sound(Path::new("music.mp3"), -1.0, 3.0));
        assert_eq!(edit.sounds[0].at, 0.0);

        assert!(!edit.remove_sound(1));
        assert!(edit.remove_sound(0));
        assert!(edit.sounds.is_empty());
    }

    #[test]
    fn another_video_is_joined_at_the_end() {
        let mut edit = ten_seconds();
        edit.split(4.0);

        assert!(edit.join(Path::new("other.mp4"), Duration::from_secs(6)));

        assert_eq!(edit.length(), 16.0);
        assert_eq!(edit.parts.len(), 3);
        let joined = edit.parts[2];
        assert_eq!((joined.start, joined.end), (0.0, 6.0));
        assert_eq!(edit.file_of(&joined), Path::new("other.mp4"));
        assert_eq!(edit.file_of(&edit.parts[0]), Path::new("video.mp4"));
        // A video with no length is not joined.
        assert!(!edit.join(Path::new("empty.mp4"), Duration::ZERO));
        // The same video can be joined twice.
        assert!(edit.join(Path::new("other.mp4"), Duration::from_secs(6)));
        assert_eq!(edit.length(), 22.0);
    }

    #[test]
    fn a_joined_clip_is_cut_and_removed_like_any_part() {
        let mut edit = ten_seconds();
        edit.join(Path::new("other.mp4"), Duration::from_secs(6));

        assert!(edit.split(12.0));
        assert!(edit.delete(&[1]));

        let videos = edit.video_runs();
        let files: Vec<_> = videos.iter().map(|video| video.file.clone()).collect();
        assert_eq!(
            files,
            [PathBuf::from("video.mp4"), PathBuf::from("other.mp4")]
        );
        let spans = |video: &VideoRuns| (video.runs[0].source, video.runs.last().unwrap().until);
        assert_eq!(spans(&videos[0]), (0.0, 10.0));
        assert_eq!(spans(&videos[1]), (2.0, 6.0));
        assert_eq!(videos[1].runs[0].at, 10.0);
    }

    #[test]
    fn runs_of_two_videos_are_never_one_even_where_their_times_meet() {
        let mut edit = Edit::of(Path::new("video.mp4"), Duration::from_secs(2));
        edit.join(Path::new("other.mp4"), Duration::from_secs(6));
        edit.split(4.0);
        // Keeps 0 to 2 s of the video, then 2 to 6 s of the other.
        edit.delete(&[1]);

        assert_eq!(edit.runs().len(), 2);
        assert_eq!(edit.video_runs().len(), 2);
    }

    #[test]
    fn a_joined_clip_plays_at_its_own_pace() {
        let mut edit = ten_seconds();
        edit.join(Path::new("other.mp4"), Duration::from_secs(6));
        assert!(edit.set_speed(&[1], 2.0));

        assert_eq!(edit.length(), 13.0);
        let heard = edit.heard();
        assert_eq!(heard.stretches.len(), 2);
        assert_eq!(heard.stretches[1].file, PathBuf::from("other.mp4"));
        assert_eq!(heard.stretches[1].runs[0].length, 3.0);
        // 2 s into the joined video at double speed is 11 s into the edit.
        let mut cut = edit.clone();
        cut.split(5.0);
        cut.delete(&[0]);
        assert_eq!(cut.moved_from(&edit, 11.0), 6.0);
    }

    #[test]
    fn a_part_played_backwards_is_a_silent_stretch_between_cuts() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.split(7.0);
        assert!(edit.reverse(&[1], 60.0));

        let heard = edit.heard();

        assert_eq!(heard.stretches.len(), 3);
        assert!(heard.stretches.iter().all(|stretch| !stretch.follows));
        assert!(matches!(
            heard.stretches[1].runs[0].way,
            Way::Backward { .. }
        ));
    }

    #[test]
    fn a_part_with_levels_of_its_own_follows_on_from_the_one_before() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.set_level(&[1], 1, MUTED);

        let heard = edit.heard();

        assert_eq!(heard.stretches.len(), 2);
        assert!(!heard.stretches[0].follows);
        assert!(heard.stretches[1].follows);
    }

    #[test]
    fn footage_of_two_videos_is_never_joined_into_one_piece() {
        let mut edit = Edit::of(Path::new("video.mp4"), Duration::from_secs(2));
        edit.join(Path::new("other.mp4"), Duration::from_secs(6));
        edit.split(4.0);
        // Keeps 0 to 2 s of the video, then 2 to 6 s of the other.
        edit.delete(&[1]);
        let secs = Duration::from_secs;

        assert_eq!(edit.footage(), [secs(0)..secs(2), secs(2)..secs(6)]);
    }

    #[test]
    fn a_place_in_the_edit_is_followed_through_a_change() {
        let mut edit = ten_seconds();
        edit.join(Path::new("other.mp4"), Duration::from_secs(6));
        let before = edit.clone();
        edit.split(4.0);
        edit.delete(&[0]);

        // 12 s was 2 s into the joined video, which now plays at 8 s.
        assert_eq!(edit.moved_from(&before, 12.0), 8.0);
        // 5 s was 5 s into the video.
        assert_eq!(edit.moved_from(&before, 5.0), 1.0);
        // What was cut out gives the next thing kept.
        assert_eq!(edit.moved_from(&before, 1.0), 0.0);
    }

    #[test]
    fn what_is_heard_is_the_stretches_with_their_levels() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        edit.split(7.0);
        edit.set_level(&[2], 1, MUTED);
        edit.set_fades(1.0, 2.0);
        edit.add_sound(Path::new("music.mp3"), 3.0, 30.0);

        let heard = edit.heard();

        // The first cut removed nothing and changed no level: one stretch.
        assert_eq!(heard.stretches.len(), 2);
        assert_eq!(heard.stretches[0].file, PathBuf::from("video.mp4"));
        let runs = &heard.stretches[0].runs;
        assert_eq!((runs[0].source, runs.last().unwrap().until), (0.0, 7.0));
        assert_eq!(heard.stretches[0].levels, Levels::default());
        assert_eq!(heard.stretches[1].levels.0[1], MUTED);
        assert_eq!((heard.fade_in, heard.fade_out), (1.0, 2.0));
        assert_eq!(heard.length, 10.0);
        assert_eq!(heard.added.len(), 1);
    }

    #[test]
    fn an_edit_that_changes_the_sound_is_encoded() {
        let key_frame_before = |time: f64| Some((time / 2.0).floor() * 2.0);
        let plan = |edit: &Edit| export::plan(edit, 10.0, key_frame_before);
        assert_eq!(plan(&ten_seconds()), export::Plan::Copy);

        let mut edit = ten_seconds();
        edit.set_level(&[], 0, level(50));
        assert_eq!(plan(&edit), export::Plan::Encode);

        let mut edit = ten_seconds();
        edit.set_fades(0.0, 1.0);
        assert_eq!(plan(&edit), export::Plan::Encode);

        let mut edit = ten_seconds();
        edit.add_sound(Path::new("music.mp3"), 0.0, 3.0);
        assert_eq!(plan(&edit), export::Plan::Encode);

        let mut edit = ten_seconds();
        edit.join(Path::new("other.mp4"), Duration::from_secs(6));
        assert_eq!(plan(&edit), export::Plan::Encode);
    }

    #[test]
    fn an_edit_with_a_cut_in_it_is_encoded_so_that_the_cut_does_not_click() {
        let key_frame_before = |time: f64| Some((time / 2.0).floor() * 2.0);
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(4.0);
        edit.delete(&[1]);

        assert_eq!(
            export::plan(&edit, 10.0, key_frame_before),
            export::Plan::Encode
        );

        // Trimmed at its two ends only, there is no cut to hear.
        edit.delete(&[0]);
        assert_eq!(
            export::plan(&edit, 10.0, key_frame_before),
            export::Plan::Copy
        );
    }

    #[test]
    fn an_edit_without_sound_changes_is_stored_as_before_and_an_old_one_reads() {
        let mut edit = ten_seconds();
        let stored = serde_json::to_string(&edit).unwrap();
        assert_eq!(
            stored,
            r#"{"source":"video.mp4","parts":[{"start":0.0,"end":10.0}]}"#
        );
        assert_eq!(serde_json::from_str::<Edit>(&stored).unwrap(), edit);

        edit.split(4.0);
        edit.set_level(&[], 1, level(30));
        edit.set_level(&[1], 2, MUTED);
        edit.set_fades(1.0, 2.0);
        edit.add_sound(Path::new("music.mp3"), 3.0, 30.0);
        edit.join(Path::new("other.mp4"), Duration::from_secs(6));

        let stored = serde_json::to_string(&edit).unwrap();
        assert_eq!(serde_json::from_str::<Edit>(&stored).unwrap(), edit);
        // A part of a joined video says which as a draft always has.
        assert!(stored.contains(r#""clip":1"#), "{stored}");
    }

    #[test]
    fn the_last_seconds_of_an_edit_keep_each_added_sound_where_it_was_heard() {
        let mut edit = ten_seconds();
        edit.add_sound(Path::new("early.mp3"), 1.0, 2.0);
        edit.add_sound(Path::new("across.mp3"), 5.0, 3.0);
        edit.add_sound(Path::new("late.mp3"), 8.0, 1.0);

        // The last four seconds: the edit now starts where 6 s was.
        edit.skip_sounds(6.0);

        let sounds: Vec<(&str, f64, f64, f64)> = edit
            .sounds
            .iter()
            .map(|sound| {
                (
                    sound.file.to_str().unwrap(),
                    sound.at,
                    sound.from,
                    sound.length,
                )
            })
            .collect();
        assert_eq!(
            sounds,
            [("across.mp3", 0.0, 1.0, 2.0), ("late.mp3", 2.0, 0.0, 1.0)]
        );
    }
}
