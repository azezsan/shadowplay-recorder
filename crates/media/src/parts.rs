//! The parts of a video decoded as one unbroken video: what an edit that
//! cuts its source plays and exports from.
//!
//! A [`PartsDecoder`] is given stretches of one file, in the order they
//! are to come out, and hands out their pictures and sound with times
//! that run on from one stretch into the next: the time of whatever it
//! gives is a time in the result, not in the file.
//!
//! Getting to the start of a stretch costs a seek, which decodes from the
//! key frame before it and can take longer than a picture stays up. So
//! while one stretch is decoded, a second decoder is brought to the start
//! of the next on a thread of its own, and at the cut the two change
//! places. That is what lets a [`Player`] play across a cut without a
//! pause.
//!
//! [`Decoding`] is what a [`Player`] needs from whatever it plays; a
//! [`Decoder`] is one and a [`PartsDecoder`] is another.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::{
    DecodeOptions, Decoded, Decoder, Error, Facts, Media, PictureFinish, Player, PlayerOptions,
};

/// Something that gives pictures and sound in order and can be moved to a
/// time: what a [`Player`] plays.
pub trait Decoding: Send {
    /// The next picture or stretch of sound, or `None` at the end.
    fn next(&mut self) -> Result<Option<Decoded>, Error>;
    /// Continues from `to`: the next picture is the one on show then.
    fn seek(&mut self, to: Duration) -> Result<(), Error>;
    /// The graphics-card decoder that made the last picture, if one did.
    fn accelerator(&self) -> Option<&'static str>;

    // Look back (#89): a recording that is still being written.
    /// How much of a followed recording is written, as of now. Nothing
    /// for anything that is whole.
    fn written(&mut self) -> Duration {
        Duration::ZERO
    }
    /// Whether more of a followed recording was written since its end was
    /// reached. Never for anything that is whole.
    fn grown(&mut self) -> Result<bool, Error> {
        Ok(false)
    }
}

impl Decoding for Decoder {
    fn next(&mut self) -> Result<Option<Decoded>, Error> {
        Decoder::next(self)
    }

    fn seek(&mut self, to: Duration) -> Result<(), Error> {
        Decoder::seek(self, to)
    }

    fn accelerator(&self) -> Option<&'static str> {
        Decoder::accelerator(self)
    }

    fn written(&mut self) -> Duration {
        Decoder::written(self)
    }

    fn grown(&mut self) -> Result<bool, Error> {
        Decoder::grown(self)
    }
}

/// Stretches of one video file decoded one after another.
pub struct PartsDecoder {
    /// The files the stretches are of (#70: an edit can join videos).
    medias: Vec<Media>,
    /// Which of them each stretch is of.
    files: Vec<usize>,
    /// Which of them `decoder` has open.
    decoding: usize,
    options: DecodeOptions,
    /// The stretches of the file, in the order they come out. Stretches
    /// that follow each other in the file are one.
    parts: Vec<Range<Duration>>,
    /// When each stretch starts in the result.
    starts: Vec<Duration>,
    length: Duration,
    has_pictures: bool,
    has_sound: bool,
    /// The stretch being decoded.
    place: usize,
    decoder: Decoder,
    /// Decoded while the decoder was brought to its stretch, and not yet
    /// handed out.
    waiting: VecDeque<Decoded>,
    /// The stretch's pictures, and its sound, have all come out.
    pictures_done: bool,
    sound_done: bool,
    ended: bool,
    /// A second decoder on its way to the start of a later stretch.
    ahead: Option<Ahead>,
    /// A decoder with nothing to do, for the next one sent ahead, and
    /// the file it has open.
    spare: Option<(usize, Decoder)>,
}

struct Ahead {
    place: usize,
    thread: JoinHandle<Result<Ready, Error>>,
}

/// A decoder at the start of a stretch, with what it decoded getting there.
type Ready = (Decoder, VecDeque<Decoded>);

impl PartsDecoder {
    /// Opens `video` to decode `parts` of it, each a stretch of time in
    /// the file, in the order given.
    pub fn open(
        video: &Path,
        options: DecodeOptions,
        parts: Vec<Range<Duration>>,
    ) -> Result<Self, Error> {
        let parts = parts.into_iter().map(|part| (video.to_path_buf(), part));
        Self::open_files(parts.collect(), options)
    }

    /// Opens stretches of more than one video file to decode as one video
    /// (#70): each part is a file and a stretch of time in it, in the
    /// order given. [`facts`](Self::facts) are the first file's.
    pub fn open_files(
        parts: Vec<(PathBuf, Range<Duration>)>,
        options: DecodeOptions,
    ) -> Result<Self, Error> {
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut joined: Vec<Range<Duration>> = Vec::new();
        let mut files: Vec<usize> = Vec::new();
        for (path, part) in parts.into_iter().filter(|(_, part)| part.start < part.end) {
            let file = paths.iter().position(|known| *known == path);
            let file = file.unwrap_or_else(|| {
                paths.push(path);
                paths.len() - 1
            });
            match joined.last_mut() {
                Some(last) if last.end == part.start && files.last() == Some(&file) => {
                    last.end = part.end;
                }
                _ => {
                    joined.push(part);
                    files.push(file);
                }
            }
        }
        if joined.is_empty() {
            return Err(Error::new(
                "could not decode the video",
                "no part of it is kept",
            ));
        }
        let mut length = Duration::ZERO;
        let starts = joined
            .iter()
            .map(|part| {
                let start = length;
                length += part.end - part.start;
                start
            })
            .collect();
        let medias = paths
            .iter()
            .map(|path| crate::open(path))
            .collect::<Result<Vec<Media>, Error>>()?;
        let media = &medias[files[0]];
        let facts = media.facts();
        let has_pictures = facts.picture.is_some();
        let has_sound = options.sound.is_some() && facts.sound_tracks.len() > options.sound_track;
        let mut decoder = media.decoder(options)?;
        if !joined[0].start.is_zero() {
            decoder.seek(joined[0].start)?;
        }
        let mut parts = Self {
            decoding: files[0],
            medias,
            files,
            options,
            parts: joined,
            starts,
            length,
            has_pictures,
            has_sound,
            place: 0,
            decoder,
            waiting: VecDeque::new(),
            pictures_done: false,
            sound_done: false,
            ended: false,
            ahead: None,
            spare: None,
        };
        parts.send_ahead();
        Ok(parts)
    }

    /// The file's facts, with the length of the result in place of the
    /// file's.
    pub fn facts(&self) -> Facts {
        Facts {
            length: self.length,
            ..self.medias[0].facts().clone()
        }
    }

    /// The next picture or stretch of sound of the result, or `None` at
    /// its end. After the end, [`seek`](Self::seek) makes it usable again.
    // Not an `Iterator`: it can fail, and it starts again after a seek.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Decoded>, Error> {
        loop {
            if self.ended {
                return Ok(None);
            }
            let part = self.parts[self.place].clone();
            let starts = self.starts[self.place];
            // A time in the file as a time in the result.
            let moved = |at: Duration| starts + at.saturating_sub(part.start);
            let decoded = match self.waiting.pop_front() {
                Some(decoded) => Some(decoded),
                None => self.decoder.next()?,
            };
            match decoded {
                Some(Decoded::Picture(mut picture)) => {
                    if picture.starts >= part.end {
                        self.pictures_done = true;
                    } else if !self.pictures_done {
                        picture.at = moved(picture.at);
                        picture.starts = moved(picture.starts);
                        return Ok(Some(Decoded::Picture(picture)));
                    }
                }
                Some(Decoded::Sound(mut sound)) => {
                    let Some(format) = self.options.sound else {
                        continue;
                    };
                    if sound.at >= part.end {
                        self.sound_done = true;
                    } else if !self.sound_done {
                        // What plays past the cut is cut off.
                        let channels = usize::from(format.channels).max(1);
                        let room = (part.end - sound.at).as_secs_f64();
                        let frames = (room * f64::from(format.sample_rate)).round() as usize;
                        sound.samples.truncate(frames * channels);
                        sound.at = moved(sound.at);
                        if !sound.samples.is_empty() {
                            return Ok(Some(Decoded::Sound(sound)));
                        }
                    }
                }
                None => {
                    self.pictures_done = true;
                    self.sound_done = true;
                }
            }
            if (self.pictures_done || !self.has_pictures) && (self.sound_done || !self.has_sound) {
                self.go_on()?;
            }
        }
    }

    /// Continues from `to`, a time in the result: the next picture is the
    /// one on show then, and the next sound starts there.
    pub fn seek(&mut self, to: Duration) -> Result<(), Error> {
        let to = to.min(self.length);
        let place = self
            .starts
            .iter()
            .rposition(|start| *start <= to)
            .unwrap_or(0);
        self.take_up(place)?;
        self.decoder
            .seek(self.parts[place].start + (to - self.starts[place]))?;
        self.start_part(place);
        Ok(())
    }

    /// The graphics-card decoder that made the last picture, or `None` if
    /// the processor did.
    pub fn accelerator(&self) -> Option<&'static str> {
        self.decoder.accelerator()
    }

    /// Moves on to the stretch after the one that just ended, taking the
    /// decoder that was sent ahead to it.
    fn go_on(&mut self) -> Result<(), Error> {
        let next = self.place + 1;
        if next >= self.parts.len() {
            self.ended = true;
            return Ok(());
        }
        let ready = match self.ahead.take() {
            Some(ahead) if ahead.place == next => ahead
                .thread
                .join()
                .map_err(|_| Error::new("could not decode the video", "its decoder gave up"))
                .and_then(|ready| ready)
                .inspect_err(|e| log::debug!("a decoder sent ahead did not arrive: {e}"))
                .ok(),
            _ => None,
        };
        match ready {
            Some((decoder, waiting)) => {
                let spare = std::mem::replace(&mut self.decoder, decoder);
                self.spare = Some((self.decoding, spare));
                self.decoding = self.files[next];
                self.start_part(next);
                self.waiting = waiting;
            }
            None => {
                self.take_up(next)?;
                self.decoder.seek(self.parts[next].start)?;
                self.start_part(next);
            }
        }
        Ok(())
    }

    /// Makes `decoder` one of the file the stretch at `place` is of.
    fn take_up(&mut self, place: usize) -> Result<(), Error> {
        let file = self.files[place];
        if file != self.decoding {
            let decoder = self.medias[file].decoder(self.options)?;
            self.spare = Some((self.decoding, std::mem::replace(&mut self.decoder, decoder)));
            self.decoding = file;
        }
        Ok(())
    }

    /// Notes that the decoder is now in the stretch at `place`, and sends
    /// another ahead to the one after it.
    fn start_part(&mut self, place: usize) {
        self.place = place;
        self.waiting.clear();
        self.pictures_done = false;
        self.sound_done = false;
        self.ended = false;
        self.send_ahead();
    }

    /// Brings a second decoder to the start of the stretch after this one,
    /// on a thread of its own, unless one is on its way there already.
    fn send_ahead(&mut self) {
        let next = self.place + 1;
        if matches!(&self.ahead, Some(ahead) if ahead.place == next) {
            return;
        }
        // One sent somewhere else is let go: it finishes and is dropped.
        self.ahead = None;
        let Some(part) = self.parts.get(next).cloned() else {
            return;
        };
        let file = self.files[next];
        let (media, options) = (self.medias[file].clone(), self.options);
        // A spare of another file is of no use here.
        let spare = self.spare.take().filter(|(of, _)| *of == file);
        let has_pictures = self.has_pictures;
        let arrive = move || -> Result<Ready, Error> {
            let mut decoder = match spare {
                Some((_, spare)) => spare,
                None => media.decoder(options)?,
            };
            decoder.seek(part.start)?;
            let mut waiting = VecDeque::new();
            // The seek is only carried out when something is asked for:
            // up to the first picture, the slow part is done here.
            while let Some(decoded) = decoder.next()? {
                let arrived = !has_pictures || matches!(decoded, Decoded::Picture(_));
                waiting.push_back(decoded);
                if arrived {
                    break;
                }
            }
            Ok((decoder, waiting))
        };
        match std::thread::Builder::new()
            .name("video decoder ahead".into())
            .spawn(arrive)
        {
            Ok(thread) => {
                self.ahead = Some(Ahead {
                    place: next,
                    thread,
                })
            }
            Err(e) => log::debug!("could not send a decoder ahead: {e}"),
        }
    }
}

impl Decoding for PartsDecoder {
    fn next(&mut self) -> Result<Option<Decoded>, Error> {
        PartsDecoder::next(self)
    }

    fn seek(&mut self, to: Duration) -> Result<(), Error> {
        PartsDecoder::seek(self, to)
    }

    fn accelerator(&self) -> Option<&'static str> {
        PartsDecoder::accelerator(self)
    }
}

impl Player {
    /// Opens `parts` of a video, each a stretch of time in the file, to
    /// play one after another as one video, paused on the first picture.
    /// Every time the player takes or gives is a time in that result.
    /// Each picture passes through `finish`, as in
    /// [`open_through`](Self::open_through).
    pub fn open_parts(
        video: &Path,
        options: PlayerOptions,
        parts: Vec<Range<Duration>>,
        finish: PictureFinish,
    ) -> Result<Self, Error> {
        let facts = crate::open(video)?.facts().clone();
        // Sound is the clock only when there is sound to hear.
        let sound = options.sound.filter(|_| !facts.sound_tracks.is_empty());
        let decoder = PartsDecoder::open(
            video,
            DecodeOptions {
                max_width: options.max_width,
                sound,
                sound_track: 0,
                hardware: options.hardware,
                keep_hdr: options.keep_hdr,
            },
            parts,
        )?;
        let facts = decoder.facts();
        Self::open_over(Box::new(decoder), facts, sound, finish)
    }
}
