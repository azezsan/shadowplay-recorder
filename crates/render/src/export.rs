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
//! What a later ticket adds here: export settings (a codec, a size, a
//! frame rate, a name and folder) become a parameter of [`export`] and
//! fields of `recorder_media::EncodeSettings`; sound that an edit changes
//! (levels, added sounds) is mixed where `Encoding::run` passes the
//! source's tracks through.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use recorder_core::edit::export::{self as rules, Plan};
use recorder_core::edit::{self, Edit};
use recorder_media::{
    EncodeSettings, EncodedSound, FileEncoder, Finished, Media, SoundFormat, SoundReader,
    copy_parts,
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
/// " (edited)". `progress` is told how far along the export is, from 0 to
/// 1, and `cancel` is asked many times a second whether to give up.
///
/// This blocks until the export is done: call it off the main thread.
pub fn export(
    renderer: &Renderer,
    edit: &Edit,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Exported, Error> {
    let media = recorder_media::open(&edit.source)?;
    let temporary = rules::temporary(&edit.source);
    let written = write(renderer, edit, &media, &temporary, progress, cancel);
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
    match rules::keep(&temporary, &edit.source) {
        Ok(file) => Ok(Exported::Whole { file, copied }),
        Err(e) => {
            let _ = std::fs::remove_file(&temporary);
            Err(Error::new("could not name the export", e))
        }
    }
}

/// Writes the export to `file`. Returns whether it was copied, or `None`
/// if it was cancelled.
fn write(
    renderer: &Renderer,
    edit: &Edit,
    media: &Media,
    file: &Path,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Option<bool>, Error> {
    if plan(edit, media) == Plan::Copy {
        match copy_parts(&edit.source, file, &edit.footage(), progress, cancel) {
            Ok(Finished::Whole) => return Ok(Some(true)),
            Ok(Finished::Stopped) => return Ok(None),
            // A source an MP4 cannot hold as it is, for one.
            Err(e) => log::info!("the export is encoded, because it could not be copied: {e}"),
        }
    }
    let encoded = Encoding::start(renderer, edit, media, file)?.run(progress, cancel)?;
    Ok(encoded.then_some(false))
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

/// An export being drawn and encoded.
struct Encoding<'a> {
    edit: &'a Edit,
    frames: EditFrames,
    size: Size,
    /// How long a frame of the export stays up, and how many it has.
    frame_time: Duration,
    frame_count: u64,
    frames_written: u64,
    /// `None` for a source without sound.
    sound: Option<SoundReader>,
    formats: Vec<SoundFormat>,
    encoder: FileEncoder,
}

impl<'a> Encoding<'a> {
    fn start(
        renderer: &Renderer,
        edit: &'a Edit,
        media: &Media,
        file: &Path,
    ) -> Result<Self, Error> {
        let frames = EditFrames::open(renderer, edit, u32::MAX)?;
        let size = frames.size();
        let sound: Vec<EncodedSound> = media
            .facts()
            .sound_tracks
            .iter()
            .map(EncodedSound::of)
            .collect();
        let formats: Vec<SoundFormat> = sound.iter().map(|track| track.format).collect();
        let settings = EncodeSettings {
            sound,
            ..EncodeSettings::new(size.width, size.height, frames.frame_rate())
        };
        let encoder = FileEncoder::create(file, &settings)?;
        log::info!("exporting with the encoder {}", encoder.name());
        let frame_time = Some(settings.frame_rate.frame_time())
            .filter(|time| !time.is_zero())
            .unwrap_or(Duration::from_nanos(1_000_000_000 / 30));
        let frame_count = (frames.length().as_secs_f64() / frame_time.as_secs_f64()).round();
        Ok(Self {
            edit,
            frames,
            size,
            frame_time,
            frame_count: (frame_count as u64).max(1),
            frames_written: 0,
            sound: (!formats.is_empty())
                .then(|| media.sound_reader(&formats))
                .transpose()?,
            formats,
            encoder,
        })
    }

    /// Writes the whole export. Returns whether it ran to its end: `false`
    /// is cancelled.
    fn run(
        mut self,
        progress: &mut dyn FnMut(f32),
        cancel: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        // Sound leads and the frames follow it, so that the file holds
        // the two side by side in time.
        let mut before = Duration::ZERO;
        for part in self.edit.footage() {
            let Some(mut sound) = self.sound.take() else {
                break;
            };
            sound.seek(part.start)?;
            let mut done = vec![false; self.formats.len()];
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
                let (belongs, written) = (frames(at), self.encoder.sound_written(track));
                let slack = frames(SOUND_SLACK);
                if belongs > written + slack {
                    self.silence(track, belongs - written)?;
                } else if written > belongs + slack {
                    let early = ((written - belongs) as usize * channels).min(heard.samples.len());
                    heard.samples.drain(..early);
                }
                self.encoder.write_sound(track, &heard.samples)?;
            }
            before += part.end - part.start;
            // A track that ends before the part does is silent to its end.
            for track in 0..self.formats.len() {
                let rate = f64::from(self.formats[track].sample_rate);
                let belongs = (before.as_secs_f64() * rate).round() as u64;
                let written = self.encoder.sound_written(track);
                if belongs > written {
                    self.silence(track, belongs - written)?;
                }
            }
            self.sound = Some(sound);
        }
        if !self.frames_until(self.frames.length(), progress, cancel)? {
            return Ok(false);
        }
        self.encoder.finish()?;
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
    ) -> Result<bool, Error> {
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
            self.encoder.write_frame(&frame.bgra)?;
            self.frames_written += 1;
            // The last step is the file being completed.
            progress(self.frames_written as f32 / (self.frame_count + 1) as f32);
        }
        Ok(true)
    }

    fn silence(&mut self, track: usize, frames: u64) -> Result<(), Error> {
        let channels = usize::from(self.formats[track].channels).max(1);
        self.encoder
            .write_sound(track, &vec![0.0; frames as usize * channels])?;
        Ok(())
    }
}
