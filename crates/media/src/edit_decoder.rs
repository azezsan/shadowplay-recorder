//! An edit decoded as one video (#70): the pictures of its parts, from
//! one video file or several, and its sound as an [`EditSound`] mixes it.
//!
//! This is what an edit's preview plays ([`Player::open_edit`]), and
//! what an export's frames are drawn from. A video's pieces are those of one
//! video that play one after another (#64); each is a [`PacedDecoder`]'s,
//! and the videos follow each other. The sound is the same mix an export
//! writes, so what is heard in the preview is what the file will hold.
//! Every time is a time in the edit.

use std::path::PathBuf;
use std::time::Duration;

use crate::{
    DecodeOptions, Decoded, Decoding, EditSound, Error, Facts, PacedDecoder, PictureFinish, Piece,
    Player, PlayerOptions, Sound, SoundFormat, SoundPlan,
};

/// A video file and the pieces of it that play one after another.
pub type VideoPieces = (PathBuf, Vec<Piece>);

/// How far the sound is given ahead of the pictures. A player wants both
/// a little ahead of what it shows.
const SOUND_LEADS: Duration = Duration::from_millis(100);

/// The parts of an edit decoded one after another, with its mixed sound.
pub struct EditDecoder {
    pictures: Videos,
    sound: Option<EditSound>,
    /// When the last picture given starts, and the end of the last sound.
    pictures_at: Duration,
    sound_at: Duration,
    pictures_ended: bool,
    sound_ended: bool,
}

impl EditDecoder {
    /// Opens `videos` to decode in the order given, with the sound `plan`
    /// describes in `format`. Without a format there is no sound.
    /// `options.sound` is not used.
    pub fn open(
        videos: Vec<VideoPieces>,
        plan: SoundPlan,
        options: DecodeOptions,
        format: Option<SoundFormat>,
    ) -> Result<Self, Error> {
        let options = DecodeOptions {
            sound: None,
            ..options
        };
        let sound = match format {
            Some(format) => Some(EditSound::open(plan, format, 0)?),
            None => None,
        };
        Ok(Self {
            pictures: Videos::open(videos, options)?,
            sound_ended: sound.is_none(),
            sound,
            pictures_at: Duration::ZERO,
            sound_at: Duration::ZERO,
            pictures_ended: false,
        })
    }

    /// The first file's facts, with the length of the edit in place of
    /// the file's.
    pub fn facts(&self) -> Facts {
        self.pictures.facts()
    }

    /// The next picture or stretch of sound of the edit, or `None` at its
    /// end.
    // Not an `Iterator`: it can fail, and it starts again after a seek.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Decoded>, Error> {
        loop {
            let sound_due = !self.sound_ended
                && (self.pictures_ended || self.sound_at <= self.pictures_at + SOUND_LEADS);
            if sound_due && let Some(sound) = &mut self.sound {
                match sound.next()? {
                    Some(block) => {
                        self.sound_at = block.at + block_length(sound, &block.mix);
                        return Ok(Some(Decoded::Sound(Sound {
                            at: block.at,
                            samples: block.mix,
                        })));
                    }
                    None => self.sound_ended = true,
                }
                continue;
            }
            if self.pictures_ended {
                return Ok(None);
            }
            match self.pictures.next()? {
                Some(Decoded::Picture(picture)) => {
                    self.pictures_at = picture.starts;
                    return Ok(Some(Decoded::Picture(picture)));
                }
                Some(Decoded::Sound(_)) => {}
                None => self.pictures_ended = true,
            }
        }
    }

    /// Continues from `to`, a time in the edit.
    pub fn seek(&mut self, to: Duration) -> Result<(), Error> {
        self.pictures.seek(to)?;
        self.pictures_ended = false;
        self.pictures_at = to;
        self.sound_at = to;
        if let Some(sound) = &mut self.sound {
            sound.seek(to)?;
            self.sound_ended = false;
        }
        Ok(())
    }

    /// The graphics-card decoder that made the last picture, if one did.
    pub fn accelerator(&self) -> Option<&'static str> {
        self.pictures.accelerator()
    }
}

/// The pictures of the videos, one after another.
struct Videos {
    videos: Vec<VideoPieces>,
    options: DecodeOptions,
    /// When each video starts in the edit, and after the last its end.
    starts: Vec<Duration>,
    facts: Facts,
    /// The video being decoded and its decoder.
    open: Option<(usize, PacedDecoder)>,
    /// After a seek: where it asked to be. No picture is shown before.
    from: Duration,
}

impl Videos {
    fn open(videos: Vec<VideoPieces>, options: DecodeOptions) -> Result<Self, Error> {
        let mut starts = vec![Duration::ZERO];
        for (_, pieces) in &videos {
            let length: Duration = pieces.iter().map(|piece| piece.length).sum();
            starts.push(starts[starts.len() - 1] + length);
        }
        let Some((file, pieces)) = videos.first() else {
            return Err(Error::new(
                "could not decode the video",
                "no part of it is kept",
            ));
        };
        let first = PacedDecoder::open(file, options, pieces.clone())?;
        let facts = Facts {
            length: starts[videos.len()],
            ..first.facts()
        };
        Ok(Self {
            videos,
            options,
            starts,
            facts,
            open: Some((0, first)),
            from: Duration::ZERO,
        })
    }

    fn facts(&self) -> Facts {
        self.facts.clone()
    }

    fn next(&mut self) -> Result<Option<Decoded>, Error> {
        loop {
            let Some((place, decoder)) = &mut self.open else {
                return Ok(None);
            };
            let place = *place;
            match decoder.next()? {
                Some(Decoded::Picture(mut picture)) => {
                    let begins = self.starts[place];
                    picture.starts += begins;
                    picture.at = (picture.at + begins).max(self.from);
                    return Ok(Some(Decoded::Picture(picture)));
                }
                Some(Decoded::Sound(_)) => {}
                None => self.open_video(place + 1, Duration::ZERO)?,
            }
        }
    }

    /// Goes on with the video at `place`, from `into` it.
    fn open_video(&mut self, place: usize, into: Duration) -> Result<(), Error> {
        let Some((file, pieces)) = self.videos.get(place) else {
            self.open = None;
            return Ok(());
        };
        let mut decoder = match self.open.take() {
            Some((open, decoder)) if open == place => decoder,
            _ => PacedDecoder::open(file, self.options, pieces.clone())?,
        };
        decoder.seek(into)?;
        self.open = Some((place, decoder));
        Ok(())
    }

    fn seek(&mut self, to: Duration) -> Result<(), Error> {
        let to = to.min(self.facts.length);
        let place = (self.starts[..self.videos.len()].iter())
            .rposition(|start| *start <= to)
            .unwrap_or(0);
        self.from = to;
        self.open_video(place, to - self.starts[place])
    }

    fn accelerator(&self) -> Option<&'static str> {
        self.open
            .as_ref()
            .and_then(|(_, decoder)| decoder.accelerator())
    }
}

/// How long the samples of a block of `sound` last.
fn block_length(sound: &EditSound, samples: &[f32]) -> Duration {
    let format = sound.format();
    let frames = samples.len() / usize::from(format.channels).max(1);
    Duration::from_secs_f64(frames as f64 / f64::from(format.sample_rate))
}

impl Decoding for EditDecoder {
    fn next(&mut self) -> Result<Option<Decoded>, Error> {
        EditDecoder::next(self)
    }

    fn seek(&mut self, to: Duration) -> Result<(), Error> {
        EditDecoder::seek(self, to)
    }

    fn accelerator(&self) -> Option<&'static str> {
        EditDecoder::accelerator(self)
    }
}

impl Player {
    /// Opens an edit to play as one video, paused on its first picture:
    /// `videos` are its pictures and `plan` its sound, mixed as an export mixes it. Every time the
    /// player takes or gives is a time in the edit. Each picture passes
    /// through `finish`, as in [`open_through`](Self::open_through).
    pub fn open_edit(
        videos: Vec<VideoPieces>,
        plan: SoundPlan,
        options: PlayerOptions,
        finish: PictureFinish,
    ) -> Result<Self, Error> {
        // Sound is the clock only when there is sound to hear.
        let heard = plan.has_sound()?;
        let sound = options.sound.filter(|_| heard);
        let decoder = EditDecoder::open(
            videos,
            plan,
            DecodeOptions {
                max_width: options.max_width,
                sound: None,
                sound_track: 0,
                hardware: options.hardware,
                keep_hdr: options.keep_hdr,
            },
            sound,
        )?;
        let facts = decoder.facts();
        Self::open_over(Box::new(decoder), facts, sound, finish)
    }
}
