//! What the renderer's tests share: test videos, and the comparison of a
//! drawn frame with a stored picture.
//!
//! The stored pictures are PNG files in `tests/pictures`. A frame may
//! differ from its stored picture by what a different build of an encoder,
//! a different decoder or a different graphics card changes, and no more:
//! see [`looks_like`]. After a change that is meant to alter what is
//! drawn, run the tests with `UPDATE_PICTURES=1` to store the new frames,
//! look at them, and commit them.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use recorder_core::edit::{Edit, Part};
use recorder_media::testing::{TestCodec, TestFile, TestPicture, TestVideo};
use recorder_media::{DecodeOptions, Decoded, PartsDecoder, Picture};
use recorder_render::Renderer;

/// The mean difference a frame may have from its stored picture, in
/// levels of 255, over all colours of all pixels.
const MEAN_TOLERANCE: f64 = 2.0;
/// A pixel counts as different when a colour is further off than this...
const PIXEL_TOLERANCE: u8 = 24;
/// ...and this share of the pixels may be: the ones on a sharp edge, which
/// an encoder smears a little differently each build.
const DIFFERENT_PIXELS: f64 = 0.02;
/// The same share for a frame read back from an export.
const ENCODED_DIFFERENT_PIXELS: f64 = 0.08;
/// The mean difference a frame read back from an export may have. An
/// encoder Windows offers smears a moving picture a little more than
/// `libx264` does (2.07 was seen on a frame in the middle of a zoom's ease).
const ENCODED_MEAN_TOLERANCE: f64 = 3.0;

/// The one renderer the tests of a test program share, as the app shares
/// one.
pub fn renderer() -> Renderer {
    static RENDERER: OnceLock<Renderer> = OnceLock::new();
    RENDERER
        .get_or_init(|| Renderer::new().expect("a graphics card, or the system's stand-in"))
        .clone()
}

/// A short video of colour bars, 320 by 240.
pub fn bars(hdr: bool) -> TestFile {
    TestVideo {
        hdr,
        shows: TestPicture::Bars,
        seconds: 1,
        sound_tracks: 0,
        ..TestVideo::new(if hdr {
            TestCodec::Hevc
        } else {
            TestCodec::H264
        })
    }
    .make()
}

/// A video's first picture, as the renderer is handed it.
pub fn first_picture(file: &TestFile) -> Picture {
    let options = DecodeOptions {
        keep_hdr: true,
        ..DecodeOptions::default()
    };
    let mut decoder = recorder_media::open(file.path())
        .unwrap()
        .decoder(options)
        .unwrap();
    loop {
        match decoder.next().unwrap().expect("a picture") {
            Decoded::Picture(picture) => return picture,
            Decoded::Sound(_) => {}
        }
    }
}

/// The colour (red, green, blue) of the pixel at `x`, `y`.
pub fn colour_at(frame: &Picture, x: u32, y: u32) -> [u8; 3] {
    assert!(frame.hdr.is_none(), "a frame is at normal brightness");
    let at = ((y * frame.width + x) * 4) as usize;
    [frame.bgra[at + 2], frame.bgra[at + 1], frame.bgra[at]]
}

/// A picture made by hand: `colour` (red, green, blue) everywhere.
pub fn flat(width: u32, height: u32, [r, g, b]: [u8; 3]) -> Picture {
    Picture {
        at: Duration::ZERO,
        starts: Duration::ZERO,
        width,
        height,
        bgra: [b, g, r, 255].repeat((width * height) as usize),
        hdr: None,
    }
}

/// Asserts that `frame` looks like the stored picture `name`.
pub fn looks_like(frame: &Picture, name: &str) {
    compare(frame, name, MEAN_TOLERANCE, DIFFERENT_PIXELS, true);
}

/// Asserts that `frame`, read back from an export, looks like the stored
/// picture `name`. The frame has been through an encoder once more than
/// the stored picture, which smears more of its sharp edges, so both of its
/// limits are looser. It never stores a picture: the
/// stored one is what was drawn, not what an encoder made of it.
pub fn looks_like_once_encoded(frame: &Picture, name: &str) {
    compare(
        frame,
        name,
        ENCODED_MEAN_TOLERANCE,
        ENCODED_DIFFERENT_PIXELS,
        false,
    );
}

/// Asserts that `frame` looks like the stored picture `name`, which
/// another frame is the source of: `UPDATE_PICTURES` never stores this
/// one. For a second way to the same picture (#65).
pub fn looks_like_the_stored(frame: &Picture, name: &str) {
    compare(frame, name, MEAN_TOLERANCE, DIFFERENT_PIXELS, false);
}

fn compare(
    frame: &Picture,
    name: &str,
    mean_tolerance: f64,
    different_pixels: f64,
    may_store: bool,
) {
    assert!(frame.hdr.is_none(), "a frame is at normal brightness");
    let stored = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/pictures")
        .join(format!("{name}.png"));
    let mut rgba = frame.bgra.clone();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let drawn = image::RgbaImage::from_raw(frame.width, frame.height, rgba).unwrap();
    if may_store && std::env::var_os("UPDATE_PICTURES").is_some() {
        drawn.save(&stored).unwrap();
        return;
    }
    let expected = image::open(&stored)
        .unwrap_or_else(|e| panic!("no stored picture {}: {e}", stored.display()))
        .into_rgba8();
    assert_eq!(
        drawn.dimensions(),
        expected.dimensions(),
        "{name}: the frame's size"
    );
    let mut sum = 0u64;
    let mut different = 0u64;
    for (a, b) in drawn.pixels().zip(expected.pixels()) {
        let apart = [0, 1, 2, 3].map(|i| a.0[i].abs_diff(b.0[i]));
        sum += apart.iter().map(|&d| u64::from(d)).sum::<u64>();
        different += u64::from(apart.iter().any(|&d| d > PIXEL_TOLERANCE));
    }
    let pixels = u64::from(frame.width) * u64::from(frame.height);
    let mean = sum as f64 / (pixels * 4) as f64;
    let share = different as f64 / pixels as f64;
    if mean > mean_tolerance || share > different_pixels {
        // Kept for a look, beside the test programs.
        let seen = std::env::temp_dir().join(format!("recorder-render-{name}.png"));
        let _ = drawn.save(&seen);
        panic!(
            "{name}: the frame is not the stored picture (mean difference {mean:.2}, \
             {:.1}% of pixels different); the frame is in {}",
            share * 100.0,
            seen.display()
        );
    }
}

/// The picture the preview's player hands its renderer for the edit time
/// `at`: decoded from the edit's parts, not yet drawn.
pub fn decoded(edit: &Edit, at: Duration) -> Picture {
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
