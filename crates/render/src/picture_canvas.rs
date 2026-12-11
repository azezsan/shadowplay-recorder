//! Drawing a screenshot's edit (#72): the one place that turns what a
//! [`PictureEdit`] holds into the picture it makes, for the editor's
//! preview and for the saved file alike.
//!
//! The crop is cut from the picture before it is drawn; everything else
//! goes through [`Canvas::draw_framed`], the draw a video's frame is
//! dressed with, so a text, a blur and colours look the same on a picture
//! as on a video.

use std::borrow::Cow;

use recorder_core::edit::Area;
use recorder_core::edit::picture::PictureEdit;
use recorder_core::edit::text::Shown;
use recorder_core::edit::vertical::Framed;
use recorder_media::Picture;

use crate::{Canvas, Error, Renderer, Size};

/// Draws pictures as their edits show them.
pub struct PictureCanvas {
    canvas: Canvas,
}

impl PictureCanvas {
    pub fn new(renderer: &Renderer) -> Self {
        Self {
            canvas: renderer.canvas(),
        }
    }

    /// Draws `picture` as `edit` shows it: cropped, then as large as fits
    /// in `room` without being made larger than the crop is, in its own
    /// shape. A room as large as [`PictureEdit::size`] gives the picture
    /// to save.
    pub fn draw(
        &mut self,
        picture: &Picture,
        edit: &PictureEdit,
        room: Size,
    ) -> Result<Picture, Error> {
        let measured = PictureEdit {
            width: picture.width,
            height: picture.height,
            ..edit.clone()
        };
        let cropped = cropped(picture, &measured);
        let size = Size::of(&cropped).within(room);
        let dressed = measured.dressed();
        let texts: Vec<Shown> = dressed
            .texts
            .iter()
            .enumerate()
            .map(|(place, text)| Shown {
                text,
                place,
                opacity: 1.0,
                down: 0.0,
                scale: 1.0,
            })
            .collect();
        let framed = Framed {
            area: Area::WHOLE,
            shape: f64::from(cropped.width.max(1)) / f64::from(cropped.height.max(1)),
            background: None,
        };
        self.canvas.draw_framed(
            &cropped,
            framed,
            &dressed.blurs,
            &dressed.colours,
            size,
            &texts,
            &dressed.marks,
        )
    }
}

/// What `edit` keeps of `picture`, as a picture of its own.
fn cropped<'a>(picture: &'a Picture, edit: &PictureEdit) -> Cow<'a, Picture> {
    let Some(crop) = edit.crop else {
        return Cow::Borrowed(picture);
    };
    let (width, height) = edit.size();
    let place = |share: f64, of: u32, side: u32| {
        ((share * f64::from(of)).round() as u32).min(of.saturating_sub(side))
    };
    let (left, top) = (
        place(crop.left, picture.width, width),
        place(crop.top, picture.height, height),
    );
    let row = picture.width as usize * 4;
    let mut bgra = Vec::with_capacity(width as usize * height as usize * 4);
    for y in top..top + height {
        let start = y as usize * row + left as usize * 4;
        bgra.extend_from_slice(&picture.bgra[start..start + width as usize * 4]);
    }
    Cow::Owned(Picture {
        at: picture.at,
        starts: picture.starts,
        width,
        height,
        bgra,
        hdr: picture.hdr,
    })
}
