//! The sound of an edit, mixed (#70): what its preview plays and what its
//! export writes, from the same code.
//!
//! A [`SoundPlan`] says what is heard: stretches of video files, each as
//! [`Piece`]s played at their own pace (#64) and with how much of each of
//! its sound tracks goes into the mix, the fades at
//! the edit's two ends, and the sound files added at times of their own.
//! An [`EditSound`] gives that as blocks of samples in edit time: the mix,
//! and beside it each track by itself for an export that carries them.
//!
//! The rules that are applied here and nowhere else:
//!
//! - **A cut does not click.** Where one stretch ends and footage from
//!   somewhere else begins, the sound goes down to nothing over
//!   [`CUT_FADE`] and comes back over the same time. Where a stretch only
//!   changes its weights (a part with levels of its own, on footage that
//!   runs on), the weights move from the old to the new over that time
//!   instead. The edit's own two ends are left as they are, so an edit
//!   that only trims sounds exactly like a copy of its source.
//! - **The fades** multiply everything: the mix, the added sounds, and
//!   each track beside the mix.
//! - **An added sound** goes into the mix only. A file that cannot be
//!   opened fails the whole sound rather than going unheard.
//! - The mix is held between -1 and 1.
//!
//! Every output has one format. A stretch's pace is a [`PacedSound`]'s:
//! pitch kept at any speed, and silence for a piece played backwards or
//! held. A track is placed by its own timestamps, to the sample: a hole in
//! it is silence.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{Error, PacedSound, Piece, SoundFormat};

/// How long the sound takes to go down to nothing before a cut, and to
/// come back after it.
pub const CUT_FADE: Duration = Duration::from_millis(5);
/// How many sample frames a block holds at most.
const BLOCK: usize = 1024;
/// How much more of one track than of another is held before the one
/// that lags is taken to be silent there.
const HELD_AHEAD: Duration = Duration::from_secs(2);

/// What an edit sounds like.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundPlan {
    /// What is heard of the videos, one stretch after another.
    pub stretches: Vec<SoundStretch>,
    /// The sound files heard over them.
    pub added: Vec<AddedSound>,
    /// How long the sound takes to come in at the start, and to go out at
    /// the end.
    pub fade_in: Duration,
    pub fade_out: Duration,
}

impl SoundPlan {
    /// Nothing heard: for pictures alone.
    pub fn none() -> Self {
        Self {
            stretches: Vec::new(),
            added: Vec::new(),
            fade_in: Duration::ZERO,
            fade_out: Duration::ZERO,
        }
    }

    /// Whether anything can be heard: a video in it has a sound track, or
    /// a sound was added. Reads each file's facts.
    pub fn has_sound(&self) -> Result<bool, Error> {
        if !self.added.is_empty() {
            return Ok(true);
        }
        let mut seen: Vec<&Path> = Vec::new();
        for stretch in &self.stretches {
            if seen.contains(&stretch.file.as_path()) {
                continue;
            }
            seen.push(&stretch.file);
            if !crate::open(&stretch.file)?.facts().sound_tracks.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// A stretch of one video file that runs on as it plays: forward pieces
/// that go on from each other in the file, or silent ones.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundStretch {
    pub file: PathBuf,
    /// How the file goes by, in the order it plays.
    pub pieces: Vec<Piece>,
    /// How much of each of the file's sound tracks goes into the mix,
    /// first track first. A track past the end of the list is left out.
    pub mix: Vec<f32>,
    /// How loud each track is by itself, beside the mix.
    pub own: Vec<f32>,
    /// It goes on in the file from the stretch before, which only has
    /// other weights: no cut is heard, the weights move from those to
    /// these.
    pub follows: bool,
}

impl SoundStretch {
    /// How long it plays for.
    pub fn length(&self) -> Duration {
        self.pieces.iter().map(|piece| piece.length).sum()
    }
}

/// A sound file heard over the edit.
#[derive(Clone, Debug, PartialEq)]
pub struct AddedSound {
    pub file: PathBuf,
    /// When it starts, as a time in the edit.
    pub at: Duration,
    /// Where in the file it starts.
    pub from: Duration,
    /// How long it is heard for. The edit's end cuts it off.
    pub length: Duration,
}

/// A stretch of an edit's sound.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundBlock {
    /// When its first sample is heard, from the start of the edit.
    pub at: Duration,
    /// What is heard.
    pub mix: Vec<f32>,
    /// The second sound track of the video by itself, then the third and
    /// so on: as many as were asked for, each as long as the mix.
    pub tracks: Vec<Vec<f32>>,
}

/// An edit's sound, opened for mixing.
pub struct EditSound {
    plan: SoundPlan,
    format: SoundFormat,
    /// How many tracks are given beside the mix.
    beside: usize,
    /// The sample frame of the edit at which each stretch starts, and
    /// after the last one the frame at which the edit ends.
    starts: Vec<usize>,
    added: Vec<Added>,
    /// The next sample frame of the edit to come out.
    at: usize,
    /// The stretch being read, its feed, and the frame after the last one
    /// read from it.
    running: Option<(usize, Feed, usize)>,
}

struct Added {
    feed: Feed,
    /// The sample frames of the edit it is heard over.
    frames: Range<usize>,
    /// The frame after the last one read from its feed.
    running: Option<usize>,
}

impl EditSound {
    /// Opens the sound `plan` describes, as samples in `format`, with
    /// `beside` tracks given by themselves beside the mix.
    pub fn open(plan: SoundPlan, format: SoundFormat, beside: usize) -> Result<Self, Error> {
        let rate = f64::from(format.sample_rate);
        let frame = |time: Duration| (time.as_secs_f64() * rate).round() as usize;
        let mut starts = vec![0];
        let mut length = Duration::ZERO;
        for stretch in &plan.stretches {
            length += stretch.length();
            starts.push(frame(length));
        }
        let end = frame(length);
        let mut added = Vec::new();
        for sound in &plan.added {
            let start = frame(sound.at).min(end);
            let heard = Piece::as_it_is(sound.from..sound.from + sound.length);
            added.push(Added {
                feed: Feed::open(&sound.file, format, &[heard])?,
                frames: start..(start + frame(sound.length)).min(end),
                running: None,
            });
        }
        Ok(Self {
            plan,
            format,
            beside,
            starts,
            added,
            at: 0,
            running: None,
        })
    }

    /// The format of the samples given.
    pub fn format(&self) -> SoundFormat {
        self.format
    }

    /// How long the edit runs.
    pub fn length(&self) -> Duration {
        self.time(self.end())
    }

    fn end(&self) -> usize {
        self.starts.last().copied().unwrap_or(0)
    }

    fn time(&self, frame: usize) -> Duration {
        Duration::from_secs_f64(frame as f64 / f64::from(self.format.sample_rate))
    }

    /// Continues from `to`, a time in the edit.
    pub fn seek(&mut self, to: Duration) -> Result<(), Error> {
        let rate = f64::from(self.format.sample_rate);
        self.at = ((to.as_secs_f64() * rate).round() as usize).min(self.end());
        self.running = None;
        for added in &mut self.added {
            added.running = None;
        }
        Ok(())
    }

    /// The next block of the edit's sound, or `None` at its end. After the
    /// end, [`seek`](Self::seek) makes it usable again.
    // Not an `Iterator`: it can fail, and it starts again after a seek.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<SoundBlock>, Error> {
        let end = self.end();
        if self.at >= end {
            return Ok(None);
        }
        let place = self
            .starts
            .iter()
            .rposition(|start| *start <= self.at)
            .unwrap_or(0)
            .min(self.plan.stretches.len() - 1);
        let (first, last) = (self.starts[place], self.starts[place + 1]);
        let frames = BLOCK.min(last - self.at);
        let channels = usize::from(self.format.channels).max(1);
        let rate = f64::from(self.format.sample_rate);

        // The stretch's own tracks.
        let stretch = &self.plan.stretches[place];
        let follows_the_last = place > 0 && stretch.follows;
        let followed = (self.plan.stretches.get(place + 1)).is_some_and(|next| next.follows);
        let mut running = match self.running.take() {
            Some(running) if running.0 == place && running.2 == self.at => running,
            _ => {
                let mut feed = Feed::open(&stretch.file, self.format, &stretch.pieces)?;
                feed.start(Duration::from_secs_f64((self.at - first) as f64 / rate))?;
                (place, feed, self.at)
            }
        };
        let heard = running.1.read(frames)?;
        running.2 = self.at + frames;
        self.running = Some(running);

        let cut_fade = ((CUT_FADE.as_secs_f64() * rate).round() as usize).max(1);
        let fade_in = self.plan.fade_in.as_secs_f64() * rate;
        let fade_out = self.plan.fade_out.as_secs_f64() * rate;
        let weight = |weights: &[f32], track: usize| weights.get(track).copied().unwrap_or(0.0);
        let before = follows_the_last.then(|| &self.plan.stretches[place - 1]);
        let mut mix = vec![0f32; frames * channels];
        let mut tracks = vec![vec![0f32; frames * channels]; self.beside];
        // What the fades at the edit's ends make of each frame.
        let mut faded = vec![1f32; frames];
        for (frame, faded) in faded.iter_mut().enumerate() {
            let at = (self.at + frame) as f64;
            if fade_in > 0.0 {
                *faded = faded.min((at / fade_in) as f32);
            }
            if fade_out > 0.0 {
                *faded = faded.min(((end as f64 - 1.0 - at) / fade_out) as f32);
            }
            *faded = faded.clamp(0.0, 1.0);
        }
        for frame in 0..frames {
            let into = self.at + frame - first;
            let left = last - 1 - (self.at + frame);
            // Down to nothing on a cut, and how far the weights have come
            // from those of the stretch this one runs on from.
            let mut cut = 1f32;
            let mut come = 1f32;
            if into < cut_fade && place > 0 {
                if follows_the_last {
                    come = into as f32 / cut_fade as f32;
                } else {
                    cut = into as f32 / cut_fade as f32;
                }
            }
            if left < cut_fade && place + 1 < self.plan.stretches.len() && !followed {
                cut = cut.min(left as f32 / cut_fade as f32);
            }
            let between = |weights: fn(&SoundStretch) -> &Vec<f32>, track: usize| {
                let now = weight(weights(stretch), track);
                match before {
                    Some(before) if come < 1.0 => {
                        let was = weight(weights(before), track);
                        was + (now - was) * come
                    }
                    _ => now,
                }
            };
            let gain = cut * faded[frame];
            for (track, samples) in heard.iter().enumerate() {
                let in_the_mix = between(|stretch| &stretch.mix, track) * gain;
                let by_itself = between(|stretch| &stretch.own, track) * gain;
                let samples = &samples[frame * channels..(frame + 1) * channels];
                let out = frame * channels..(frame + 1) * channels;
                if in_the_mix != 0.0 {
                    for (mixed, sample) in mix[out.clone()].iter_mut().zip(samples) {
                        *mixed += sample * in_the_mix;
                    }
                }
                if let Some(beside) = track.checked_sub(1).and_then(|at| tracks.get_mut(at)) {
                    for (own, sample) in beside[out].iter_mut().zip(samples) {
                        *own = sample * by_itself;
                    }
                }
            }
        }

        // The added sounds that are heard during this block.
        let block = self.at..self.at + frames;
        for added in &mut self.added {
            let from = added.frames.start.max(block.start);
            let until = added.frames.end.min(block.end);
            if from >= until {
                continue;
            }
            if added.running != Some(from) {
                let into = Duration::from_secs_f64((from - added.frames.start) as f64 / rate);
                added.feed.start(into)?;
            }
            let heard = added.feed.read(until - from)?;
            added.running = Some(until);
            let Some(samples) = heard.first() else {
                continue;
            };
            for frame in from..until {
                // Its own two ends are faded like a cut.
                let ends = (frame - added.frames.start).min(added.frames.end - 1 - frame);
                let gain = (ends as f32 / cut_fade as f32).min(1.0) * faded[frame - block.start];
                let read = (frame - from) * channels;
                let out = (frame - block.start) * channels;
                for channel in 0..channels {
                    mix[out + channel] += samples[read + channel] * gain;
                }
            }
        }

        for sample in &mut mix {
            *sample = sample.clamp(-1.0, 1.0);
        }
        let at = self.time(self.at);
        self.at += frames;
        Ok(Some(SoundBlock { at, mix, tracks }))
    }
}

/// Every sound track of one file, paced as its pieces say, read from a
/// time on as sample frames that line up: frame `n` of every track is
/// heard at the same moment.
struct Feed {
    /// `None` for a file with no sound track.
    paced: Option<PacedSound>,
    channels: usize,
    rate: f64,
    /// The time in the pieces of the first frame after
    /// [`start`](Self::start).
    from: Duration,
    /// How many frames were handed out since then.
    given: usize,
    /// Per track: the samples not yet handed out.
    held: Vec<Vec<f32>>,
    /// The file has no more.
    ended: bool,
}

impl Feed {
    fn open(file: &Path, format: SoundFormat, pieces: &[Piece]) -> Result<Self, Error> {
        let media = crate::open(file)?;
        let tracks = media.facts().sound_tracks.len();
        let formats = vec![format; tracks];
        let paced = match tracks {
            0 => None,
            _ => Some(PacedSound::new(
                media.sound_reader(&formats)?,
                &formats,
                pieces,
            )),
        };
        Ok(Self {
            paced,
            channels: usize::from(format.channels).max(1),
            rate: f64::from(format.sample_rate),
            from: Duration::ZERO,
            given: 0,
            held: vec![Vec::new(); tracks],
            ended: tracks == 0,
        })
    }

    /// Continues from `from`, a time in the pieces as they play.
    fn start(&mut self, from: Duration) -> Result<(), Error> {
        self.from = from;
        self.given = 0;
        for held in &mut self.held {
            held.clear();
        }
        self.ended = self.paced.is_none();
        if let Some(paced) = &mut self.paced {
            paced.seek(from);
        }
        Ok(())
    }

    /// The next `frames` sample frames of every track. What a track does
    /// not have is silence.
    fn read(&mut self, frames: usize) -> Result<Vec<Vec<f32>>, Error> {
        let wanted = frames * self.channels;
        let most = wanted + (HELD_AHEAD.as_secs_f64() * self.rate) as usize * self.channels;
        while !self.ended
            && self.held.iter().any(|held| held.len() < wanted)
            && self.held.iter().all(|held| held.len() < most)
        {
            let next = match &mut self.paced {
                Some(paced) => paced.next()?,
                None => None,
            };
            let Some((track, sound)) = next else {
                self.ended = true;
                break;
            };
            // Where the sound belongs, counted in frames from the start.
            let belongs = (sound.at.saturating_sub(self.from).as_secs_f64() * self.rate).round();
            let belongs = belongs as usize;
            let held = &mut self.held[track];
            let has = self.given + held.len() / self.channels;
            if belongs > has {
                held.resize(held.len() + (belongs - has) * self.channels, 0.0);
                held.extend_from_slice(&sound.samples);
            } else {
                let early = ((has - belongs) * self.channels).min(sound.samples.len());
                held.extend_from_slice(&sound.samples[early..]);
            }
        }
        self.given += frames;
        Ok(self
            .held
            .iter_mut()
            .map(|held| {
                let mut read: Vec<f32> = held.drain(..wanted.min(held.len())).collect();
                read.resize(wanted, 0.0);
                read
            })
            .collect())
    }
}
