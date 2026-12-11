//! Transitions: the frames around a cut, in the preview and in the
//! export.
//!
//! The video is one second of red, one of green and one of blue; the edit
//! drops the green, so its one cut joins red and blue at one second. What
//! a frame must show is worked out here from the two colours, and the
//! preview and the export are then held to the same stored pictures.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{colour_at, looks_like, looks_like_once_encoded, renderer};
use recorder_core::edit::transition::{Kind, Transition};
use recorder_core::edit::{Edit, Part};
use recorder_media::testing::{TestCodec, TestFile, TestPicture, TestVideo};
use recorder_media::{DecodeOptions, Decoded, PartsDecoder, Picture};
use recorder_render::{EditCanvas, EditFrames, Exported, ShownEdit, Size, export};
use tempfile::TempDir;

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
/// A time in the picture that starts 0.9 s in: a third of the way through
/// a transition of 0.6 s around the cut at 1 s. The part that ends still
/// plays.
const BEFORE: Duration = Duration::from_millis(910);
/// A time in the picture that starts 1.1 s in: two thirds through. The
/// part that starts plays.
const AFTER: Duration = Duration::from_millis(1110);

/// Three seconds: red, green, blue.
fn colours() -> TestFile {
    TestVideo {
        seconds: 3,
        sound_tracks: 0,
        shows: TestPicture::Colours,
        ..TestVideo::new(TestCodec::H264)
    }
    .make()
}

/// The edit of `video` without its green second, with `kind` on the cut.
fn cut(video: &Path, kind: Option<Kind>) -> Edit {
    let length = recorder_media::open(video).unwrap().facts().length;
    let mut edit = Edit::of(video, length);
    assert!(edit.split(1.0) && edit.split(2.0));
    assert!(edit.delete(&[1]));
    edit.transit(&[1], kind.map(Transition::new));
    edit
}

/// What a kind's stored pictures are called.
fn word(kind: Kind) -> &'static str {
    match kind {
        Kind::Fade => "fade",
        Kind::ThroughBlack => "through-black",
        Kind::Wipe => "wipe",
        Kind::Slide => "slide",
    }
}

fn stored(kind: Kind, when: &str) -> String {
    format!("cut-{}-{when}-320x240", word(kind))
}

/// `share` of the way from one colour to another.
fn between(from: [u8; 3], to: [u8; 3], share: f64) -> [u8; 3] {
    [0, 1, 2].map(|i| (f64::from(from[i]) + (f64::from(to[i]) - f64::from(from[i])) * share) as u8)
}

/// Asserts that the frame has `colour` at a place, given as shares of its
/// width and height. An encoder and a decoder leave a flat colour a few
/// levels off.
#[track_caller]
fn shows(frame: &Picture, x: f64, y: f64, colour: [u8; 3]) {
    let at = (
        (f64::from(frame.width) * x) as u32,
        (f64::from(frame.height) * y) as u32,
    );
    let seen = colour_at(frame, at.0, at.1);
    let apart = [0, 1, 2].map(|i| seen[i].abs_diff(colour[i]));
    assert!(
        apart.iter().all(|apart| *apart <= 12),
        "{seen:?} at {x}, {y}, not {colour:?}"
    );
}

/// What a frame of each kind must show a third of the way through
/// (`BEFORE`) and two thirds through (`AFTER`), on the left, in the
/// middle and on the right.
fn expected(kind: Kind, share: f64) -> [[u8; 3]; 3] {
    match kind {
        Kind::Fade => [between(RED, BLUE, share); 3],
        // Red down to black by the cut, then blue up from it.
        Kind::ThroughBlack if share < 0.5 => [between(RED, [0; 3], share * 2.0); 3],
        Kind::ThroughBlack => [between([0; 3], BLUE, share * 2.0 - 1.0); 3],
        // Blue is uncovered from the left as far as the transition has
        // come.
        Kind::Wipe if share < 0.5 => [BLUE, RED, RED],
        Kind::Wipe => [BLUE, BLUE, RED],
        // Blue comes in from the right by as much.
        Kind::Slide if share < 0.5 => [RED, RED, BLUE],
        Kind::Slide => [RED, BLUE, BLUE],
    }
}

#[track_caller]
fn shows_the_transition(frame: &Picture, kind: Kind, share: f64) {
    let [left, middle, right] = expected(kind, share);
    for y in [0.1, 0.5, 0.9] {
        shows(frame, 0.1, y, left);
        shows(frame, 0.5, y, middle);
        shows(frame, 0.9, y, right);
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

/// A picture made by hand, 64 by 48: yellow on its left half, white on
/// its right.
fn halves(starts: Duration) -> Picture {
    let (width, height) = (64u32, 48u32);
    let mut bgra = Vec::new();
    for _ in 0..height {
        for x in 0..width {
            let blue = if x < width / 2 { 0 } else { 255 };
            bgra.extend([blue, 255, 255, 255]);
        }
    }
    Picture {
        at: starts,
        starts,
        width,
        height,
        bgra,
        hdr: None,
    }
}

#[test]
fn each_kind_mixes_the_two_parts_around_the_cut() {
    let file = colours();
    for kind in Kind::ALL {
        let edit = cut(file.path(), Some(kind));
        let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
        let size = frames.size();

        let before = frames.frame(BEFORE, size).unwrap();
        let after = frames.frame(AFTER, size).unwrap();

        shows_the_transition(&before, kind, 1.0 / 3.0);
        shows_the_transition(&after, kind, 2.0 / 3.0);
        looks_like(&before, &stored(kind, "before"));
        looks_like(&after, &stored(kind, "after"));
    }
}

#[test]
fn outside_its_transition_a_part_shows_alone() {
    let file = colours();
    for kind in Kind::ALL {
        let edit = cut(file.path(), Some(kind));
        let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
        let size = frames.size();

        // The transition runs from 0.7 s to 1.3 s.
        for (at, colour) in [(0, RED), (680, RED), (1320, BLUE), (1900, BLUE)] {
            let frame = frames.frame(Duration::from_millis(at), size).unwrap();
            for x in [0.1, 0.5, 0.9] {
                shows(&frame, x, 0.5, colour);
            }
        }
    }
}

#[test]
fn a_cut_without_a_transition_jumps() {
    let file = colours();
    let edit = cut(file.path(), None);
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = frames.size();

    let before = frames.frame(BEFORE, size).unwrap();
    let after = frames.frame(AFTER, size).unwrap();

    for x in [0.1, 0.5, 0.9] {
        shows(&before, x, 0.5, RED);
        shows(&after, x, 0.5, BLUE);
    }
}

#[test]
fn the_preview_draws_a_transition_as_the_export_does() {
    let file = colours();
    for kind in Kind::ALL {
        let edit = cut(file.path(), Some(kind));
        // What the editor's preview does with each picture of its player.
        let mut preview = EditCanvas::new(&renderer(), ShownEdit::new(edit.clone()));

        for (at, when, share) in [(BEFORE, "before", 1.0 / 3.0), (AFTER, "after", 2.0 / 3.0)] {
            let picture = decoded(&edit, at);
            let own_size = preview.draw(&picture, Size::of(&picture)).unwrap();
            looks_like(&own_size, &stored(kind, when));
            // At the size of a smaller window it is the same frame.
            let small = preview.draw(&picture, Size::new(200, 150)).unwrap();
            assert_eq!(Size::of(&small), Size::new(200, 150));
            shows_the_transition(&small, kind, share);
        }
    }
}

#[test]
fn the_preview_follows_a_transition_as_it_is_changed() {
    let file = colours();
    let shown = ShownEdit::new(cut(file.path(), None));
    let mut preview = EditCanvas::new(&renderer(), shown.clone());
    let picture = decoded(&cut(file.path(), None), BEFORE);
    let size = Size::of(&picture);

    shows(&preview.draw(&picture, size).unwrap(), 0.1, 0.5, RED);
    shown.set(cut(file.path(), Some(Kind::Wipe)));
    looks_like(
        &preview.draw(&picture, size).unwrap(),
        &stored(Kind::Wipe, "before"),
    );
    shown.set(cut(file.path(), Some(Kind::Slide)));
    looks_like(
        &preview.draw(&picture, size).unwrap(),
        &stored(Kind::Slide, "before"),
    );
    shown.set(cut(file.path(), None));
    shows(&preview.draw(&picture, size).unwrap(), 0.1, 0.5, RED);
}

#[test]
fn a_slide_moves_the_picture_and_a_wipe_uncovers_it() {
    let file = colours();
    let (yellow, white) = ([255, 255, 0], [255, 255, 255]);
    // The picture that plays a third of the way through: yellow on the
    // left, white on the right, where the video has red.
    let picture = halves(Duration::from_millis(900));
    let size = Size::new(192, 144);

    let slide = cut(file.path(), Some(Kind::Slide));
    let mut preview = EditCanvas::new(&renderer(), ShownEdit::new(slide));
    let slid = preview.draw(&picture, size).unwrap();
    // The picture has moved a third of the frame to the left: its middle
    // is now a sixth of the way in, and blue follows it in.
    shows(&slid, 0.08, 0.5, yellow);
    shows(&slid, 0.25, 0.5, white);
    shows(&slid, 0.58, 0.5, white);
    shows(&slid, 0.75, 0.5, BLUE);

    let wipe = cut(file.path(), Some(Kind::Wipe));
    let mut preview = EditCanvas::new(&renderer(), ShownEdit::new(wipe));
    let wiped = preview.draw(&picture, size).unwrap();
    // The picture stays where it is, and blue covers its left third.
    shows(&wiped, 0.25, 0.5, BLUE);
    shows(&wiped, 0.42, 0.5, yellow);
    shows(&wiped, 0.58, 0.5, white);
    shows(&wiped, 0.9, 0.5, white);
}

#[test]
fn an_export_holds_the_transitions_the_preview_showed() {
    let made = colours();
    let folder = TempDir::new().unwrap();
    for kind in Kind::ALL {
        let video = folder.path().join(format!("{}.mp4", word(kind)));
        std::fs::copy(made.path(), &video).unwrap();
        let edit = cut(&video, Some(kind));

        let exported = export(&renderer(), &edit, &mut |_| {}, &|| false).unwrap();

        let Exported::Whole { file, copied } = exported else {
            panic!("the export was cancelled");
        };
        assert!(!copied, "an edit with a transition is drawn, not copied");
        let length = recorder_media::open(&file).unwrap().facts().length;
        assert!(
            length.abs_diff(Duration::from_secs(2)) < Duration::from_millis(100),
            "a transition changes no time: {length:?}"
        );
        let written = Edit::of(&file, length);
        looks_like_once_encoded(&decoded(&written, BEFORE), &stored(kind, "before"));
        looks_like_once_encoded(&decoded(&written, AFTER), &stored(kind, "after"));
        shows(
            &decoded(&written, Duration::from_millis(500)),
            0.5,
            0.5,
            RED,
        );
        shows(
            &decoded(&written, Duration::from_millis(1500)),
            0.5,
            0.5,
            BLUE,
        );
    }
}

/// How much there is to read in the top left corner of a frame of 320 by
/// 240, where a test video of words has its clock: the mean step in
/// brightness from each pixel to the next one along its row.
fn detail_of_the_clock(frame: &Picture) -> f64 {
    let light = |x, y| {
        let [r, g, b] = colour_at(frame, x, y);
        (u32::from(r) + u32::from(g) + u32::from(b)) as f64 / 3.0
    };
    let (mut sum, mut steps) = (0.0, 0.0);
    for y in 4..36 {
        for x in 4..99 {
            sum += (light(x, y) - light(x + 1, y)).abs();
            steps += 1.0;
        }
    }
    sum / steps
}

#[test]
fn a_still_hides_what_its_blur_hides() {
    let file = TestVideo {
        shows: TestPicture::Words,
        seconds: 2,
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let length = recorder_media::open(file.path()).unwrap().facts().length;
    let mut edit = Edit::of(file.path(), length);
    assert!(edit.split(1.0));
    edit.transit(&[1], Some(Transition::new(Kind::Fade)));
    let mut unblurred = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    // The clock, over both parts.
    let clock = recorder_core::edit::Area {
        left: 0.0,
        top: 0.0,
        width: 0.34,
        height: 0.17,
    };
    assert!(edit.add_blur(0.0, clock).is_some());
    let mut blurred = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = blurred.size();

    // A third of the way through, the first picture of the part that
    // starts stands in for it; on either side of the cut.
    for at in [BEFORE, AFTER] {
        let seen = detail_of_the_clock(&unblurred.frame(at, size).unwrap());
        let hidden = detail_of_the_clock(&blurred.frame(at, size).unwrap());
        assert!(seen > 5.0, "the clock can be read without a blur: {seen}");
        assert!(hidden < 1.5, "the clock is hidden under its blur: {hidden}");
    }
}

#[test]
fn a_still_is_in_the_colours_of_its_own_part() {
    use recorder_core::edit::colours::{Colours, Slider};

    let file = colours();
    let mut edit = cut(file.path(), Some(Kind::Fade));
    // The blue part, with no colour left in it.
    edit.parts[1].colours = Some(Colours::default().with_slider(Slider::Saturation, -1.0));
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = frames.size();

    // A third of the way through, the red part still plays and the
    // blue part's first picture stands in for it: grey, so the mix has
    // some green, which neither red nor blue has.
    let before = frames.frame(BEFORE, size).unwrap();
    let [red, green, _] = colour_at(&before, 160, 120);
    assert!(
        green > 5,
        "the still is grey: {:?}",
        colour_at(&before, 160, 120)
    );
    assert!(red > 150, "the red part plays as it is: {red}");
}

/// A text over both sides of a cut (#65) is laid over the still too, so
/// it stays whole while the pictures under it are mixed.
#[test]
fn a_text_over_both_sides_of_a_cut_stays_whole_through_its_transition() {
    use recorder_core::edit::text::{Place, Style};

    let file = colours();
    let mut edit = cut(file.path(), Some(Kind::Fade));
    let place = edit.add_text(0.0);
    let text = &mut edit.texts[place];
    text.words = "GG".to_string();
    text.size = 0.3;
    text.style = Style::Plain;
    text.place = Place::Middle;
    let mut preview = EditCanvas::new(&renderer(), ShownEdit::new(edit.clone()));

    for at in [BEFORE, AFTER] {
        let frame = preview
            .draw(&decoded(&edit, at), Size::new(320, 240))
            .unwrap();
        let white = (0..frame.height)
            .flat_map(|y| (0..frame.width).map(move |x| (x, y)))
            .filter(|&(x, y)| colour_at(&frame, x, y).iter().all(|c| *c > 240))
            .count();
        assert!(white > 200, "{white} white pixels at {at:?}");
    }
}
