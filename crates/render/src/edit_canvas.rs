//! Drawing a picture of an edit: the one place that turns what an edit
//! holds into what a frame shows.
//!
//! The export decodes its own pictures ([`EditFrames`](crate::EditFrames))
//! and the preview gets them from its player, but both hand each picture
//! to an [`EditCanvas`], so neither can draw an edit its own way. What an
//! edit holds beyond its parts is drawn here: a zoomed part shows its
//! area, eased in and out, what is under a blur's box is hidden, every
//! picture is drawn in the colours the edit has where it starts (#68),
//! the texts on show are laid over it (#65), a cut with a transition
//! is mixed from the parts on its two sides (`transition`), and a
//! vertical edit (#67) is cropped or drawn over a blurred copy of itself.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use recorder_core::edit::colours::Colours;
use recorder_core::edit::vertical::Framed;
use recorder_core::edit::{Area, Edit};
use recorder_media::Picture;

use crate::transition::Transitions;
use crate::{Canvas, Error, Renderer, Size};

/// The edit a canvas draws, shared with whoever changes it. The editor
/// keeps one, hands a clone to its preview and [`set`](Self::set)s it
/// after every change; an export's never changes.
#[derive(Clone)]
pub struct ShownEdit(Arc<Mutex<Edit>>);

impl ShownEdit {
    pub fn new(edit: Edit) -> Self {
        Self(Arc::new(Mutex::new(edit)))
    }

    /// Makes `edit` the one drawn from the next picture on. A picture
    /// already drawn stays as it is until it is drawn again.
    pub fn set(&self, edit: Edit) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = edit;
    }

    /// What a frame at the edit time `at` is made of, from a picture of
    /// `shape` (its width over its height), and the boxes blurred in it
    /// (#69).
    fn shown(&self, at: Duration, shape: f64) -> (Framed, Vec<Area>) {
        let edit = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let at = at.as_secs_f64();
        (edit.framed(at, shape), edit.blurs_at(at))
    }

    /// The size of the edit's frame for a picture of `width` by `height`
    /// (#67).
    fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        let edit = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        edit.frame_size(width, height)
    }

    // Colours (#68).
    /// The colours a picture that starts at the edit time `at` is drawn
    /// in.
    fn colours(&self, at: Duration) -> Colours {
        let edit = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        edit.colours_at(at.as_secs_f64())
    }
}

// Transitions (#71).
impl ShownEdit {
    /// Asks something of the edit as it is now.
    pub(crate) fn read<R>(&self, ask: impl FnOnce(&Edit) -> R) -> R {
        ask(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Draws the pictures of an edit into frames.
pub struct EditCanvas {
    canvas: Canvas,
    edit: ShownEdit,
    // Transitions (#71).
    transitions: Transitions,
}

impl EditCanvas {
    pub fn new(renderer: &Renderer, edit: ShownEdit) -> Self {
        Self {
            canvas: renderer.canvas(),
            edit,
            // Transitions (#71).
            transitions: Transitions::new(renderer),
        }
    }

    /// Draws `picture` as the edit shows it into a frame of `size`. The
    /// picture's `starts` must be the time in the edit at which it first
    /// shows, as the pictures of the edit's parts decoded as one video
    /// have it: that time is what places the picture in the edit.
    pub fn draw(&mut self, picture: &Picture, size: Size) -> Result<Picture, Error> {
        let shape = f64::from(picture.width.max(1)) / f64::from(picture.height.max(1));
        let (framed, blurs) = self.edit.shown(picture.starts, shape);
        // Colours (#68).
        let colours = self.edit.colours(picture.starts);
        // Text (#65): the texts on show at that time, laid over it.
        let edit = self.edit.read(Edit::clone);
        let texts = edit.texts_at(picture.starts.as_secs_f64());
        let frame =
            self.canvas
                .draw_framed(picture, framed, &blurs, &colours, size, &texts, &[])?;
        // Transitions (#71): around a cut that has one, the frame is
        // mixed with the still of the part on the other side.
        self.transitions.over(&self.edit, picture, frame, size)
    }

    /// The size of the frame a picture of the edit is drawn into at its
    /// own size: the picture's, or a vertical frame's (#67). A frame
    /// drawn smaller keeps this shape.
    pub fn frame_size(&self, picture: &Picture) -> Size {
        let (width, height) = self.edit.frame_size(picture.width, picture.height);
        Size::new(width, height)
    }
}
