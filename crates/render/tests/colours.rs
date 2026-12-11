//! Colours (#68): a look and the manual sliders, drawn by the renderer
//! for the preview and the export alike.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::{bars, colour_at, first_picture, flat, looks_like, renderer};
use recorder_core::edit::Edit;
use recorder_core::edit::colours::{Colours, LOOKS, Look, SLIDERS, Slider};
use recorder_media::testing::{TestCodec, TestFile, TestVideo};
use recorder_media::{DecodeOptions, Decoded};
use recorder_render::{EditFrames, Exported, Size, export};
use tempfile::TempDir;

fn whole(file: &TestFile) -> Edit {
    let length = recorder_media::open(file.path()).unwrap().facts().length;
    Edit::of(file.path(), length)
}

fn look(look: Look, strength: f64) -> Colours {
    Colours::default()
        .with_look(Some(look))
        .with_strength(strength)
}

/// A look with the sliders moved: everything colours can hold at once.
fn everything() -> Colours {
    look(Look::Film, 0.7)
        .with_slider(Slider::Contrast, 0.3)
        .with_slider(Slider::Warmth, -0.4)
        .with_slider(Slider::Brightness, 0.1)
}

/// What the core says `colours` make of `colour`, in levels of 255.
fn said(colours: &Colours, colour: [u8; 3]) -> [u8; 3] {
    let made = colours.matrix().apply(colour.map(|v| f32::from(v) / 255.0));
    made.map(|v| (v * 255.0).round() as u8)
}

fn close(a: [u8; 3], b: [u8; 3], by: u8) -> bool {
    (0..3).all(|i| a[i].abs_diff(b[i]) <= by)
}

#[test]
fn every_look_and_every_slider_is_drawn_as_the_core_s_numbers_say() {
    let mut canvas = renderer().canvas();
    let orange = [204, 128, 51];
    let picture = flat(16, 16, orange);
    let mut all: Vec<Colours> = Vec::new();
    for l in LOOKS {
        all.push(look(l, 1.0));
        all.push(look(l, 0.4));
    }
    for slider in SLIDERS {
        all.push(Colours::default().with_slider(slider, 1.0));
        all.push(Colours::default().with_slider(slider, -0.6));
    }
    all.push(everything());

    for colours in all {
        let frame = canvas
            .draw_with_colours(&picture, Size::new(16, 16), &colours)
            .unwrap();
        let drawn = colour_at(&frame, 8, 8);
        let expected = said(&colours, orange);
        assert!(
            close(drawn, expected, 1),
            "{colours:?}: drawn {drawn:?}, said {expected:?}"
        );
        assert_ne!(drawn, orange, "{colours:?} changed nothing");
    }
}

#[test]
fn colours_that_change_nothing_leave_the_frame_as_it_was() {
    let file = bars(false);
    let picture = first_picture(&file);
    let mut canvas = renderer().canvas();
    let size = Size::of(&picture);

    let plain = canvas.draw(&picture, size).unwrap();
    let none = canvas
        .draw_with_colours(&picture, size, &look(Look::Noir, 0.0))
        .unwrap();

    assert_eq!(plain.bgra, none.bgra);
}

#[test]
fn a_look_is_drawn_the_same_for_the_preview_and_the_export() {
    let file = bars(false);
    let mut edit = whole(&file);
    edit.set_colours(&[], look(Look::Sepia, 1.0));
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();

    // The export's frame, at the video's own size, and the preview's, at
    // the size the window has room for: one call, one look.
    let export = frames.frame(Duration::ZERO, frames.size()).unwrap();
    let preview = frames.frame(Duration::ZERO, Size::new(200, 150)).unwrap();
    looks_like(&export, "bars-sepia-320x240");
    looks_like(&preview, "bars-sepia-200x150");

    // A playing preview draws each picture of its player through a
    // canvas, with the colours the edit has at the picture's time.
    let picture = first_picture(&file);
    let played = renderer()
        .canvas()
        .draw_with_colours(&picture, Size::new(200, 150), &edit.colours_at(0.0))
        .unwrap();
    assert_eq!(played.bgra, preview.bgra);
}

#[test]
fn a_look_with_the_sliders_moved_looks_like_its_stored_picture() {
    let file = bars(false);
    let mut edit = whole(&file);
    edit.set_colours(&[], everything());
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();

    let frame = frames.frame(Duration::ZERO, frames.size()).unwrap();

    looks_like(&frame, "bars-film-and-sliders-320x240");
}

#[test]
fn an_hdr_picture_is_brought_down_before_its_look() {
    let file = bars(true);
    let mut edit = whole(&file);
    edit.set_colours(&[], look(Look::Noir, 1.0));
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();

    let frame = frames.frame(Duration::ZERO, frames.size()).unwrap();

    looks_like(&frame, "hdr-bars-noir-320x240");
    // Noir has no colour left in it, anywhere.
    for pixel in frame.bgra.as_chunks::<4>().0 {
        assert!(pixel[0] == pixel[1] && pixel[1] == pixel[2], "{pixel:?}");
    }
}

/// A video that is red for a second, green for one and blue for one, in a
/// folder of its own, and its edit cut into those three parts.
fn three_parts() -> (TempDir, Edit) {
    let made = TestVideo {
        seconds: 3,
        sound_tracks: 1,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("video.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    let length = recorder_media::open(&video).unwrap().facts().length;
    let mut edit = Edit::of(&video, length);
    assert!(edit.split(1.0));
    assert!(edit.split(2.0));
    (folder, edit)
}

/// Pure green in black and white: 71.52% of white.
const GREEN_AS_GREY: [u8; 3] = [182, 182, 182];

#[test]
fn a_part_with_colours_of_its_own_is_drawn_with_them_and_the_rest_as_the_video() {
    let (_folder, mut edit) = three_parts();
    edit.set_colours(&[1], look(Look::BlackAndWhite, 1.0));
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = Size::new(32, 24);
    let mut colour = |millis: u64| {
        let frame = frames.frame(Duration::from_millis(millis), size).unwrap();
        colour_at(&frame, 16, 12)
    };

    assert!(close(colour(500), [255, 0, 0], 12));
    assert!(close(colour(1500), GREEN_AS_GREY, 12), "{:?}", colour(1500));
    assert!(close(colour(2500), [0, 0, 255], 12));
    // The first picture of the part and the last one before it.
    assert!(close(colour(1000), GREEN_AS_GREY, 12), "{:?}", colour(1000));
    assert!(close(colour(990), [255, 0, 0], 12), "{:?}", colour(990));
}

fn middles(file: &PathBuf) -> Vec<[u8; 3]> {
    let mut decoder = recorder_media::open(file)
        .unwrap()
        .decoder(DecodeOptions::default())
        .unwrap();
    let mut colours = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            colours.push(colour_at(&picture, picture.width / 2, picture.height / 2));
        }
    }
    colours
}

#[test]
fn an_export_holds_the_colours_the_preview_showed() {
    let (_folder, mut edit) = three_parts();
    edit.set_colours(&[1], look(Look::BlackAndWhite, 1.0));

    let exported = export(&renderer(), &edit, &mut |_| {}, &|| false).unwrap();

    let Exported::Whole { file, copied } = exported else {
        panic!("nobody cancelled");
    };
    // Nothing was cut out, but a changed picture cannot be copied.
    assert!(!copied);
    let pictures = middles(&file);
    assert_eq!(pictures.len(), 90);
    for (number, colour) in pictures.iter().enumerate() {
        let expected = [[255, 0, 0], GREEN_AS_GREY, [0, 0, 255]][number / 30];
        assert!(
            close(*colour, expected, 16),
            "picture {number}: {colour:?}, not {expected:?}"
        );
    }
}
