//! Vertical 9:16 (#67): a crop of the picture, or the whole picture over
//! a mirrored, blurred copy of itself, drawn the same in the preview, the
//! export and the share panel's copy (which draws through an
//! [`EditCanvas`] as the preview does).

mod common;

use std::path::Path;
use std::time::Duration;

use common::{bars, colour_at, first_picture, looks_like, renderer};
use recorder_core::edit::Edit;
use recorder_core::edit::vertical::Vertical;
use recorder_media::Picture;
use recorder_render::{EditCanvas, EditFrames, Exported, ShownEdit, Size, export};
use tempfile::TempDir;

/// A frame small enough to store, 9:16.
const SMALL: Size = Size {
    width: 180,
    height: 320,
};

fn vertical(video: &Path, how: Vertical) -> Edit {
    let length = recorder_media::open(video).unwrap().facts().length;
    let mut edit = Edit::of(video, length);
    assert!(edit.set_vertical(Some(how)));
    edit
}

/// The largest step in brightness from one pixel to the next along a row
/// of a stretch of rows, in levels of 255: an edge between two bars is a
/// large one, and a blur leaves none.
fn sharpest(frame: &Picture, rows: std::ops::Range<u32>) -> f64 {
    let light = |x, y| {
        let [r, g, b] = colour_at(frame, x, y);
        (u32::from(r) + u32::from(g) + u32::from(b)) as f64 / 3.0
    };
    let mut most: f64 = 0.0;
    for y in rows {
        for x in 0..frame.width - 1 {
            most = most.max((light(x, y) - light(x + 1, y)).abs());
        }
    }
    most
}

fn is_black([r, g, b]: [u8; 3]) -> bool {
    r < 8 && g < 8 && b < 8
}

#[test]
fn a_vertical_edit_is_1080_by_1920() {
    let video = bars(false);
    let frames = EditFrames::open(
        &renderer(),
        &vertical(video.path(), Vertical::CROP),
        u32::MAX,
    )
    .unwrap();

    assert_eq!(frames.size(), Size::new(1080, 1920));
}

#[test]
fn a_crop_fills_the_frame_with_a_piece_of_the_picture() {
    let video = bars(false);
    let mut frames = EditFrames::open(
        &renderer(),
        &vertical(video.path(), Vertical::CROP),
        u32::MAX,
    )
    .unwrap();

    let frame = frames.frame(Duration::ZERO, SMALL).unwrap();

    assert_eq!(Size::of(&frame), SMALL);
    // Its top corners are colours of the bars (their bottom is black of
    // its own): nothing of the frame is left empty.
    for (x, y) in [(1, 1), (178, 1)] {
        assert!(!is_black(colour_at(&frame, x, y)), "black at {x}, {y}");
    }
    looks_like(&frame, "bars-vertical-crop-180x320");

    // From the left end of the picture, the frame shows something else.
    let mut left = EditFrames::open(
        &renderer(),
        &vertical(video.path(), Vertical::Crop { position: 0.0 }),
        u32::MAX,
    )
    .unwrap();
    looks_like(
        &left.frame(Duration::ZERO, SMALL).unwrap(),
        "bars-vertical-crop-left-180x320",
    );
}

#[test]
fn a_blurred_background_holds_the_whole_picture_over_a_blur_of_it() {
    let video = bars(false);
    let mut frames = EditFrames::open(
        &renderer(),
        &vertical(video.path(), Vertical::Blurred),
        u32::MAX,
    )
    .unwrap();

    let frame = frames.frame(Duration::ZERO, SMALL).unwrap();

    looks_like(&frame, "bars-vertical-blurred-180x320");
    // The picture, 180 by 135, lies across the middle; above and below
    // it is no black but a blur.
    let (above, below) = (0..90, 230..320);
    let sharp = sharpest(&frame, 100..130);
    for rows in [above, below] {
        assert!(!is_black(colour_at(&frame, 90, rows.start + 10)));
        let blurred = sharpest(&frame, rows.clone());
        assert!(blurred * 4.0 < sharp, "{rows:?}: {blurred} against {sharp}");
    }
}

#[test]
fn the_preview_draws_a_vertical_edit_as_the_export_does() {
    let video = bars(false);
    for (how, name) in [
        (Vertical::CROP, "bars-vertical-crop-180x320"),
        (Vertical::Blurred, "bars-vertical-blurred-180x320"),
    ] {
        let edit = vertical(video.path(), how);
        let mut canvas = EditCanvas::new(&renderer(), ShownEdit::new(edit));
        let picture = first_picture(&video);

        // The preview asks the canvas what size its frame has.
        assert_eq!(canvas.frame_size(&picture), Size::new(1080, 1920));
        let frame = canvas.draw(&picture, SMALL).unwrap();

        looks_like(&frame, name);
    }
}

#[test]
fn an_export_of_a_vertical_edit_is_1080_by_1920() {
    let made = bars(false);
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("bars.mp4");
    std::fs::copy(made.path(), &video).unwrap();

    let exported = export(
        &renderer(),
        &vertical(&video, Vertical::Blurred),
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    let Exported::Whole { file, copied } = exported else {
        panic!("the export was cancelled");
    };
    assert!(!copied, "a vertical edit is drawn");
    let facts = recorder_media::open(&file).unwrap().facts().clone();
    let picture = facts.picture.unwrap();
    assert_eq!((picture.width, picture.height), (1080, 1920));
}
