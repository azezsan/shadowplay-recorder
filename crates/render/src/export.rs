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
    EncodeSettings, EncodedSound, FileEncoder, Finished, Media, PacedSound, SoundFormat,
    copy_parts,
};

use crate::{EditFrames, Error, Renderer, Size};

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
struct Encoding {
    frames: EditFrames,
    size: Size,
    /// How long a frame of the export stays up, and how many it has.
    frame_time: Duration,
    frame_count: u64,
    frames_written: u64,
    /// `None` for a source without sound.
    sound: Option<PacedSound>,
    encoder: FileEncoder,
}

impl Encoding {
    fn start(
        renderer: &Renderer,
        edit: &Edit,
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
        let sound = match formats.is_empty() {
            true => None,
            false => {
                let reader = media.sound_reader(&formats)?;
                Some(PacedSound::new(reader, &formats, &crate::pieces(edit)))
            }
        };
        Ok(Self {
            frames,
            size,
            frame_time,
            frame_count: (frame_count as u64).max(1),
            frames_written: 0,
            sound,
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
        // the two side by side in time. The sound comes paced as the
        // edit's parts play (#64): every track unbroken and as long as
        // the edit, whatever the source's tracks hold.
        if let Some(mut sound) = self.sound.take() {
            while let Some((track, heard)) = sound.next()? {
                if !self.frames_until(heard.at, progress, cancel)? {
                    return Ok(false);
                }
                self.encoder.write_sound(track, &heard.samples)?;
            }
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
}
