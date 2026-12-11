//! The render area: the renderer, which draws every frame the app shows
//! from a video and every frame it exports, on the graphics card.
//!
//! - [`Renderer`] is the graphics card, found once and shared.
//! - A [`Canvas`] draws one decoded picture into a frame of any [`Size`]:
//!   scaled to fit, with black where the shapes differ, and brought down
//!   to normal brightness if the picture kept its HDR signal. The player
//!   passes each of its pictures through one.
//! - [`EditFrames`] draws the frame of an edit at a time, at a size: what
//!   the editor's preview shows and what an export encodes. For now an
//!   edit is parts of one video with texts over them, so its frame is
//!   that video's picture with the texts on show laid over it
//!   ([`Canvas::draw_edit`], which the preview calls too).
//! - [`export`] writes an edit to a file beside its source: copied when
//!   the edit only trims on key frames, and otherwise every frame drawn
//!   by [`EditFrames`] and encoded.
//!
//! There is one way to draw and it always draws off screen: a frame comes
//! back as BGRA bytes in memory, which is all the window can show and what
//! the encoder takes. The preview and the export differ only in the size
//! they ask for (`docs/adr/0003-one-renderer-for-preview-and-export.md`).
//!
//! What the project relies on from wgpu is in `docs/apis/wgpu.md`.

mod canvas;
mod edit_frames;
mod export;
mod renderer;
// Text over the video (#65).
mod text;

use std::fmt;

pub use canvas::Canvas;
pub use edit_frames::EditFrames;
pub use export::{Exported, export};
pub use renderer::Renderer;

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
