//! Vertical 9:16 (#67): a video shown in a frame that stands upright, as
//! a phone holds it.
//!
//! An edit is vertical or it is not ([`Edit::vertical`]), and a vertical
//! one is made in one of two ways ([`Vertical`]):
//!
//! - **Crop**: the frame is filled by a 9:16 piece of the picture. Its
//!   position says where along the picture the piece is taken, from one
//!   end (0) to the other (1).
//! - **Blurred background**: the whole picture lies across the middle of
//!   the frame, over a copy of itself that is mirrored, enlarged to fill
//!   the frame and blurred.
//!
//! [`Edit::framed`] is the one place that says what a frame is made of at
//! a time, for the preview, the export and the share panel's copy alike:
//! the renderer draws what it answers. A zoom is applied first: a
//! vertical frame is made from what the zoomed frame would show.
//!
//! [`frame_size`] is the size a vertical export has: 1080×1920
//! ([`WIDTH`] by [`HEIGHT`]), or larger when the picture has more to
//! give. A copy made for a site is always exactly 1080×1920.

use serde::{Deserialize, Serialize};

use super::export_options::{Options, Source};
use super::{Area, Edit};

/// The width of a vertical frame in pixels, at least.
pub const WIDTH: u32 = 1080;
/// The height of a vertical frame in pixels, at least.
pub const HEIGHT: u32 = 1920;
/// A vertical frame's width over its height.
pub const SHAPE: f64 = 9.0 / 16.0;
/// The widest a vertical frame is made, in pixels: twice [`WIDTH`].
const WIDEST: u32 = 2160;
/// How strongly the background is blurred: the side of the squares the
/// picture is averaged over, as a share of the picture's shorter side.
pub const BACKGROUND_SQUARE: f64 = 0.08;

/// How a vertical frame is made from the picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Vertical {
    /// A 9:16 piece of the picture fills the frame.
    Crop {
        /// Where the piece is taken: 0 at the picture's left (or top, for
        /// a picture taller than 9:16), 1 at the other end, 0.5 in the
        /// middle.
        position: f64,
    },
    /// The whole picture over a blurred copy of itself.
    Blurred,
}

impl Vertical {
    /// A crop from the middle of the picture.
    pub const CROP: Self = Self::Crop { position: 0.5 };

    /// This, with a position the rules allow.
    fn kept(self) -> Self {
        match self {
            Self::Crop { position } => Self::Crop {
                position: if position.is_finite() {
                    position.clamp(0.0, 1.0)
                } else {
                    0.5
                },
            },
            Self::Blurred => Self::Blurred,
        }
    }

    /// Whether the two are the same kind, whatever their positions.
    pub fn same_kind(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }

    /// What a frame is made of, from a picture whose width over height is
    /// `picture_shape` and of which `shown` would be on show without
    /// this (all of it, or a zoom's area).
    pub fn framed(self, shown: Area, picture_shape: f64) -> Framed {
        match self.kept() {
            Self::Crop { position } => Framed {
                area: piece(shown, picture_shape, position),
                shape: SHAPE,
                background: None,
            },
            Self::Blurred => Framed {
                area: shown,
                shape: picture_shape,
                background: Some(piece(shown, picture_shape, 0.5)),
            },
        }
    }
}

/// The 9:16 piece of `shown` at `position`: as tall as `shown` when the
/// picture is wider than 9:16, as wide when it is taller.
fn piece(shown: Area, picture_shape: f64, position: f64) -> Area {
    let picture_shape = if picture_shape.is_finite() && picture_shape > 0.0 {
        picture_shape
    } else {
        SHAPE
    };
    if picture_shape >= SHAPE {
        let width = SHAPE / picture_shape;
        Area {
            left: shown.left + position * (1.0 - width) * shown.width,
            width: width * shown.width,
            ..shown
        }
    } else {
        let height = picture_shape / SHAPE;
        Area {
            top: shown.top + position * (1.0 - height) * shown.height,
            height: height * shown.height,
            ..shown
        }
    }
}

/// What a frame is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framed {
    /// The area of the picture that is drawn sharp.
    pub area: Area,
    /// That area's width over its height as it is shown. It is drawn as
    /// large as fits the frame, in the middle.
    pub shape: f64,
    /// The area of the picture that fills the whole frame behind it,
    /// mirrored left to right and blurred. `None` draws nothing behind.
    pub background: Option<Area>,
}

/// The size of the vertical frame made from a picture of `width` by
/// `height` pixels: exactly 9:16, never smaller than [`WIDTH`] by
/// [`HEIGHT`], and larger only as far as a crop of the picture has the
/// pixels for it.
pub fn frame_size(width: u32, height: u32) -> (u32, u32) {
    // The widest 9:16 piece the picture holds.
    let piece = f64::from(width).min(f64::from(height) * SHAPE);
    // Eighteen by thirty-two is the smallest 9:16 with even sides.
    let steps = ((piece / 18.0).floor() as u32).clamp(WIDTH / 18, WIDEST / 18);
    (steps * 18, steps * 32)
}

impl Edit {
    /// Makes the edit vertical in this way, or with `None` not vertical.
    /// Returns whether that changed anything.
    pub fn set_vertical(&mut self, vertical: Option<Vertical>) -> bool {
        let vertical = vertical.map(Vertical::kept);
        let changed = self.vertical != vertical;
        self.vertical = vertical;
        changed
    }

    /// What the frame at the edit time `at` is made of, from a picture
    /// whose width over height is `picture_shape`.
    pub fn framed(&self, at: f64, picture_shape: f64) -> Framed {
        let shown = self.shown_area(at);
        match self.vertical {
            Some(vertical) => vertical.framed(shown, picture_shape),
            None => Framed {
                area: shown,
                shape: picture_shape,
                background: None,
            },
        }
    }

    /// The size of the edit's frame when its video's picture is `width`
    /// by `height` pixels: the picture's own, or a vertical frame's.
    pub fn frame_size(&self, width: u32, height: u32) -> (u32, u32) {
        match self.vertical {
            Some(_) => frame_size(width, height),
            None => (width, height),
        }
    }

    /// What an export of the edit is planned from: the options and the
    /// source's facts as they are, or for a vertical edit with the
    /// frame's size as the picture's and no smaller height, since a
    /// vertical export is never under [`WIDTH`] by [`HEIGHT`].
    pub fn exported_as(&self, options: &Options, source: &Source) -> (Options, Source) {
        if self.vertical.is_none() {
            return (options.clone(), *source);
        }
        let (width, height) = frame_size(source.width, source.height);
        (
            Options {
                height: None,
                ..options.clone()
            },
            Source {
                width,
                height,
                ..*source
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::super::export::{Plan, plan};
    use super::super::export_options::{Format, Work, recipe};
    use super::*;

    const WIDE: f64 = 16.0 / 9.0;

    fn ten_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(10))
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn source(width: u32, height: u32) -> Source {
        Source {
            width,
            height,
            frames_per_second: 60.0,
            bytes: 50_000_000,
            length: 10.0,
            format: Some(Format::H264),
            sound_tracks: 1,
        }
    }

    #[test]
    fn an_edit_starts_as_it_is_and_shows_the_whole_picture() {
        let edit = ten_seconds();

        assert_eq!(edit.vertical, None);
        let framed = edit.framed(1.0, WIDE);
        assert_eq!(framed.area, Area::WHOLE);
        assert!(near(framed.shape, WIDE));
        assert_eq!(framed.background, None);
        assert_eq!(edit.frame_size(1920, 1080), (1920, 1080));
    }

    #[test]
    fn a_crop_fills_the_frame_with_a_nine_by_sixteen_piece_at_its_position() {
        let mut edit = ten_seconds();
        assert!(edit.set_vertical(Some(Vertical::CROP)));

        // Of a 16:9 picture a 9:16 piece is 81/256 of the width.
        let piece = 81.0 / 256.0;
        let framed = edit.framed(1.0, WIDE);
        assert!(near(framed.shape, SHAPE));
        assert!(near(framed.area.width, piece) && near(framed.area.height, 1.0));
        assert!(near(framed.area.left, (1.0 - piece) / 2.0));
        assert_eq!(framed.background, None);

        edit.set_vertical(Some(Vertical::Crop { position: 0.0 }));
        assert!(near(edit.framed(1.0, WIDE).area.left, 0.0));
        edit.set_vertical(Some(Vertical::Crop { position: 1.0 }));
        assert!(near(edit.framed(1.0, WIDE).area.left, 1.0 - piece));
    }

    #[test]
    fn a_position_outside_the_picture_is_brought_to_its_edge() {
        let mut edit = ten_seconds();

        edit.set_vertical(Some(Vertical::Crop { position: 7.0 }));
        assert_eq!(edit.vertical, Some(Vertical::Crop { position: 1.0 }));
        edit.set_vertical(Some(Vertical::Crop { position: -1.0 }));
        assert_eq!(edit.vertical, Some(Vertical::Crop { position: 0.0 }));
        edit.set_vertical(Some(Vertical::Crop { position: f64::NAN }));
        assert_eq!(edit.vertical, Some(Vertical::CROP));
    }

    #[test]
    fn a_blurred_background_keeps_the_whole_picture_over_its_own_middle() {
        let mut edit = ten_seconds();
        assert!(edit.set_vertical(Some(Vertical::Blurred)));

        let framed = edit.framed(1.0, WIDE);
        assert_eq!(framed.area, Area::WHOLE);
        assert!(near(framed.shape, WIDE));
        // Behind it, the piece that fills the frame: the middle.
        let behind = framed.background.unwrap();
        assert!(near(behind.width, 81.0 / 256.0) && near(behind.height, 1.0));
        assert!(near(behind.left + behind.width / 2.0, 0.5));
    }

    #[test]
    fn a_picture_taller_than_the_frame_is_cropped_from_top_to_bottom() {
        let mut edit = ten_seconds();
        edit.set_vertical(Some(Vertical::Crop { position: 1.0 }));

        // A 9:20 picture: the frame holds 16/20 of its height.
        let framed = edit.framed(1.0, 9.0 / 20.0);
        assert!(near(framed.area.width, 1.0) && near(framed.area.height, 0.8));
        assert!(near(framed.area.top, 0.2));
    }

    #[test]
    fn a_vertical_frame_is_made_from_what_a_zoom_shows() {
        let mut edit = ten_seconds();
        edit.zoom(&[0], Some(Area::times(2.0)));
        edit.set_vertical(Some(Vertical::CROP));

        // Well inside the part, the zoom is all the way in.
        let framed = edit.framed(5.0, WIDE);
        assert!(near(framed.area.height, 0.5) && near(framed.area.top, 0.25));
        assert!(near(framed.area.width, 0.5 * 81.0 / 256.0));
        assert!(near(framed.area.left + framed.area.width / 2.0, 0.5));
    }

    #[test]
    fn choosing_what_is_chosen_changes_nothing() {
        let mut edit = ten_seconds();

        assert!(!edit.set_vertical(None));
        assert!(edit.set_vertical(Some(Vertical::Blurred)));
        assert!(!edit.set_vertical(Some(Vertical::Blurred)));
        assert!(edit.set_vertical(None));
        assert_eq!(edit, ten_seconds());
    }

    #[test]
    fn a_vertical_frame_is_1080_by_1920_or_larger() {
        // 1080p and 1440p have fewer pixels than the frame asks for.
        assert_eq!(frame_size(1920, 1080), (1080, 1920));
        assert_eq!(frame_size(2560, 1440), (1080, 1920));
        assert_eq!(frame_size(640, 360), (1080, 1920));
        // 2160p holds a piece 1215 wide: the frame is the 9:16 under it.
        assert_eq!(frame_size(3840, 2160), (1206, 2144));
        // Never more than twice the least.
        assert_eq!(frame_size(15360, 8640), (2160, 3840));
        for (width, height) in [(1920, 1080), (3840, 2160), (5120, 2880), (1080, 2400)] {
            let (w, h) = frame_size(width, height);
            assert_eq!(w * 16, h * 9, "{width}x{height}");
            assert!(w >= WIDTH && h >= HEIGHT && w % 2 == 0 && h % 2 == 0);
        }
    }

    #[test]
    fn a_vertical_edit_is_drawn_so_it_is_never_copied() {
        let mut edit = ten_seconds();
        let every_second = |time: f64| Some(time.floor());
        assert_eq!(plan(&edit, 10.0, every_second), Plan::Copy);

        edit.set_vertical(Some(Vertical::Blurred));

        assert_eq!(plan(&edit, 10.0, every_second), Plan::Encode);
    }

    #[test]
    fn a_vertical_export_has_the_frames_size_whatever_height_was_chosen() {
        let mut edit = ten_seconds();
        edit.set_vertical(Some(Vertical::CROP));
        let source = source(1920, 1080);
        let chosen = Options {
            height: Some(720),
            ..Options::of(Path::new("video.mp4"), &source)
        };

        let (options, framed) = edit.exported_as(&chosen, &source);

        assert!(
            framed
                .lower_heights()
                .iter()
                .all(|_| options.height.is_none())
        );
        let Work::Encode(encode) = recipe(&options, &framed, 10.0, false).work else {
            panic!("a vertical export is encoded");
        };
        assert_eq!((encode.width, encode.height), (1080, 1920));

        // An edit that is not vertical is planned as it was.
        let plain = ten_seconds();
        assert_eq!(plain.exported_as(&chosen, &source), (chosen, source));
    }

    #[test]
    fn a_vertical_edit_is_stored_and_an_older_draft_still_reads() {
        let mut edit = ten_seconds();
        let plain = serde_json::to_string(&edit).unwrap();
        assert!(!plain.contains("vertical"));

        edit.set_vertical(Some(Vertical::Crop { position: 0.25 }));
        let stored = serde_json::to_string(&edit).unwrap();
        assert!(stored.contains(r#""vertical":{"Crop":{"position":0.25}}"#));
        assert_eq!(serde_json::from_str::<Edit>(&stored).unwrap(), edit);

        edit.set_vertical(Some(Vertical::Blurred));
        let stored = serde_json::to_string(&edit).unwrap();
        assert_eq!(serde_json::from_str::<Edit>(&stored).unwrap(), edit);

        // A draft from before there was a vertical form.
        assert_eq!(serde_json::from_str::<Edit>(&plain).unwrap().vertical, None);
    }
}
