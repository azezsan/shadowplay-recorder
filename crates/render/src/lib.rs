//! The render area: the renderer, which draws every frame the app shows
//! from a video and every frame it exports, on the graphics card.
//!
//! - [`Renderer`] is the graphics card, found once and shared.
//! - A [`Canvas`] draws one decoded picture into a frame of any [`Size`]:
//!   scaled to fit, with black where the shapes differ, and brought down
//!   to normal brightness if the picture kept its HDR signal. The player
//!   passes each of its pictures through one.
//! - An [`EditCanvas`] draws a picture of an edit as the edit shows it: a
//!   zoomed part shows its area, what is under a blur's box is hidden,
//!   and each picture is in the colours the edit has there, and a cut
//!   with a transition is mixed from the parts on its two sides. The
//!   editor's preview passes each of its player's pictures through one,
//!   with the edit shared as a
//!   [`ShownEdit`] so that a change shows at once.
//! - [`EditFrames`] draws the frame of an edit at a time, at a size: what
//!   an export encodes. It decodes the edit's parts and draws each
//!   picture with an [`EditCanvas`], as the preview does.
//! - [`export`] writes an edit to a file beside its source: copied when
//!   the edit only trims on key frames, and otherwise every frame drawn
//!   by [`EditFrames`] and encoded. [`export_with`] writes it as an
//!   export's options say.
//! - An edit's texts are set in the renderer's own fonts and laid over
//!   the frame (`text.rs`).
//! - A [`PictureCanvas`] draws a screenshot's edit: cropped, with its
//!   marks filled in on the processor (`marks.rs`) and laid over it, and
//!   its texts, blurs and colours drawn as a video's are.
//!
//! There is one way to draw and it always draws off screen: a frame comes
//! back as BGRA bytes in memory, which is all the window can show and what
//! the encoder takes. The preview and the export differ only in the size
//! they ask for (`docs/adr/0003-one-renderer-for-preview-and-export.md`).
//!
//! What the project relies on from wgpu is in `docs/apis/wgpu.md`.

// Blur (#69).
mod blur;
mod canvas;
mod edit_canvas;
mod edit_frames;
mod export;
// Speed, reverse and hold (#64).
mod pieces;
mod renderer;
// Transitions (#71).
mod transition;
// Text over the video (#65).
mod text;
// A screenshot's edit (#72).
mod marks;
mod picture_canvas;

use std::fmt;

pub use canvas::Canvas;
pub use edit_canvas::{EditCanvas, ShownEdit};
pub use edit_frames::EditFrames;
pub use export::{Exported, export};
// Export options (#63).
pub use export::{export_with, is_copyable, source_of};
// Sound and joined videos (#70).
pub use export::sound_plan;
pub use renderer::Renderer;
// Speed, reverse and hold (#64).
pub use pieces::{piece, pieces, video_pieces};
// A screenshot's edit (#72).
pub use picture_canvas::PictureCanvas;

/// Why a frame could not be drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub(crate) fn new(what: &str, cause: impl fmt::Display) -> Self {
        Self(format!("{what}: {cause}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<recorder_media::Error> for Error {
    fn from(error: recorder_media::Error) -> Self {
        Self(error.to_string())
    }
}

/// The size of a frame or a picture, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// The size of a decoded picture.
    pub fn of(picture: &recorder_media::Picture) -> Self {
        Self::new(picture.width, picture.height)
    }

    /// This size made to fit inside `room`, keeping its shape. It is never
    /// made larger: a size that already fits is returned as it is.
    pub fn within(self, room: Size) -> Size {
        if self.width <= room.width && self.height <= room.height {
            return self;
        }
        let (width, height) = self.fitted(room);
        Size::new(width.max(1), height.max(1))
    }

    /// The largest size of this shape that fits in `room`.
    pub(crate) fn fitted(self, room: Size) -> (u32, u32) {
        let (w, h) = (u64::from(self.width.max(1)), u64::from(self.height.max(1)));
        let (rw, rh) = (u64::from(room.width), u64::from(room.height));
        // Limited by the room's width when the shape is the wider one.
        if w * rh >= h * rw {
            (room.width, ((h * rw + w / 2) / w) as u32)
        } else {
            (((w * rh + h / 2) / h) as u32, room.height)
        }
    }
}
