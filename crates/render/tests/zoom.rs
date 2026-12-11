//! Zoom: a zoomed part's frames, in the preview and in the export.
//!
//! The preview draws each picture its player decodes through an
//! [`EditCanvas`]; the export asks [`EditFrames`] for every frame and
//! encodes it. Both are held to the same stored pictures here.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{bars, colour_at, looks_like, looks_like_once_encoded, renderer};
use recorder_core::edit::{Area, Edit, Part};
use recorder_media::{DecodeOptions, Decoded, PartsDecoder, Picture};
use recorder_render::{EditCanvas, EditFrames, Exported, ShownEdit, Size, export};
use tempfile::TempDir;

/// The top right quarter of the picture.
const TOP_RIGHT: Area = Area {
    left: 0.5,
    top: 0.0,
    width: 0.5,
    height: 0.5,
};
/// A time at which a zoom over a one-second video is all there.
const ZOOMED: Duration = Duration::from_millis(500);
/// A time half way through its ease in: the start of the fifth picture of
/// thirty a second, a little before 0.15 s.
const EASING: Duration = Duration::from_millis(140);

/// The untouched edit of a video.
fn whole(video: &Path) -> Edit {
    let length = recorder_media::open(video).unwrap().facts().length;
    Edit::of(video, length)
}

/// The edit of a video whose one part shows `area`.
fn zoomed(video: &Path, area: Area) -> Edit {
    let mut edit = whole(video);
    assert!(edit.zoom(&[0], Some(area)));
    edit
}

/// A picture made by hand, 64 by 48: red top left, green top right, blue
/// bottom left, white bottom right.
fn quarters() -> Picture {
    let (width, height) = (64u32, 48u32);
    let mut bgra = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let colour: [u8; 3] = match (x < width / 2, y < height / 2) {
                (true, true) => [255, 0, 0],
                (false, true) => [0, 255, 0],
                (true, false) => [0, 0, 255],
                (false, false) => [255, 255, 255],
            };
            bgra.extend([colour[2], colour[1], colour[0], 255]);
        }
    }
    Picture {
        at: Duration::ZERO,
        starts: Duration::ZERO,
        width,
        height,
        bgra,
        hdr: None,
    }
}

/// The picture the preview's player hands its renderer for the edit time
/// `at`: decoded from the edit's parts, not yet drawn.
fn decoded(edit: &Edit, at: Duration) -> Picture {
    let options = DecodeOptions {
        keep_hdr: true,
        ..DecodeOptions::default()
    };
    let parts = edit.parts.iter().map(Part::range).collect();
    let mut decoder = PartsDecoder::open(&edit.source, options, parts).unwrap();
    let mut shown = None;
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            if picture.starts > at {
                break;
            }
            shown = Some(picture);
        }
    }
    shown.expect("a picture at that time")
}

/// Whether two frames are near enough the same picture to pass for each
/// other within the stored pictures' tolerance.
fn close(a: &Picture, b: &Picture) -> bool {
    let sum: u64 = a
        .bgra
        .iter()
        .zip(&b.bgra)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    (sum as f64 / a.bgra.len() as f64) <= 2.0
}

#[test]
fn an_area_of_a_picture_fills_the_frame() {
    let picture = quarters();
    let mut canvas = renderer().canvas();
    let corners =
        |frame: &Picture| [(4, 4), (59, 4), (4, 43), (59, 43)].map(|(x, y)| colour_at(frame, x, y));

    let all = canvas.draw(&picture, Size::new(64, 48)).unwrap();
    let green = canvas
        .draw_area(&picture, TOP_RIGHT, Size::new(64, 48))
        .unwrap();
    let middle = canvas
        .draw_area(&picture, Area::times(2.0), Size::new(128, 96))
        .unwrap();

    let (red, lime, blue, white) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]);
    assert_eq!(corners(&all), [red, lime, blue, white]);
    assert_eq!(corners(&green), [lime; 4]);
    // The middle half, twice as large: each colour's corner is still its
    // own, and the colours still meet in the middle of the frame.
    assert_eq!(Size::of(&middle), Size::new(128, 96));
    let at = |x, y| colour_at(&middle, x, y);
    assert_eq!(
        [at(8, 8), at(119, 8), at(8, 87), at(119, 87)],
        [red, lime, blue, white]
    );
    assert_eq!(
        [at(56, 40), at(72, 40), at(56, 56), at(72, 56)],
        [red, lime, blue, white]
    );
}

#[test]
fn a_zoomed_part_shows_its_area_once_the_zoom_is_in() {
    let file = bars(false);
    let edit = zoomed(file.path(), TOP_RIGHT);
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();

    let export = frames.frame(ZOOMED, frames.size()).unwrap();
    let preview = frames.frame(ZOOMED, Size::new(200, 150)).unwrap();

    looks_like(&export, "bars-zoomed-320x240");
    looks_like(&preview, "bars-zoomed-200x150");
}

#[test]
fn a_zoom_starts_on_the_whole_picture_and_eases_in() {
    let file = bars(false);
    let edit = zoomed(file.path(), TOP_RIGHT);
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = frames.size();

    // The first frame is the picture as it is without a zoom.
    let first = frames.frame(Duration::ZERO, size).unwrap();
    looks_like(&first, "bars-320x240");
    let easing = frames.frame(EASING, size).unwrap();
    looks_like(&easing, "bars-zoom-easing-320x240");
    let zoomed = frames.frame(ZOOMED, size).unwrap();
    looks_like(&zoomed, "bars-zoomed-320x240");
}

#[test]
fn the_preview_draws_a_zoom_as_the_export_does() {
    let file = bars(false);
    let edit = zoomed(file.path(), TOP_RIGHT);
    // What the editor's preview does with each picture of its player.
    let mut preview = EditCanvas::new(&renderer(), ShownEdit::new(edit.clone()));

    for (at, name) in [(ZOOMED, "zoomed"), (EASING, "zoom-easing")] {
        let picture = decoded(&edit, at);
        let own_size = preview.draw(&picture, Size::of(&picture)).unwrap();
        looks_like(&own_size, &format!("bars-{name}-320x240"));
    }
    let picture = decoded(&edit, ZOOMED);
    let small = preview.draw(&picture, Size::new(200, 150)).unwrap();
    looks_like(&small, "bars-zoomed-200x150");
}

#[test]
fn the_preview_follows_the_edit_as_it_is_changed() {
    let file = bars(false);
    let shown = ShownEdit::new(whole(file.path()));
    let mut preview = EditCanvas::new(&renderer(), shown.clone());
    let picture = decoded(&whole(file.path()), ZOOMED);
    let size = Size::of(&picture);

    looks_like(&preview.draw(&picture, size).unwrap(), "bars-320x240");
    shown.set(zoomed(file.path(), TOP_RIGHT));
    looks_like(
        &preview.draw(&picture, size).unwrap(),
        "bars-zoomed-320x240",
    );
    shown.set(whole(file.path()));
    looks_like(&preview.draw(&picture, size).unwrap(), "bars-320x240");
}

#[test]
fn an_export_of_a_zoomed_edit_holds_the_frames_the_preview_showed() {
    let made = bars(false);
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("bars.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    let edit = zoomed(&video, TOP_RIGHT);

    let exported = export(&renderer(), &edit, &mut |_| {}, &|| false).unwrap();

    let Exported::Whole { file, copied } = exported else {
        panic!("the export was cancelled");
    };
    assert!(!copied, "a zoomed edit is drawn, not copied");
    let written = whole(&file);
    looks_like_once_encoded(&decoded(&written, Duration::ZERO), "bars-320x240");
    looks_like_once_encoded(&decoded(&written, EASING), "bars-zoom-easing-320x240");
    looks_like_once_encoded(&decoded(&written, ZOOMED), "bars-zoomed-320x240");
    // And they are different pictures: the tolerance does not hide a zoom.
    assert!(!close(
        &decoded(&written, ZOOMED),
        &decoded(&written, EASING)
    ));
    assert!(!close(
        &decoded(&written, EASING),
        &decoded(&written, Duration::ZERO)
    ));
}
