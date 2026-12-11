//! The export: an edit written to a video file beside its source.
//!
//! [`export`] is the whole of it. The core says how (`edit::export::plan`):
//! an edit that only trims on key frames is copied by the media crate with
//! nothing decoded; any other is drawn frame by frame by [`EditFrames`],
//! the same code the preview is drawn with, and encoded as H.264 with AAC.
//! Either way the file holds every sound track of the source, cut as the
//! picture is: the full mix and each track beside it.
//!
//! The file is written under a temporary name and given its own only once
//! it is whole. A cancelled or failed export leaves nothing behind.
//!
//! What the file is and where it goes is the export's options (#63,
//! `recorder_core::edit::export_options`): [`export_with`] takes them, and
//! [`export`] is the export nobody chose anything for. Options that ask
//! for more than the source is (another format, a smaller picture, fewer
//! frames, a size to fit) make the export an encode; a GIF is written by
//! the media crate's `GifEncoder`. An export made to fit a size is
//! measured when it is written and made once more, stricter, if it came
//! out too big.
//!
//! The work runs below normal priority, so that a game stays smooth
//! (`recorder_core::platform::BelowNormal`).
//!
//! What a later ticket adds here: sound that an edit changes (levels,
//! added sounds) is mixed where `Encoding::run` passes the source's
//! tracks through.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use recorder_core::edit::export::{self as rules, Plan};
use recorder_core::edit::export_options::{self as options, Format, Options, Recipe, Work};
use recorder_core::edit::{self, Edit};
use recorder_core::platform::BelowNormal;
use recorder_media::{
    EncodeSettings, EncodedSound, FileEncoder, Finished, FrameRate, GifEncoder, Media,
    PictureCodec, SoundFormat, SoundReader, copy_parts, encoders,
};

use crate::{EditFrames, Error, Renderer, Size};

/// How far a sound track may be from where it belongs before it is put
/// right with silence or by dropping samples: rounding is less.
const SOUND_SLACK: Duration = Duration::from_millis(5);

/// How an export ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exported {
    /// The file was written whole.
    Whole {
        file: PathBuf,
        /// Whether it was copied without re-encoding.
        copied: bool,
    },
    /// It was cancelled, and nothing was left behind.
    Cancelled,
}

/// Writes `edit` to a file beside its source, named after it with
/// " (edited)", as the source is. `progress` is told how far along the
/// export is, from 0 to 1, and `cancel` is asked many times a second
/// whether to give up.
///
/// This blocks until the export is done: call it off the main thread.
pub fn export(
    renderer: &Renderer,
    edit: &Edit,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Exported, Error> {
    let media = recorder_media::open(&edit.source)?;
    let mut options = Options::of(&edit.source, &source_of(&media)?);
    // Whatever the source is stored as, when nothing was chosen: an edit
    // that only trims is copied.
    options.format = source_of(&media)?.format.unwrap_or(options.format);
    export_with(renderer, edit, &options, progress, cancel)
}

/// What the export's options need to know of a video.
pub fn source_of(media: &Media) -> Result<options::Source, Error> {
    let facts = media.facts();
    let picture = facts
        .picture
        .as_ref()
        .ok_or_else(|| Error::new("could not export the video", "it has no picture"))?;
    Ok(options::Source {
        width: picture.width,
        height: picture.height,
        frames_per_second: Some(picture.frame_rate.per_second())
            .filter(|rate| *rate > 0.)
            .unwrap_or(30.),
        bytes: std::fs::metadata(media.path()).map_or(0, |file| file.len()),
        length: facts.length.as_secs_f64(),
        format: match picture.codec {
            recorder_media::Codec::H264 => Some(Format::H264),
            recorder_media::Codec::Hevc => Some(Format::Hevc),
            recorder_media::Codec::Av1 => Some(Format::Av1),
            _ => None,
        },
        sound_tracks: facts.sound_tracks.len(),
    })
}

/// Whether `edit` only trims its source on key frames, so that an export
/// that asks for nothing more than the source is can be a copy. Reads the
/// source's index, not its pictures.
pub fn is_copyable(edit: &Edit) -> bool {
    recorder_media::open(&edit.source).is_ok_and(|media| plan(edit, &media) == Plan::Copy)
}

/// Writes `edit` to the file `options` name, as what they say. `progress`
/// and `cancel` are as for [`export`], and so is the blocking.
///
/// The work runs below normal priority until this returns.
pub fn export_with(
    renderer: &Renderer,
    edit: &Edit,
    options: &Options,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Exported, Error> {
    let mut priority = BelowNormal::begin();
    let media = recorder_media::open(&edit.source)?;
    let source = source_of(&media)?;
    let edit = &options::trimmed(edit, options);
    let copyable = plan(edit, &media) == Plan::Copy;
    // Vertical 9:16 (#67): planned at the frame's size.
    let (options, source) = &edit.exported_as(options, &source);
    let recipe = options::recipe(options, source, edit.length(), copyable);

    let failed = |e| Error::new("could not write the export", e);
    std::fs::create_dir_all(&options.folder).map_err(failed)?;
    let temporary = options.temporary();
    let job = Job {
        renderer,
        edit,
        media: &media,
        file: &temporary,
    };
    let written = job.write(options, source, recipe, &mut priority, progress, cancel);
    let copied = match written {
        Ok(Some(copied)) => copied,
        Ok(None) => {
            let _ = std::fs::remove_file(&temporary);
            return Ok(Exported::Cancelled);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(e);
        }
    };
    match options.keep(&temporary) {
        Ok(file) => Ok(Exported::Whole { file, copied }),
        Err(e) => {
            let _ = std::fs::remove_file(&temporary);
            Err(Error::new("could not name the export", e))
        }
    }
}

/// One export: what is written, from what, to which file.
struct Job<'a> {
    renderer: &'a Renderer,
    edit: &'a Edit,
    media: &'a Media,
    file: &'a Path,
}

impl Job<'_> {
    /// Writes the export. Returns whether it was copied, or `None` if it
    /// was cancelled.
    fn write(
        &self,
        options: &Options,
        source: &options::Source,
        recipe: Recipe,
        priority: &mut BelowNormal,
        progress: &mut dyn FnMut(f32),
        cancel: &dyn Fn() -> bool,
    ) -> Result<Option<bool>, Error> {
        let mut encode = match recipe.work {
            Work::Encode(encode) => encode,
            Work::Copy => {
                let footage = self.edit.footage();
                match copy_parts(&self.edit.source, self.file, &footage, progress, cancel) {
                    Ok(Finished::Whole) => return Ok(Some(true)),
                    Ok(Finished::Stopped) => return Ok(None),
                    // A source an MP4 cannot hold as it is, for one.
                    Err(e) => {
                        log::info!("the export is encoded, because it could not be copied: {e}");
                    }
                }
                match options::recipe(options, source, self.edit.length(), false).work {
                    Work::Encode(encode) => encode,
                    Work::Copy => return Err(Error::new("could not export", "nothing to encode")),
                }
            }
        };
        // An export that must fit a size is measured, and made once more
        // if the encoder missed its bitrate.
        for second_try in [false, true] {
            if !self.encode(&encode, priority, progress, cancel)? {
                return Ok(None);
            }
            let (Some(size), Some(bits)) = (options.size, encode.picture_bits) else {
                break;
            };
            let made = std::fs::metadata(self.file).map_or(0, |file| file.len());
            let Some(fewer) = options::stricter(bits, size, made) else {
                break;
            };
            if second_try {
                return Err(Error::new(
                    "could not export",
                    format!(
                        "the video does not fit in {}: a shorter part or a smaller picture would",
                        options::size_text(size)
                    ),
                ));
            }
            log::info!("the export came out at {made} bytes: once more, with fewer bits");
            encode.picture_bits = Some(fewer.max(1));
        }
        Ok(Some(false))
    }

    /// Draws and encodes the export with the first encoder that works:
    /// one that fails, when it is opened or later, gives way to the next.
    /// Returns `false` if the export was cancelled.
    fn encode(
        &self,
        encode: &options::Encode,
        priority: &mut BelowNormal,
        progress: &mut dyn FnMut(f32),
        cancel: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        let mut left = match encode.format {
            Format::H264 => encoders::order(PictureCodec::H264),
            Format::Hevc => encoders::order(PictureCodec::Hevc),
            Format::Av1 => encoders::order(PictureCodec::Av1),
            Format::Gif => Vec::new(),
        };
        loop {
            let encoding = Encoding::start(self, encode, left.clone())?;
            // The decoders and the encoder have their threads now.
            priority.lower_new_threads();
            let name = encoding.writer.name();
            match encoding.run(progress, cancel) {
                Ok(finished) => return Ok(finished),
                Err(Failure::Encoder(e)) => {
                    let place = left.iter().position(|encoder| *encoder == name);
                    let rest = place.map_or(Vec::new(), |place| left.split_off(place + 1));
                    if rest.is_empty() {
                        return Err(e);
                    }
                    log::warn!("the encoder {name} failed, the next one is tried: {e}");
                    left = rest;
                }
                Err(Failure::Other(e)) => return Err(e),
            }
        }
    }
}

/// Why an encode stopped: the encoder's failure is worth another encoder,
/// anything else is not.
enum Failure {
    Encoder(Error),
    Other(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

impl From<recorder_media::Error> for Failure {
    fn from(error: recorder_media::Error) -> Self {
        Self::Other(error.into())
    }
}

/// The encoder's own failure.
fn by_the_encoder(error: recorder_media::Error) -> Failure {
    Failure::Encoder(error.into())
}

/// What the frames are written with.
enum Writer {
    Video(FileEncoder),
    Gif(GifEncoder),
}

impl Writer {
    fn name(&self) -> &'static str {
        match self {
            Self::Video(encoder) => encoder.name(),
            Self::Gif(_) => "gif",
        }
    }

    fn write_frame(&mut self, bgra: &[u8]) -> Result<(), Failure> {
        match self {
            Self::Video(encoder) => encoder.write_frame(bgra),
            Self::Gif(encoder) => encoder.write_frame(bgra),
        }
        .map_err(by_the_encoder)
    }

    fn write_sound(&mut self, track: usize, samples: &[f32]) -> Result<(), Failure> {
        match self {
            Self::Video(encoder) => encoder.write_sound(track, samples).map_err(by_the_encoder),
            Self::Gif(_) => Ok(()),
        }
    }

    fn sound_written(&self, track: usize) -> u64 {
        match self {
            Self::Video(encoder) => encoder.sound_written(track),
            Self::Gif(_) => 0,
        }
    }

    fn finish(self) -> Result<(), Failure> {
        match self {
            Self::Video(encoder) => encoder.finish(),
            Self::Gif(encoder) => encoder.finish(),
        }
        .map_err(by_the_encoder)
    }
}

/// How `edit` is written: copied when its parts sit on its source's key
/// frames.
fn plan(edit: &Edit, media: &Media) -> Plan {
    let key_frames = media.key_frames().ok().map(RefCell::new);
    rules::plan(edit, media.facts().length.as_secs_f64(), |time| {
        let key_frame = key_frames.as_ref()?.borrow_mut().before(edit::time(time))?;
        Some(key_frame.as_secs_f64())
    })
}

/// How many of its pictures a GIF's palette is made from, spread over
/// the edit.
const PALETTE_SAMPLES: u32 = 8;

/// An export being drawn and encoded.
struct Encoding<'a> {
    edit: &'a Edit,
    frames: EditFrames,
    size: Size,
    /// How long a frame of the export stays up, and how many it has.
    frame_time: Duration,
    frame_count: u64,
    frames_written: u64,
    /// `None` for an export without sound.
    sound: Option<SoundReader>,
    /// The format each of the source's tracks is read in.
    formats: Vec<SoundFormat>,
    /// How many of them the export carries, from the first.
    carried: usize,
    writer: Writer,
}

impl<'a> Encoding<'a> {
    /// Opens the edit's frames and the file, with the first of
    /// `encoders` that opens.
    fn start(
        job: &Job<'a>,
        encode: &options::Encode,
        encoders: Vec<&'static str>,
    ) -> Result<Self, Error> {
        let media = job.media;
        let mut frames = EditFrames::open(job.renderer, job.edit, u32::MAX)?;
        let size = Size::new(encode.width.max(1), encode.height.max(1));
        let frame_rate = match encode.frame_rate {
            Some(rate) => FrameRate::new(rate, 1),
            None => frames.frame_rate(),
        };
        let frame_time = Some(frame_rate.frame_time())
            .filter(|time| !time.is_zero())
            .unwrap_or(Duration::from_nanos(1_000_000_000 / 30));
        let frame_count = (frames.length().as_secs_f64() / frame_time.as_secs_f64()).round();
        let sound: Vec<EncodedSound> = media
            .facts()
            .sound_tracks
            .iter()
            .map(EncodedSound::of)
            .collect();
        let formats: Vec<SoundFormat> = sound.iter().map(|track| track.format).collect();
        let (carried, sound_bits) = match encode.sound {
            options::Sound::EveryTrack => (sound.len(), None),
            options::Sound::Mix(bits) => (sound.len().min(1), Some(bits)),
            options::Sound::Silent => (0, None),
        };
        let writer = if encode.format == Format::Gif {
            let mut samples = Vec::new();
            for sample in 0..PALETTE_SAMPLES {
                let at = frames
                    .length()
                    .mul_f64((f64::from(sample) + 0.5) / f64::from(PALETTE_SAMPLES));
                samples.push(frames.frame(at, size)?.bgra);
            }
            let samples: Vec<&[u8]> = samples.iter().map(Vec::as_slice).collect();
            Writer::Gif(GifEncoder::create(
                job.file,
                size.width,
                size.height,
                frame_rate,
                &samples,
            )?)
        } else {
            let settings = EncodeSettings {
                sound: sound.into_iter().take(carried).collect(),
                encoders,
                picture_bits: encode.picture_bits,
                sound_bits,
                ..EncodeSettings::new(size.width, size.height, frame_rate)
            };
            Writer::Video(FileEncoder::create(job.file, &settings)?)
        };
        log::info!("exporting with the encoder {}", writer.name());
        Ok(Self {
            edit: job.edit,
            frames,
            size,
            frame_time,
            frame_count: (frame_count as u64).max(1),
            frames_written: 0,
            sound: (carried > 0)
                .then(|| media.sound_reader(&formats))
                .transpose()?,
            formats,
            carried,
            writer,
        })
    }

    /// Writes the whole export. Returns whether it ran to its end: `false`
    /// is cancelled.
    fn run(
        mut self,
        progress: &mut dyn FnMut(f32),
        cancel: &dyn Fn() -> bool,
    ) -> Result<bool, Failure> {
        // Sound leads and the frames follow it, so that the file holds
        // the two side by side in time.
        let mut before = Duration::ZERO;
        for part in self.edit.footage() {
            let Some(mut sound) = self.sound.take() else {
                break;
            };
            sound.seek(part.start)?;
            // A track the export does not carry is done before it starts.
            let mut done: Vec<bool> = (0..self.formats.len())
                .map(|track| track >= self.carried)
                .collect();
            while let Some((track, mut heard)) = sound.next()? {
                if heard.at >= part.end {
                    done[track] = true;
                    if done.iter().all(|done| *done) {
                        break;
                    }
                }
                if done[track] {
                    continue;
                }
                let format = self.formats[track];
                let channels = usize::from(format.channels).max(1);
                let frames = |time: Duration| {
                    (time.as_secs_f64() * f64::from(format.sample_rate)).round() as u64
                };
                // What plays past the cut is cut off.
                let room = frames(part.end.saturating_sub(heard.at)) as usize;
                heard.samples.truncate(room * channels);
                let at = before + heard.at.saturating_sub(part.start);
                if !self.frames_until(at, progress, cancel)? {
                    return Ok(false);
                }
                // A hole in the track is silence, and sound that comes
                // early is cut, so every track stays where it belongs.
                let (belongs, written) = (frames(at), self.writer.sound_written(track));
                let slack = frames(SOUND_SLACK);
                if belongs > written + slack {
                    self.silence(track, belongs - written)?;
                } else if written > belongs + slack {
                    let early = ((written - belongs) as usize * channels).min(heard.samples.len());
                    heard.samples.drain(..early);
                }
                self.writer.write_sound(track, &heard.samples)?;
            }
            before += part.end - part.start;
            // A track that ends before the part does is silent to its end.
            for track in 0..self.carried {
                let rate = f64::from(self.formats[track].sample_rate);
                let belongs = (before.as_secs_f64() * rate).round() as u64;
                let written = self.writer.sound_written(track);
                if belongs > written {
                    self.silence(track, belongs - written)?;
                }
            }
            self.sound = Some(sound);
        }
        if !self.frames_until(self.frames.length(), progress, cancel)? {
            return Ok(false);
        }
        self.writer.finish()?;
        progress(1.0);
        Ok(true)
    }

    /// Draws and encodes the frames that start at or before `until`.
    /// Returns `false` if the export was cancelled meanwhile.
    fn frames_until(
        &mut self,
        until: Duration,
        progress: &mut dyn FnMut(f32),
        cancel: &dyn Fn() -> bool,
    ) -> Result<bool, Failure> {
        while self.frames_written < self.frame_count
            && self.frame_time.mul_f64(self.frames_written as f64) <= until
        {
            if cancel() {
                return Ok(false);
            }
            // The frame on show half-way through its stay: a time on the
            // line between two pictures could round to either.
            let at = self.frame_time.mul_f64(self.frames_written as f64 + 0.5);
            let frame = self.frames.frame(at, self.size)?;
            self.writer.write_frame(&frame.bgra)?;
            self.frames_written += 1;
            // The last step is the file being completed.
            progress(self.frames_written as f32 / (self.frame_count + 1) as f32);
        }
        Ok(true)
    }

    fn silence(&mut self, track: usize, frames: u64) -> Result<(), Failure> {
        let channels = usize::from(self.formats[track].channels).max(1);
        self.writer
            .write_sound(track, &vec![0.0; frames as usize * channels])
    }
}
