//! Drawing a decoded picture into a frame.

mod common;

use common::{bars, colour_at, first_picture, flat, looks_like, renderer};
use recorder_media::HdrSignal;
use recorder_media::testing::{TestCodec, TestPicture, TestVideo};
use recorder_render::Size;

fn close(a: [u8; 3], b: [u8; 3], by: u8) -> bool {
    (0..3).all(|i| a[i].abs_diff(b[i]) <= by)
}

#[test]
fn a_normal_picture_drawn_at_its_own_size_is_unchanged() {
    let file = bars(false);
    let picture = first_picture(&file);

    let frame = renderer()
        .canvas()
        .draw(&picture, Size::of(&picture))
        .unwrap();

    assert_eq!((frame.width, frame.height), (320, 240));
    assert_eq!(frame.hdr, None);
    let most = frame
        .bgra
        .iter()
        .zip(&picture.bgra)
        .map(|(a, b)| a.abs_diff(*b))
        .max();
    assert!(most <= Some(1), "a colour moved by {most:?}");
}

#[test]
fn a_frame_keeps_the_times_of_its_picture() {
    let mut picture = flat(16, 16, [10, 20, 30]);
    picture.at = std::time::Duration::from_millis(700);
    picture.starts = std::time::Duration::from_millis(690);

    let frame = renderer().canvas().draw(&picture, Size::new(8, 8)).unwrap();

    assert_eq!((frame.at, frame.starts), (picture.at, picture.starts));
}

#[test]
fn a_picture_is_drawn_at_the_size_asked_for() {
    let file = bars(false);
    let picture = first_picture(&file);
    let mut canvas = renderer().canvas();

    for (size, name) in [
        (Size::new(160, 120), "bars-160x120"),
        (Size::new(640, 480), "bars-640x480"),
    ] {
        let frame = canvas.draw(&picture, size).unwrap();

        assert_eq!(Size::of(&frame), size);
        assert_eq!(frame.bgra.len(), (size.width * size.height * 4) as usize);
        looks_like(&frame, name);
    }
}

#[test]
fn a_frame_of_another_shape_has_black_beside_the_picture() {
    let picture = flat(40, 40, [200, 100, 50]);
    let mut canvas = renderer().canvas();

    // Wider than the picture: black left and right.
    let wide = canvas.draw(&picture, Size::new(80, 40)).unwrap();
    assert_eq!(colour_at(&wide, 5, 20), [0, 0, 0]);
    assert_eq!(colour_at(&wide, 19, 20), [0, 0, 0]);
    assert_eq!(colour_at(&wide, 20, 20), [200, 100, 50]);
    assert_eq!(colour_at(&wide, 59, 20), [200, 100, 50]);
    assert_eq!(colour_at(&wide, 60, 20), [0, 0, 0]);

    // Taller: black above and below.
    let tall = canvas.draw(&picture, Size::new(20, 60)).unwrap();
    assert_eq!(colour_at(&tall, 10, 19), [0, 0, 0]);
    assert_eq!(colour_at(&tall, 10, 20), [200, 100, 50]);
    assert_eq!(colour_at(&tall, 10, 39), [200, 100, 50]);
    assert_eq!(colour_at(&tall, 10, 40), [0, 0, 0]);
}

#[test]
fn one_canvas_draws_pictures_and_frames_of_changing_sizes() {
    let mut canvas = renderer().canvas();

    let small = canvas
        .draw(&flat(8, 8, [255, 0, 0]), Size::new(4, 4))
        .unwrap();
    let large = canvas
        .draw(&flat(64, 32, [0, 255, 0]), Size::new(128, 64))
        .unwrap();
    // A width whose rows the graphics card pads when it hands them back.
    let odd = canvas
        .draw(&flat(8, 8, [0, 0, 255]), Size::new(33, 7))
        .unwrap();

    assert_eq!(colour_at(&small, 3, 3), [255, 0, 0]);
    assert_eq!(colour_at(&large, 127, 63), [0, 255, 0]);
    assert_eq!(odd.bgra.len(), 33 * 7 * 4);
    assert_eq!(colour_at(&odd, 16, 6), [0, 0, 255]);
}

#[test]
fn a_picture_that_does_not_hold_its_size_is_refused() {
    let mut picture = flat(8, 8, [1, 2, 3]);
    picture.bgra.truncate(100);
    let mut canvas = renderer().canvas();

    assert!(canvas.draw(&picture, Size::new(8, 8)).is_err());
    assert!(
        canvas
            .draw(&flat(8, 8, [1, 2, 3]), Size::new(0, 8))
            .is_err()
    );
    assert!(
        canvas
            .draw(&flat(8, 8, [1, 2, 3]), Size::new(1_000_000, 8))
            .is_err()
    );
}

/// An HDR video of one flat colour, and its first picture drawn.
fn hdr_frame(colour: [u8; 3]) -> [u8; 3] {
    let file = TestVideo {
        hdr: true,
        shows: TestPicture::Flat(colour),
        seconds: 1,
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::Hevc)
    }
    .make();
    let picture = first_picture(&file);
    assert_eq!(picture.hdr, Some(HdrSignal::Pq));
    let frame = renderer()
        .canvas()
        .draw(&picture, Size::of(&picture))
        .unwrap();
    colour_at(&frame, 160, 120)
}

#[test]
fn hdr_paper_white_comes_out_near_the_screens_white() {
    // A PQ signal of 148 in 255 is 203 nits, the brightness HDR gives a
    // white page. Shown as it is, it would be the mid grey that makes an
    // HDR video look washed out. The renderer's curve puts 203 nits at
    // 0.879 of the screen's light, which is 241 as a screen signal:
    //   t = (1 - 0.75) / (1000/203 - 0.75), slope = (1000/203 - 0.75) / 0.25,
    //   0.75 + 0.25 * slope * t / (1 + (slope - 1) * t) = 0.879,
    //   1.055 * 0.879^(1/2.4) - 0.055 = 0.945.
    let shown = hdr_frame([148, 148, 148]);

    assert!(close(shown, [241, 241, 241], 4), "{shown:?}");
}

#[test]
fn hdr_light_below_the_knee_is_as_bright_as_it_was() {
    // A PQ signal of 97 in 255 is 26.1 nits (SMPTE ST 2084): 0.129 of
    // paper white, so 0.129 of the screen's light, which is 100 as a
    // screen signal.
    let shown = hdr_frame([97, 97, 97]);

    assert!(close(shown, [100, 100, 100], 4), "{shown:?}");
}

#[test]
fn the_brightest_hdr_light_is_white_and_black_stays_black() {
    assert!(close(hdr_frame([255, 255, 255]), [255, 255, 255], 2));
    assert!(close(hdr_frame([0, 0, 0]), [0, 0, 0], 2));
}

#[test]
fn an_hdr_colour_keeps_its_hue() {
    // BT.2020's pure red at full signal is outside what a normal screen
    // can show: it comes out as the screen's own full red, not as white
    // and not tinted.
    let shown = hdr_frame([255, 0, 0]);

    assert!(
        shown[0] >= 250 && shown[1] <= 40 && shown[2] <= 40,
        "{shown:?}"
    );
}

#[test]
fn an_hdr_picture_is_brought_down_to_normal_brightness() {
    let file = bars(true);
    let picture = first_picture(&file);
    assert_eq!(picture.hdr, Some(HdrSignal::Pq));

    let frame = renderer()
        .canvas()
        .draw(&picture, Size::of(&picture))
        .unwrap();

    assert_eq!(frame.hdr, None);
    looks_like(&frame, "hdr-bars-320x240");
}

// ---- #45: HLG ----

/// An HLG video of one flat colour, and its first picture drawn.
fn hlg_frame(colour: [u8; 3]) -> [u8; 3] {
    let file = TestVideo {
        hdr: true,
        hlg: true,
        shows: TestPicture::Flat(colour),
        seconds: 1,
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::Hevc)
    }
    .make();
    let picture = first_picture(&file);
    assert_eq!(picture.hdr, Some(HdrSignal::Hlg));
    let frame = renderer()
        .canvas()
        .draw(&picture, Size::of(&picture))
        .unwrap();
    colour_at(&frame, 160, 120)
}

#[test]
fn hlg_paper_white_comes_out_near_the_screens_white() {
    // An HLG signal of three quarters (191 in 255) is 203 nits on a
    // 1000-nit screen (BT.2408's reference white), the same light as PQ's
    // 148, so it is shown the same: 241.
    let shown = hlg_frame([191, 191, 191]);

    assert!(close(shown, [241, 241, 241], 4), "{shown:?}");
}

#[test]
fn hlg_light_below_the_knee_is_as_bright_as_it_was() {
    // An HLG signal of 0.4 (102 in 255) is 0.4^2 / 3 = 0.0533 of the
    // scene's light, shown at 1000 * 0.0533^1.2 = 29.7 nits (BT.2100):
    // 0.146 of paper white, which is 106 as a screen signal.
    let shown = hlg_frame([102, 102, 102]);

    assert!(close(shown, [106, 106, 106], 4), "{shown:?}");
}

#[test]
fn the_brightest_hlg_light_is_white_and_black_stays_black() {
    assert!(close(hlg_frame([255, 255, 255]), [255, 255, 255], 2));
    assert!(close(hlg_frame([0, 0, 0]), [0, 0, 0], 2));
}
