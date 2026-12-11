//! The frames of an edit: what the preview shows and what an export
//! encodes, from the same call.
//!
//! This is the one place that turns what an edit holds into a frame. Its
//! parts come from the media crate as one unbroken video, each at its
//! speed (`recorder_media::PacedDecoder`), and each picture is drawn by an
//! [`EditCanvas`], which is where an edit that holds more than parts (a
//! zoom, text, a look) is drawn, for the preview's player as well.

use std::time::Duration;

use recorder_core::edit;
use recorder_core::edit::Edit;
use recorder_media::{DecodeOptions, Decoded, EditDecoder, FrameRate, Picture, SoundPlan};

use crate::{EditCanvas, Error, Renderer, ShownEdit, Size};

/// How far ahead of the picture in hand a frame is reached by decoding on
/// rather than by seeking. Decoding on is what an export and a playing
/// preview do; a seek is for a jump.
const DECODE_ON: Duration = Duration::from_secs(1);

/// An edit opened for drawing. Ask it for the frame at any time, in any
/// order; frames asked for in order are decoded in one pass.
pub struct EditFrames {
    canvas: EditCanvas,
    decoder: EditDecoder,
    size: Size,
    length: Duration,
    frame_rate: FrameRate,
    frame_time: Duration,
    /// The picture on show at the time last asked for, and the one after
    /// it. Both as decoded: not yet drawn.
    shown: Option<Picture>,
    after: Option<Picture>,
}

impl EditFrames {
    /// Opens `edit`'s video for drawing. Its pictures are decoded no wider
    /// than `widest`: the widest frame that will be asked for, which is
    /// `u32::MAX` for an export at the video's own size and
    /// [`recorder_media::MAX_PICTURE_WIDTH`] for a preview.
    pub fn open(renderer: &Renderer, edit: &Edit, widest: u32) -> Result<Self, Error> {
        let media = recorder_media::open(&edit.source)?;
        let facts = media.facts();
        let picture = facts
            .picture
            .as_ref()
            .ok_or_else(|| Error::new("could not draw the edit", "its video has no picture"))?;
        let options = DecodeOptions {
            max_width: widest,
            keep_hdr: true,
            ..DecodeOptions::default()
        };
        // The parts as one video, each at its own speed and in its own
        // direction (#64), from every video the edit holds (#70): every
        // time from here on is a time in the edit.
        let decoder =
            EditDecoder::open(crate::video_pieces(edit), SoundPlan::none(), options, None)?;
        Ok(Self {
            canvas: EditCanvas::new(renderer, ShownEdit::new(edit.clone())),
            decoder,
            // Vertical 9:16 (#67): the frame's size, not the picture's.
            size: {
                let (width, height) = edit.frame_size(picture.width, picture.height);
                Size::new(width, height)
            },
            length: edit::time(edit.length()),
            frame_rate: picture.frame_rate,
            frame_time: picture.frame_rate.frame_time(),
            shown: None,
            after: None,
        })
    }

    /// The size of the edit's own frame: its picture's, or a vertical
    /// frame's (#67). The size an export has unless another is asked for.
    pub fn size(&self) -> Size {
        self.size
    }

    /// How long the edit runs.
    pub fn length(&self) -> Duration {
        self.length
    }

    /// How many frames a second the edit's video has.
    pub fn frame_rate(&self) -> FrameRate {
        self.frame_rate
    }

    /// The frame on show at `at`, a time in the edit, drawn at `size`. A
    /// time past the end gives the last frame. The frame's `starts` is the
    /// time in the edit at which it first shows.
    pub fn frame(&mut self, at: Duration, size: Size) -> Result<Picture, Error> {
        let at = at.min(self.length.saturating_sub(self.frame_time));
        self.bring(at)?;
        if self.shown.is_none() && !at.is_zero() {
            // A video whose length is wrong still has a first picture.
            self.bring(Duration::ZERO)?;
        }
        let picture = self
            .shown
            .as_ref()
            .ok_or_else(|| Error::new("could not draw the edit", "its video has no picture"))?;
        let mut frame = self.canvas.draw(picture, size)?;
        frame.at = at;
        Ok(frame)
    }

    /// Makes `shown` the picture on show at `at`.
    fn bring(&mut self, at: Duration) -> Result<(), Error> {
        // A picture that stays long, as a hold's does (#64), is near for
        // as long as the one after it is.
        let near = matches!(&self.shown, Some(shown) if shown.starts <= at
            && self.after.as_ref().is_none_or(|after| at < after.starts + DECODE_ON));
        if !near {
            self.decoder.seek(at)?;
            self.shown = self.next_picture()?;
            self.after = self.next_picture()?;
        }
        // On through the pictures that start at or before the time.
        while matches!(&self.after, Some(after) if after.starts <= at) {
            self.shown = self.after.take();
            self.after = self.next_picture()?;
        }
        Ok(())
    }

    fn next_picture(&mut self) -> Result<Option<Picture>, Error> {
        while let Some(decoded) = self.decoder.next()? {
            if let Decoded::Picture(picture) = decoded {
                return Ok(Some(picture));
            }
        }
        Ok(None)
    }
}
