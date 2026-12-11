//! The sound of a video played piece by piece ([`Piece`]): faster or
//! slower with its pitch kept, and silent where a piece plays backwards
//! or holds one picture.
//!
//! A [`PacedSound`] reads sound tracks with a [`SoundReader`] and hands
//! each out again in the result's time. Whatever the source's tracks do
//! (start late, end early, have holes), every track of the result is
//! unbroken and exactly as long as the pieces: sound that is missing is
//! silence. That is what lets an export write the tracks side by side,
//! and it is the one place a piece's speed is applied to sound, for the
//! preview and the export alike.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::Duration;

use crate::paced::{Pace, Piece};
use crate::stretch::Stretcher;
use crate::{Error, Sound, SoundFormat, SoundReader};

/// How far sound may be from where it belongs before it is put right with
/// silence or by dropping samples: rounding is less.
const SLACK: Duration = Duration::from_millis(5);
/// How much silence is handed out at a time.
const SILENCE: Duration = Duration::from_millis(100);
/// A track that has given nothing this long after another passed the end
/// of a stretch has nothing more to give in it.
const TRACK_OVER: Duration = Duration::from_secs(1);

/// Sound tracks of one video, paced as its pieces say.
pub struct PacedSound {
    reader: SoundReader,
    stretches: Vec<Stretch>,
    length: Duration,
    tracks: Vec<Track>,
    /// The stretch being read, and whether the reader was brought to it.
    place: usize,
    begun: bool,
    ready: VecDeque<(usize, Sound)>,
}

/// Pieces that follow each other and are heard as one: forward pieces
/// that go on from each other in the source, or silent ones.
struct Stretch {
    /// When it starts and ends in the result.
    time: Range<Duration>,
    /// The forward pieces it is made of. Empty for silence.
    heard: Vec<Heard>,
}

/// A forward piece within its stretch.
struct Heard {
    /// When it starts in the result.
    at: Duration,
    piece: Piece,
}

struct Track {
    format: SoundFormat,
    stretcher: Stretcher,
    /// How many frames of the result have been handed out, counted from
    /// the result's start.
    position: u64,
    /// Where in the result's frames the stretch began to be read, and the
    /// time in the source that is.
    from: u64,
    base: Duration,
    /// Frames of the source taken in since the stretch began.
    taken: u64,
    /// Hops laid down since the stretch began.
    hops: u64,
    /// The stretch's sound has all come.
    over: bool,
}

impl PacedSound {
    /// Paces what `reader` gives as `pieces` say. `formats` are the
    /// formats the reader was opened with, one for each of its tracks.
    pub fn new(reader: SoundReader, formats: &[SoundFormat], pieces: &[Piece]) -> Self {
        let mut stretches: Vec<Stretch> = Vec::new();
        let mut at = Duration::ZERO;
        for piece in pieces.iter().filter(|piece| !piece.length.is_zero()) {
            let end = at + piece.length;
            let heard = matches!(piece.pace, Pace::Forward { .. });
            let goes_on = stretches
                .last()
                .is_some_and(|last| match last.heard.last() {
                    Some(before) => heard && before.piece.source.end == piece.source.start,
                    None => !heard,
                });
            if !goes_on {
                stretches.push(Stretch {
                    time: at..at,
                    heard: Vec::new(),
                });
            }
            let stretch = stretches.last_mut().expect("one was just added");
            stretch.time.end = end;
            if heard {
                stretch.heard.push(Heard {
                    at,
                    piece: piece.clone(),
                });
            }
            at = end;
        }
        let tracks = formats
            .iter()
            .map(|format| Track {
                format: *format,
                stretcher: Stretcher::new(*format),
                position: 0,
                from: 0,
                base: Duration::ZERO,
                taken: 0,
                hops: 0,
                over: false,
            })
            .collect();
        Self {
            reader,
            stretches,
            length: at,
            tracks,
            place: 0,
            begun: false,
            ready: VecDeque::new(),
        }
    }

    /// How long the result is.
    pub fn length(&self) -> Duration {
        self.length
    }

    /// The next stretch of sound and the track it belongs to, counted as
    /// the reader counts them, or `None` at the end of the result. Its
    /// time is a time in the result. Each track's sound comes in order
    /// with nothing missing; the tracks take turns.
    // Not an `Iterator`: it can fail, and it starts again after a seek.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<(usize, Sound)>, Error> {
        loop {
            if let Some(sound) = self.ready.pop_front() {
                return Ok(Some(sound));
            }
            if self.place >= self.stretches.len() || self.tracks.is_empty() {
                return Ok(None);
            }
            if self.stretches[self.place].heard.is_empty() {
                self.silence();
            } else {
                self.hear()?;
            }
        }
    }

    /// Continues from `to`, a time in the result: every track's next
    /// sound starts there.
    pub fn seek(&mut self, to: Duration) {
        let to = to.min(self.length);
        self.ready.clear();
        self.begun = false;
        self.place = (self.stretches.iter())
            .position(|stretch| to < stretch.time.end)
            .unwrap_or(self.stretches.len());
        for track in &mut self.tracks {
            track.position = frames(to, track.format);
        }
    }

    /// Hands out some of a silent stretch for every track, and moves on
    /// when it is all out.
    fn silence(&mut self) {
        let end = self.stretches[self.place].time.end;
        let mut more = false;
        for (number, track) in self.tracks.iter_mut().enumerate() {
            let left = frames(end, track.format).saturating_sub(track.position);
            let now = left.min(frames(SILENCE, track.format).max(1));
            if now > 0 {
                let silence = vec![0.0; track.samples(now)];
                self.ready.push_back((number, track.hand_out(silence)));
            }
            more |= left > now;
        }
        if !more {
            self.place += 1;
            self.begun = false;
        }
    }

    /// Reads on in a stretch that is heard, and moves on when every track
    /// has given all of it.
    fn hear(&mut self) -> Result<(), Error> {
        let stretch = &self.stretches[self.place];
        let source_end = stretch
            .heard
            .last()
            .map_or(Duration::ZERO, |last| last.piece.source.end);
        if !self.begun {
            // Every track starts at the same frame of the result, give or
            // take rounding, so one place in the source serves them all.
            let from = self
                .tracks
                .iter()
                .map(|track| time(track.position, track.format))
                .max();
            let base = stretch.source_at(from.unwrap_or(stretch.time.start));
            self.reader.seek(base)?;
            for track in &mut self.tracks {
                track.stretcher.reset();
                (track.from, track.base) = (track.position, base);
                (track.taken, track.hops, track.over) = (0, 0, false);
            }
            self.begun = true;
        }
        match self.reader.next()? {
            Some((number, mut sound)) => {
                let late = sound.at >= source_end + TRACK_OVER;
                let track = &mut self.tracks[number];
                if sound.at >= source_end {
                    track.over = true;
                } else if !track.over {
                    // What plays past the end of the stretch is cut off.
                    let room = frames(source_end - sound.at, track.format);
                    sound.samples.truncate(track.samples(room));
                    track.take(sound);
                    if let Some(made) = track.make(stretch, false) {
                        self.ready.push_back((number, made));
                    }
                }
                if late {
                    self.tracks.iter_mut().for_each(|track| track.over = true);
                }
            }
            None => self.tracks.iter_mut().for_each(|track| track.over = true),
        }
        if self.tracks.iter().all(|track| track.over) {
            for (number, track) in self.tracks.iter_mut().enumerate() {
                if let Some(made) = track.make(stretch, true) {
                    self.ready.push_back((number, made));
                }
            }
            self.place += 1;
            self.begun = false;
        }
        Ok(())
    }
}

impl Stretch {
    /// The time in the source that is heard at `at`, a time in the
    /// result within this stretch.
    fn source_at(&self, at: Duration) -> Duration {
        let heard = (self.heard.iter().rev())
            .find(|heard| heard.at <= at)
            .or(self.heard.first());
        match heard {
            Some(heard) => heard.piece.source_at(at.saturating_sub(heard.at)),
            None => Duration::ZERO,
        }
    }

    /// Whether all of it plays as it was recorded.
    fn as_recorded(&self) -> bool {
        self.heard.iter().all(|heard| heard.piece.as_recorded())
    }
}

impl Track {
    fn samples(&self, frames: u64) -> usize {
        frames as usize * usize::from(self.format.channels).max(1)
    }

    /// Stamps `samples` with the time they belong at in the result and
    /// counts them as handed out.
    fn hand_out(&mut self, samples: Vec<f32>) -> Sound {
        let at = time(self.position, self.format);
        self.position += (samples.len() / usize::from(self.format.channels).max(1)) as u64;
        Sound { at, samples }
    }

    /// Takes in sound read from the source, at the place in the stretch
    /// its time says: a hole before it becomes silence, and what comes
    /// early is cut.
    fn take(&mut self, mut sound: Sound) {
        let belongs = frames(sound.at.saturating_sub(self.base), self.format);
        let slack = frames(SLACK, self.format);
        if belongs > self.taken + slack {
            let hole = belongs - self.taken;
            self.stretcher.push(&vec![0.0; self.samples(hole)]);
            self.taken += hole;
        } else if self.taken > belongs + slack {
            let early = self.samples(self.taken - belongs).min(sound.samples.len());
            sound.samples.drain(..early);
        }
        self.taken += (sound.samples.len() / usize::from(self.format.channels).max(1)) as u64;
        self.stretcher.push(&sound.samples);
    }

    /// Makes as much of the result as the sound taken in allows, or with
    /// `all` the whole rest of the stretch, silence where the source gave
    /// nothing.
    fn make(&mut self, stretch: &Stretch, all: bool) -> Option<Sound> {
        let end = frames(stretch.time.end, self.format);
        let left = end.saturating_sub(self.position);
        let mut made = Vec::new();
        let hop = self.stretcher.hop_size() as u64;
        let rate = f64::from(self.format.sample_rate);
        loop {
            let done = self.hops * hop;
            if done >= end.saturating_sub(self.from) {
                break;
            }
            // The window laid down at this frame of the result belongs
            // where the stretch's course puts that moment in the source.
            let source = match stretch.as_recorded() {
                // As recorded: one frame of the source for each of the
                // result, with no rounding in between.
                true => done as f64,
                false => {
                    let at = time(self.from + done, self.format);
                    let source = stretch.source_at(at).saturating_sub(self.base);
                    source.as_secs_f64() * rate
                }
            };
            if !all && !self.stretcher.can_hop(source) {
                break;
            }
            self.stretcher.hop(source, &mut made);
            self.hops += 1;
        }
        // Never past the end of the stretch: the last hop is cut there.
        made.truncate(self.samples(left));
        (!made.is_empty()).then(|| self.hand_out(made))
    }
}

fn frames(time: Duration, format: SoundFormat) -> u64 {
    (time.as_secs_f64() * f64::from(format.sample_rate)).round() as u64
}

fn time(frames: u64, format: SoundFormat) -> Duration {
    Duration::from_secs_f64(frames as f64 / f64::from(format.sample_rate.max(1)))
}
