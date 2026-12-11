//! Drawing the frames of an edit.

mod common;

use std::time::Duration;

use common::{bars, colour_at, looks_like, renderer};
use recorder_core::edit::Edit;
use recorder_media::testing::{COLOURS, TestCodec, TestFile, TestVideo};
use recorder_render::{EditFrames, Size};

/// The untouched edit of a test video.
fn whole(file: &TestFile) -> Edit {
    let length = recorder_media::open(file.path()).unwrap().facts().length;
    Edit::of(file.path(), length)
}

fn nearest(colour: [u8; 3]) -> [u8; 3] {
    colour.map(|v| if v > 128 { 255 } else { 0 })
}

#[test]
fn the_frame_of_an_edit_is_its_videos_picture_at_the_output_size() {
    let file = bars(false);
    let mut frames = EditFrames::open(&renderer(), &whole(&file), u32::MAX).unwrap();

    assert_eq!(frames.size(), Size::new(320, 240));
    // The same call draws the export's frame, at the video's own size,
    // and the preview's, at whatever size the window has room for.
    let export = frames.frame(Duration::ZERO, frames.size()).unwrap();
    let preview = frames.frame(Duration::ZERO, Size::new(200, 150)).unwrap();

    looks_like(&export, "bars-320x240");
    assert_eq!(Size::of(&preview), Size::new(200, 150));
    looks_like(&preview, "bars-200x150");
}

#[test]
fn a_frame_is_the_one_on_show_at_the_time_asked_for() {
    // Red for the first second, green for the second, blue for the third.
    let file = TestVideo {
        seconds: 3,
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let mut frames = EditFrames::open(&renderer(), &whole(&file), u32::MAX).unwrap();
    let size = Size::new(32, 24);
    let mut colour = |at: Duration| {
        let frame = frames.frame(at, size).unwrap();
        (nearest(colour_at(&frame, 16, 12)), frame.starts)
    };
    let picture = Duration::from_nanos(1_000_000_000 / 30);

    // In order, as an export asks: every picture of the video in turn.
    for number in 0..90u32 {
        let (shown, starts) = colour(picture * number + picture / 2);
        assert_eq!(shown, COLOURS[(number / 30) as usize], "picture {number}");
        let expected = picture * number;
        assert!(
            starts.abs_diff(expected) < Duration::from_millis(1),
            "picture {number} starts at {starts:?}"
        );
    }
    // And out of order, as a hand on the seek bar asks.
    assert_eq!(colour(Duration::from_millis(500)).0, COLOURS[0]);
    assert_eq!(colour(Duration::from_millis(2500)).0, COLOURS[2]);
    assert_eq!(colour(Duration::from_millis(1500)).0, COLOURS[1]);
    assert_eq!(colour(Duration::from_millis(1499)).0, COLOURS[1]);
    // Past the end is the last frame.
    assert_eq!(colour(Duration::from_secs(60)).0, COLOURS[2]);
}

#[test]
fn an_hdr_edit_is_drawn_at_normal_brightness() {
    let file = bars(true);
    let mut frames = EditFrames::open(&renderer(), &whole(&file), u32::MAX).unwrap();

    let frame = frames.frame(Duration::ZERO, frames.size()).unwrap();

    assert_eq!(frame.hdr, None);
    looks_like(&frame, "hdr-bars-320x240");
}

#[test]
fn a_file_that_is_not_a_video_cannot_be_opened_as_an_edit() {
    let edit = Edit::of(
        std::path::Path::new("no such video.mp4"),
        Duration::from_secs(1),
    );

    assert!(EditFrames::open(&renderer(), &edit, u32::MAX).is_err());
}

#[test]
fn the_frames_of_a_cut_edit_are_its_parts_one_after_another() {
    // Red, green, blue, red: the edit keeps the second half of the green
    // second and the first half of the last red one.
    let file = TestVideo {
        seconds: 4,
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let mut edit = whole(&file);
    for cut in [1.5, 2.0, 3.0, 3.5] {
        assert!(edit.split(cut));
    }
    assert!(edit.delete(&[0, 2, 4]));
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = Size::new(32, 24);
    let picture = Duration::from_nanos(1_000_000_000 / 30);

    assert_eq!(frames.length(), Duration::from_secs(1));
    // In order, as an export asks.
    for number in 0..30u32 {
        let frame = frames.frame(picture * number + picture / 2, size).unwrap();
        let expected = if number < 15 { COLOURS[1] } else { COLOURS[0] };
        assert_eq!(
            nearest(colour_at(&frame, 16, 12)),
            expected,
            "frame {number}"
        );
        assert!(
            frame.starts.abs_diff(picture * number) < Duration::from_millis(1),
            "frame {number} starts at {:?}",
            frame.starts
        );
    }
    // And out of order, on each side of the cut.
    let mut colour = |millis: u64| {
        let frame = frames.frame(Duration::from_millis(millis), size).unwrap();
        nearest(colour_at(&frame, 16, 12))
    };
    assert_eq!(colour(499), COLOURS[1]);
    assert_eq!(colour(500), COLOURS[0]);
    assert_eq!(colour(100), COLOURS[1]);
    assert_eq!(colour(5000), COLOURS[0]);
}
