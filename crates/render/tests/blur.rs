//! Blur: what is under a box cannot be read, in the preview and in the
//! export.
//!
//! The preview draws each picture its player decodes through an
//! [`EditCanvas`]; the export asks [`EditFrames`] for every frame and
//! encodes it. Both are held to the same stored pictures here, of a video
//! with a clock written in its top left corner.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{colour_at, looks_like, looks_like_once_encoded, renderer};
use recorder_core::edit::blur::Edge;
use recorder_core::edit::{Area, Edit, Part};
use recorder_media::testing::{TestCodec, TestFile, TestPicture, TestVideo};
use recorder_media::{DecodeOptions, Decoded, PartsDecoder, Picture};
use recorder_render::{EditCanvas, EditFrames, Exported, ShownEdit, Size, export};
use tempfile::TempDir;

/// The box over the clock and the count under it.
const CLOCK: Area = Area {
    left: 0.0,
    top: 0.0,
    width: 0.34,
    height: 0.17,
};
/// The inside of that box in a frame of 320 by 240, clear of its edge.
const INSIDE: (std::ops::Range<u32>, std::ops::Range<u32>) = (4..100, 4..36);
/// A time in the middle of a one-second video.
const MIDDLE: Duration = Duration::from_millis(500);

/// A one-second video with a clock written in its top left corner, 320
/// by 240.
fn words() -> TestFile {
    TestVideo {
        shows: TestPicture::Words,
        seconds: 1,
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make()
}

/// The untouched edit of a video.
fn whole(video: &Path) -> Edit {
    let length = recorder_media::open(video).unwrap().facts().length;
    Edit::of(video, length)
}

/// The edit of a video with `area` blurred throughout.
fn blurred(video: &Path, area: Area) -> Edit {
    let mut edit = whole(video);
    assert_eq!(edit.add_blur(0.0, area), Some(0));
    edit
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

/// How much there is to read in a stretch of a frame: the mean step in
/// brightness from each pixel to the next one along its row, in levels
/// of 255. Letters are steps from dark to light a pixel or two apart.
fn detail(frame: &Picture, (across, down): (std::ops::Range<u32>, std::ops::Range<u32>)) -> f64 {
    let light = |x, y| {
        let [r, g, b] = colour_at(frame, x, y);
        (u32::from(r) + u32::from(g) + u32::from(b)) as f64 / 3.0
    };
    let mut sum = 0.0;
    let mut steps = 0.0;
    for y in down {
        for x in across.start..across.end - 1 {
            sum += (light(x, y) - light(x + 1, y)).abs();
            steps += 1.0;
        }
    }
    sum / steps
}

/// A picture made by hand, 256 by 192: lines one pixel wide, black and
/// white by turns, upright in its left half and lying in its right.
fn lines() -> Picture {
    let (width, height) = (256u32, 192u32);
    let mut bgra = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let white = if x < width / 2 {
                x % 2 == 0
            } else {
                y % 2 == 0
            };
            let level = if white { 255 } else { 0 };
            bgra.extend([level, level, level, 255]);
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

#[test]
fn what_is_under_a_box_is_one_smooth_grey_and_the_rest_is_untouched() {
    let picture = lines();
    let size = Size::of(&picture);
    let mut canvas = renderer().canvas();
    // A box in the middle of the left half's lines.
    let boxed = Area {
        left: 0.125,
        top: 0.25,
        width: 0.25,
        height: 0.5,
    };

    let plain = canvas.draw(&picture, size).unwrap();
    let hidden = canvas
        .draw_blurred(&picture, Area::WHOLE, &[boxed], size)
        .unwrap();

    // Inside the box, pixels 32..96 by 48..144, no line is left: every
    // pixel is the grey that black and white lines make together.
    for (x, y) in [(33, 49), (64, 96), (94, 142), (40, 130), (90, 60)] {
        let [r, g, b] = colour_at(&hidden, x, y);
        assert!(
            (120..=136).contains(&r) && r == g && g == b,
            "at {x},{y} the lines still show: {r} {g} {b}"
        );
    }
    assert!(detail(&plain, (33..95, 49..143)) > 250.0);
    assert!(detail(&hidden, (33..95, 49..143)) < 1.0);
    // Outside it nothing changed, right up to its edge.
    for y in 0..size.height {
        for x in 0..size.width {
            let inside = (32..96).contains(&x) && (48..144).contains(&y);
            if !inside {
                assert_eq!(
                    colour_at(&hidden, x, y),
                    colour_at(&plain, x, y),
                    "at {x},{y}"
                );
            }
        }
    }
    // And a frame with no box is the picture again.
    let again = canvas.draw(&picture, size).unwrap();
    assert_eq!(again.bgra, plain.bgra);
}

#[test]
fn a_box_is_a_place_in_the_picture_so_a_zoom_carries_it_along() {
    let picture = lines();
    let mut canvas = renderer().canvas();
    // The left half is blurred and the frame shows the middle half of
    // the picture, twice as large: the blur fills the frame's left half.
    let left_half = Area {
        left: 0.0,
        top: 0.0,
        width: 0.5,
        height: 1.0,
    };

    let zoomed = canvas
        .draw_blurred(
            &picture,
            Area::times(2.0),
            &[left_half],
            Size::new(256, 192),
        )
        .unwrap();

    assert!(detail(&zoomed, (4..124, 4..188)) < 1.0);
    // The lying lines of the right half, now two pixels wide, still show.
    let [top, ..] = colour_at(&zoomed, 200, 0);
    let [under, ..] = colour_at(&zoomed, 200, 2);
    assert!(top.abs_diff(under) > 100, "{top} {under}");
}

#[test]
fn a_clock_under_a_box_cannot_be_read() {
    let file = words();
    let plain = whole(file.path());
    let edit = blurred(file.path(), CLOCK);
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let mut plain_frames = EditFrames::open(&renderer(), &plain, u32::MAX).unwrap();

    let export = frames.frame(MIDDLE, frames.size()).unwrap();
    let preview = frames.frame(MIDDLE, Size::new(200, 150)).unwrap();
    let unhidden = plain_frames.frame(MIDDLE, plain_frames.size()).unwrap();

    looks_like(&unhidden, "words-320x240");
    looks_like(&export, "words-blurred-320x240");
    looks_like(&preview, "words-blurred-200x150");
    // The clock's letters are sharp steps in brightness; under the box
    // there are none left.
    assert!(
        detail(&unhidden, INSIDE) > 10.0,
        "the clock is there to read"
    );
    assert!(detail(&export, INSIDE) < 1.5, "{}", detail(&export, INSIDE));
}

#[test]
fn the_preview_blurs_as_the_export_does_and_follows_the_edit() {
    let file = words();
    let edit = blurred(file.path(), CLOCK);
    let shown = ShownEdit::new(edit.clone());
    // What the editor's preview does with each picture of its player.
    let mut preview = EditCanvas::new(&renderer(), shown.clone());
    let picture = decoded(&edit, MIDDLE);

    let own_size = preview.draw(&picture, Size::of(&picture)).unwrap();
    looks_like(&own_size, "words-blurred-320x240");
    let small = preview.draw(&picture, Size::new(200, 150)).unwrap();
    looks_like(&small, "words-blurred-200x150");

    // The box deleted, the same picture shows its clock again.
    shown.set(whole(file.path()));
    let plain = preview.draw(&picture, Size::of(&picture)).unwrap();
    looks_like(&plain, "words-320x240");
}

#[test]
fn a_blur_hides_only_for_its_time() {
    let file = words();
    let mut edit = blurred(file.path(), CLOCK);
    assert!(edit.trim_blur(0, Edge::End, 0.5));
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = frames.size();

    let during = frames.frame(Duration::from_millis(300), size).unwrap();
    let after = frames.frame(Duration::from_millis(700), size).unwrap();

    assert!(detail(&during, INSIDE) < 1.5);
    assert!(detail(&after, INSIDE) > 10.0);
}

#[test]
fn an_export_of_a_blurred_edit_holds_nothing_to_read_under_the_box() {
    let made = words();
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("words.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    let edit = blurred(&video, CLOCK);

    let exported = export(&renderer(), &edit, &mut |_| {}, &|| false).unwrap();

    let Exported::Whole { file, copied } = exported else {
        panic!("the export was cancelled");
    };
    assert!(!copied, "a blurred edit is drawn, not copied");
    let written = whole(&file);
    for at in [Duration::ZERO, MIDDLE, Duration::from_millis(950)] {
        let frame = decoded(&written, at);
        assert!(
            detail(&frame, INSIDE) < 2.5,
            "at {at:?}: {}",
            detail(&frame, INSIDE)
        );
    }
    looks_like_once_encoded(&decoded(&written, MIDDLE), "words-blurred-320x240");
    // The source still has its clock: the tolerance does not hide a blur.
    assert!(detail(&decoded(&whole(&video), MIDDLE), INSIDE) > 10.0);
}
