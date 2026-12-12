//! A video played piece by piece, each piece at its own pace: what an
//! edit with speeds, parts played backwards and holds is previewed and
//! exported from.
//!
//! A [`Piece`] is a stretch of the file with how long it lasts in the
//! result and which way it goes by: forwards at a steady or steadily
//! changing speed, backwards, or as one picture that stays. A
//! [`PacedDecoder`] is given the pieces in the order they play and hands
//! out pictures and sound with times in the result, as a
//! [`PartsDecoder`] does for pieces that all play as recorded.
//!
//! - Pictures of forward pieces come from a [`PartsDecoder`] over those
//!   pieces, so a cut still costs no seek, and only their times change.
//! - A piece played backwards is decoded a short stretch at a time, from
//!   its end, and each stretch is handed out last picture first. Only one
//!   stretch of pictures is ever in memory.
//! - A hold is the one picture on show at its place in the file.
//! - Sound is read apart from the pictures and paced by a
//!   [`PacedSound`]: pitch kept at any speed, silence for a hold and for
//!   a piece played backwards.

use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use crate::{
    DecodeOptions, Decoded, Decoder, Decoding, Error, Facts, Media, PacedSound, PartsDecoder,
    Picture, PictureFinish, Player, PlayerOptions, Sound,
};

/// How far ahead of the pictures sound is handed out, so that a player
/// always has sound waiting when a picture is due.
const SOUND_LEADS: Duration = Duration::from_millis(500);
/// How many bytes of pictures of a piece played backwards are decoded at
/// a time, and the fewest and most pictures that is.
const BACKWARD_BYTES: u64 = 256 * 1024 * 1024;
const BACKWARD_PICTURES: Range<u64> = 4..120;
/// One picture's time in a video that does not say its rate.
const UNKNOWN_FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// A stretch of a video file and how it plays.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// The stretch of the file, as times in it. For a hold both ends are
    /// the time of its picture.
    pub source: Range<Duration>,
    /// How long it lasts in the result.
    pub length: Duration,
    pub pace: Pace,
}

/// Which way a piece's stretch of the file goes by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace {
    /// Forwards, the speed going in a straight line from `from` to `to`
    /// times the recorded one over the piece. The same twice is a steady
    /// speed.
    Forward { from: f64, to: f64 },
    /// From its end to its start at a steady speed, in silence.
    Backward,
    /// The picture on show at its start stays, in silence.
    Hold,
}

impl Piece {
    /// A stretch of the file played as it was recorded.
    pub fn as_it_is(source: Range<Duration>) -> Self {
        Self {
            length: source.end.saturating_sub(source.start),
            source,
            pace: Pace::Forward { from: 1.0, to: 1.0 },
        }
    }

    /// Whether it plays forwards at the speed it was recorded at.
    pub(crate) fn as_recorded(&self) -> bool {
        self.pace == Pace::Forward { from: 1.0, to: 1.0 }
    }

    /// How much of the file it holds.
    fn span(&self) -> Duration {
        self.source.end.saturating_sub(self.source.start)
    }

    /// The time in the file that plays `time` into the piece. The
    /// core's `edit::pace::Run::source_at` says the same of a run, and
    /// `recorder-render`'s `pieces` tests that the two agree.
    pub fn source_at(&self, time: Duration) -> Duration {
        let (span, length) = (self.span().as_secs_f64(), self.length.as_secs_f64());
        let time = time.as_secs_f64().min(length);
        match self.pace {
            _ if length <= 0.0 => self.source.start,
            Pace::Forward { from, to } if from == to => {
                self.source.start + seconds(span * time / length)
            }
            Pace::Forward { from, to } => {
                // The speed is a straight line, so the file gone by is
                // the area under it: scaled so that the whole piece is
                // exactly the whole stretch.
                let area = from * time + (to - from) * time * time / (2.0 * length);
                let whole = (from + to) / 2.0 * length;
                self.source.start + seconds((span * area / whole).min(span))
            }
            Pace::Backward => self
                .source
                .end
                .saturating_sub(seconds(span * time / length)),
            Pace::Hold => self.source.start,
        }
    }

    /// How far into the piece the file's time `source` plays.
    pub fn time_of(&self, source: Duration) -> Duration {
        let (span, length) = (self.span().as_secs_f64(), self.length.as_secs_f64());
        if span <= 0.0 {
            return Duration::ZERO;
        }
        let gone = source
            .saturating_sub(self.source.start)
            .as_secs_f64()
            .min(span);
        let time = match self.pace {
            Pace::Forward { from, to } if from != to => {
                // The other way round: the time t at which the area under
                // the line, from*t + a*t*t, has come to what has gone by.
                let a = (to - from) / (2.0 * length);
                let area = gone / span * ((from + to) / 2.0 * length);
                (-from + (from * from + 4.0 * a * area).max(0.0).sqrt()) / (2.0 * a)
            }
            Pace::Forward { .. } => gone / span * length,
            Pace::Backward => (span - gone) / span * length,
            Pace::Hold => 0.0,
        };
        seconds(time.clamp(0.0, length))
    }
}

fn seconds(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

/// The pieces that can play: one that lasts no time, or plays nothing of
/// the file, is left out.
fn playable(pieces: Vec<Piece>) -> Vec<Piece> {
    let plays = |piece: &Piece| {
        !piece.length.is_zero()
            && (piece.pace == Pace::Hold || piece.source.start < piece.source.end)
    };
    pieces.into_iter().filter(plays).collect()
}

/// A video file decoded as its pieces say.
pub struct PacedDecoder {
    facts: Facts,
    length: Duration,
    pictures: Option<Pictures>,
    sound: Option<PacedSound>,
    /// The next of each, decoded and not yet handed out.
    picture: Option<Picture>,
    heard: Option<Sound>,
    pictures_over: bool,
    sound_over: bool,
}

impl PacedDecoder {
    /// Opens `video` to decode `pieces` of it in the order given. Sound
    /// is the track `options.sound_track`, if `options.sound` asks for
    /// any.
    pub fn open(video: &Path, options: DecodeOptions, pieces: Vec<Piece>) -> Result<Self, Error> {
        let media = crate::open(video)?;
        let pieces = playable(pieces);
        if pieces.is_empty() {
            return Err(Error::new(
                "could not decode the video",
                "no part of it is kept",
            ));
        }
        let length = pieces.iter().map(|piece| piece.length).sum();
        let facts = Facts {
            length,
            ..media.facts().clone()
        };
        let track = options.sound_track;
        let sound = match options.sound.filter(|_| facts.sound_tracks.len() > track) {
            Some(format) => {
                let reader = media.sound_track_reader(track, format)?;
                Some(PacedSound::new(reader, &[format], &pieces))
            }
            None => None,
        };
        let pictures = match facts.picture.is_some() {
            true => Some(Pictures::open(&media, options, pieces)?),
            false => None,
        };
        Ok(Self {
            facts,
            length,
            pictures,
            sound,
            picture: None,
            heard: None,
            pictures_over: false,
            sound_over: false,
        })
    }

    /// The file's facts, with the length of the result in place of the
    /// file's.
    pub fn facts(&self) -> Facts {
        self.facts.clone()
    }

    /// The next picture or stretch of sound of the result, or `None` at
    /// its end. After the end, [`seek`](Self::seek) makes it usable again.
    // Not an `Iterator`: it can fail, and it starts again after a seek.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Decoded>, Error> {
        if self.picture.is_none() && !self.pictures_over {
            self.picture = match &mut self.pictures {
                Some(pictures) => pictures.next()?,
                None => None,
            };
            self.pictures_over = self.picture.is_none();
        }
        if self.heard.is_none() && !self.sound_over {
            self.heard = match &mut self.sound {
                Some(sound) => sound.next()?.map(|(_, sound)| sound),
                None => None,
            };
            self.sound_over = self.heard.is_none();
        }
        let sound_first = match (&self.picture, &self.heard) {
            (Some(picture), Some(heard)) => heard.at <= picture.starts + SOUND_LEADS,
            (None, Some(_)) => true,
            _ => false,
        };
        Ok(match sound_first {
            true => self.heard.take().map(Decoded::Sound),
            false => self.picture.take().map(Decoded::Picture),
        })
    }

    /// Continues from `to`, a time in the result: the next picture is the
    /// one on show then, and the next sound starts there.
    pub fn seek(&mut self, to: Duration) -> Result<(), Error> {
        let to = to.min(self.length);
        if let Some(pictures) = &mut self.pictures {
            pictures.seek(to)?;
        }
        if let Some(sound) = &mut self.sound {
            sound.seek(to);
        }
        (self.picture, self.heard) = (None, None);
        (self.pictures_over, self.sound_over) = (false, false);
        Ok(())
    }

    /// The graphics-card decoder that made the last picture, or `None` if
    /// the processor did.
    pub fn accelerator(&self) -> Option<&'static str> {
        self.pictures.as_ref().and_then(Pictures::accelerator)
    }
}

impl Decoding for PacedDecoder {
    fn next(&mut self) -> Result<Option<Decoded>, Error> {
        PacedDecoder::next(self)
    }

    fn seek(&mut self, to: Duration) -> Result<(), Error> {
        PacedDecoder::seek(self, to)
    }

    fn accelerator(&self) -> Option<&'static str> {
        PacedDecoder::accelerator(self)
    }
}

/// The pictures of the pieces, with times in the result.
struct Pictures {
    media: Media,
    options: DecodeOptions,
    pieces: Vec<Piece>,
    /// When each piece starts in the result.
    starts: Vec<Duration>,
    /// For each forward piece, when it starts in what `forward` decodes:
    /// the forward pieces one after another.
    forward_starts: Vec<Duration>,
    /// Decodes every forward piece, in order.
    forward: Option<PartsDecoder>,
    /// A picture `forward` gave that belongs to a later piece.
    waiting: Option<Picture>,
    /// Decodes holds and pieces played backwards. Opened when needed.
    other: Option<Decoder>,
    /// The piece being decoded.
    place: usize,
    /// The hold at `place` has given its picture.
    held: bool,
    backward: Option<Backward>,
    /// After a seek: where it asked to be. No picture is shown before.
    from: Duration,
    frame_time: Duration,
    /// How much of the file a piece played backwards is decoded at once.
    backward_stretch: Duration,
}

/// A piece played backwards, part-way through.
struct Backward {
    /// Decoded and not yet handed out, in the file's order: the last is
    /// the next to show.
    pictures: Vec<Picture>,
    /// The time in the file before which nothing is decoded yet.
    reached: Duration,
}

impl Pictures {
    fn open(media: &Media, options: DecodeOptions, pieces: Vec<Piece>) -> Result<Self, Error> {
        let options = DecodeOptions {
            sound: None,
            ..options
        };
        let (mut at, mut forward_at) = (Duration::ZERO, Duration::ZERO);
        let (mut starts, mut forward_starts, mut forwards) = (Vec::new(), Vec::new(), Vec::new());
        for piece in &pieces {
            starts.push(at);
            forward_starts.push(forward_at);
            at += piece.length;
            if matches!(piece.pace, Pace::Forward { .. }) {
                forward_at += piece.span();
                forwards.push(piece.source.clone());
            }
        }
        let forward = match forwards.is_empty() {
            true => None,
            false => Some(PartsDecoder::open(media.path(), options, forwards)?),
        };
        let picture = media.facts().picture.as_ref();
        let frame_time = picture
            .map(|picture| picture.frame_rate.frame_time())
            .filter(|time| !time.is_zero())
            .unwrap_or(UNKNOWN_FRAME_TIME);
        let bytes = picture.map_or(1, |picture| {
            let width = u64::from(picture.width.min(options.max_width).max(1));
            let height = u64::from(picture.height) * width / u64::from(picture.width.max(1));
            width * height.max(1) * 4
        });
        let at_once =
            (BACKWARD_BYTES / bytes).clamp(BACKWARD_PICTURES.start, BACKWARD_PICTURES.end);
        Ok(Self {
            media: media.clone(),
            options,
            pieces,
            starts,
            forward_starts,
            forward,
            waiting: None,
            other: None,
            place: 0,
            held: false,
            backward: None,
            from: Duration::ZERO,
            frame_time,
            backward_stretch: frame_time.mul_f64(at_once as f64),
        })
    }

    fn accelerator(&self) -> Option<&'static str> {
        let forward = self.forward.as_ref().and_then(PartsDecoder::accelerator);
        forward.or_else(|| self.other.as_ref().and_then(Decoder::accelerator))
    }

    fn next(&mut self) -> Result<Option<Picture>, Error> {
        loop {
            let Some(piece) = self.pieces.get(self.place).cloned() else {
                return Ok(None);
            };
            let starts = self.starts[self.place];
            let shown = match piece.pace {
                Pace::Forward { .. } => self.next_forward(&piece, starts)?,
                Pace::Hold => self.next_held(&piece, starts)?,
                Pace::Backward => self.next_backward(&piece, starts)?,
            };
            match shown {
                Some(mut picture) => {
                    picture.at = picture.starts.max(self.from);
                    return Ok(Some(picture));
                }
                None => {
                    self.place += 1;
                    self.held = false;
                    self.backward = None;
                }
            }
        }
    }

    /// The next picture of the forward piece at `place`, or `None` when
    /// it has given them all.
    fn next_forward(&mut self, piece: &Piece, starts: Duration) -> Result<Option<Picture>, Error> {
        let begins = self.forward_starts[self.place];
        let picture = match self.waiting.take() {
            Some(picture) => Some(picture),
            None => match &mut self.forward {
                Some(forward) => next_picture(|| forward.next())?,
                None => None,
            },
        };
        let Some(mut picture) = picture else {
            return Ok(None);
        };
        if picture.starts >= begins + piece.span() {
            self.waiting = Some(picture);
            return Ok(None);
        }
        let into = picture.starts.saturating_sub(begins);
        picture.starts = starts + piece.time_of(piece.source.start + into);
        Ok(Some(picture))
    }

    /// The picture of the hold at `place`, once.
    fn next_held(&mut self, piece: &Piece, starts: Duration) -> Result<Option<Picture>, Error> {
        if std::mem::replace(&mut self.held, true) {
            return Ok(None);
        }
        // A hold at the end of the file is of its last picture.
        let last = self.media.facts().length.saturating_sub(self.frame_time);
        let other = self.other()?;
        for at in [piece.source.start.min(last), Duration::ZERO] {
            other.seek(at)?;
            if let Some(mut picture) = next_picture(|| other.next())? {
                picture.starts = starts;
                return Ok(Some(picture));
            }
        }
        Ok(None)
    }

    /// The next picture of the piece played backwards at `place`: the one
    /// before the last one given.
    fn next_backward(&mut self, piece: &Piece, starts: Duration) -> Result<Option<Picture>, Error> {
        let stretch = self.backward_stretch;
        loop {
            let backward = self.backward.get_or_insert(Backward {
                pictures: Vec::new(),
                reached: piece.source.end,
            });
            if let Some(picture) = backward.pictures.pop() {
                return Ok(Some(picture));
            }
            let until = backward.reached;
            if until <= piece.source.start {
                return Ok(None);
            }
            // The stretch of the file before what was decoded so far, read
            // forwards as every video must be.
            let begins = until.saturating_sub(stretch).max(piece.source.start);
            let other = self.other()?;
            other.seek(begins)?;
            let mut read: Vec<Picture> = Vec::new();
            let mut ends = piece.source.end;
            while let Some(picture) = next_picture(|| other.next())? {
                if picture.starts >= until {
                    ends = picture.starts;
                    break;
                }
                read.push(picture);
            }
            // A picture already on show when the stretch begins belongs
            // to the stretch before, unless there is none.
            if begins > piece.source.start
                && read.first().is_some_and(|first| first.starts < begins)
            {
                read.remove(0);
            }
            // Played backwards a picture shows from when the one after it
            // in the file, shown before it, has had its time.
            let mut pictures = Vec::with_capacity(read.len());
            for mut picture in read.into_iter().rev() {
                let showed_until = ends.min(piece.source.end);
                ends = picture.starts;
                picture.starts = starts + piece.time_of(showed_until);
                pictures.push(picture);
            }
            pictures.reverse();
            let backward = self.backward.as_mut().expect("set above");
            backward.pictures = pictures;
            backward.reached = begins;
        }
    }

    fn seek(&mut self, to: Duration) -> Result<(), Error> {
        let place = (self.starts.iter())
            .rposition(|start| *start <= to)
            .unwrap_or(0);
        let piece = self.pieces[place].clone();
        let into = to.saturating_sub(self.starts[place]);
        (self.place, self.from) = (place, to);
        (self.waiting, self.held, self.backward) = (None, false, None);
        let forward_from = match piece.pace {
            Pace::Forward { .. } => {
                let source = piece.source_at(into).saturating_sub(piece.source.start);
                Some(self.forward_starts[place] + source)
            }
            Pace::Hold | Pace::Backward => {
                if piece.pace == Pace::Backward {
                    // Going backwards, the picture on show at a time is
                    // the last one that starts before it in the file.
                    let first = piece.source.start + Duration::from_micros(1);
                    self.backward = Some(Backward {
                        pictures: Vec::new(),
                        reached: piece.source_at(into).max(first).min(piece.source.end),
                    });
                }
                // The forward pieces go on from the next one of them.
                let next = (place + 1..self.pieces.len())
                    .find(|next| matches!(self.pieces[*next].pace, Pace::Forward { .. }));
                next.map(|next| self.forward_starts[next])
            }
        };
        if let (Some(forward), Some(from)) = (&mut self.forward, forward_from) {
            forward.seek(from)?;
        }
        Ok(())
    }

    fn other(&mut self) -> Result<&mut Decoder, Error> {
        if self.other.is_none() {
            self.other = Some(self.media.decoder(self.options)?);
        }
        Ok(self.other.as_mut().expect("just opened"))
    }
}

/// The next picture `next` gives, passing over sound.
fn next_picture(
    mut next: impl FnMut() -> Result<Option<Decoded>, Error>,
) -> Result<Option<Picture>, Error> {
    while let Some(decoded) = next()? {
        if let Decoded::Picture(picture) = decoded {
            return Ok(Some(picture));
        }
    }
    Ok(None)
}

impl Player {
    /// Opens `pieces` of a video to play one after another as one video,
    /// each at its own pace, paused on the first picture. Every time the
    /// player takes or gives is a time in that result. Each picture
    /// passes through `finish`, as in
    /// [`open_through`](Self::open_through).
    pub fn open_paced(
        video: &Path,
        options: PlayerOptions,
        pieces: Vec<Piece>,
        finish: PictureFinish,
    ) -> Result<Self, Error> {
        let facts = crate::open(video)?.facts().clone();
        // Sound is the clock only when there is sound to hear.
        let sound = options.sound.filter(|_| !facts.sound_tracks.is_empty());
        let decoder = PacedDecoder::open(
            video,
            DecodeOptions {
                max_width: options.max_width,
                sound,
                sound_track: 0,
                hardware: options.hardware,
                keep_hdr: options.keep_hdr,
            },
            pieces,
        )?;
        let facts = decoder.facts();
        Self::open_over(Box::new(decoder), facts, sound, finish)
    }
}
