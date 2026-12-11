//! A screenshot's edit (#72): cropped, drawn on, written on, blurred and
//! coloured by the same draw that dresses a video's frame.
//!
//! The "screenshot" is the first picture of a short test video, so it is
//! made when the tests run. What a picture edit adds (the crop and the
//! marks) is held to stored pictures; what it shares with a video's edit
//! (text, blur, colours) is held to the very bytes `Canvas::draw_dressed`
//! gives for the same things.

mod common;

use std::path::Path;

use common::{bars, colour_at, first_picture, flat, looks_like, renderer};
use recorder_core::edit::Area;
use recorder_core::edit::colours::{Chosen, Colours, Look};
use recorder_core::edit::picture::{MARK_COLOUR, PictureEdit, Shape, ShapeMark, pen_line};
use recorder_core::edit::text::{Shown, Style, Text};
use recorder_media::Picture;
use recorder_render::{PictureCanvas, Size};

/// A picture of colour bars, 320 by 240, and its untouched edit.
fn screenshot() -> (Picture, PictureEdit) {
    let picture = first_picture(&bars(false));
    let edit = PictureEdit::of(Path::new("bars.png"), picture.width, picture.height);
    (picture, edit)
}

/// A room larger than any picture here: what saving asks for.
const ANY: Size = Size {
    width: 4096,
    height: 4096,
};

#[test]
fn an_untouched_picture_is_drawn_as_it_is() {
    let (picture, edit) = screenshot();
    let drawn = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, ANY)
        .unwrap();
    assert_eq!((drawn.width, drawn.height), (320, 240));
    looks_like(&drawn, "bars-320x240");
}

#[test]
fn a_crop_keeps_exactly_that_part_of_the_picture() {
    let (picture, mut edit) = screenshot();
    let whole = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, ANY)
        .unwrap();
    edit.crop_to(Shape::Square);

    let cropped = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, ANY)
        .unwrap();

    assert_eq!((cropped.width, cropped.height), (240, 240));
    // 40 pixels are cut from each side.
    for (x, y) in [(0, 0), (120, 120), (239, 239), (10, 200)] {
        assert_eq!(colour_at(&cropped, x, y), colour_at(&whole, x + 40, y));
    }
}

#[test]
fn a_picture_is_drawn_no_larger_than_the_room_given() {
    let (picture, mut edit) = screenshot();
    edit.crop_to(Shape::Tall);
    let drawn = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, Size::new(100, 100))
        .unwrap();
    // 135 by 240, kept in shape.
    assert_eq!((drawn.width, drawn.height), (56, 100));
}

#[test]
fn text_blur_and_colours_are_drawn_as_on_a_video() {
    let (picture, mut edit) = screenshot();
    let blur = Area {
        left: 0.1,
        top: 0.2,
        width: 0.3,
        height: 0.3,
    };
    edit.add_blur(blur);
    let colours = Colours {
        look: Some(Chosen {
            look: Look::Sepia,
            strength: 0.8,
        }),
        contrast: 0.3,
        ..Colours::default()
    };
    edit.set_colours(colours);
    let place = edit.add_text();
    edit.texts[place].words = "GG".into();
    edit.texts[place].style = Style::Outline;
    let text: Text = edit.texts[place].clone();

    let as_a_picture = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, ANY)
        .unwrap();
    let shown = Shown {
        text: &text,
        place: 0,
        opacity: 1.0,
        down: 0.0,
        scale: 1.0,
    };
    let as_a_video_frame = renderer()
        .canvas()
        .draw_dressed(
            &picture,
            Area::WHOLE,
            &[blur],
            &colours,
            Size::new(320, 240),
            &[shown],
            &[],
        )
        .unwrap();

    assert!(as_a_picture.bgra == as_a_video_frame.bgra);
}

/// Whether the pixel at `x`, `y` is `colour`, give or take what the
/// smoothing of a line's edge leaves of the grey under it.
fn is(frame: &Picture, x: u32, y: u32, colour: [u8; 3]) -> bool {
    let seen = colour_at(frame, x, y);
    seen.iter().zip(colour).all(|(a, b)| a.abs_diff(b) <= 12)
}

const GREY: [u8; 3] = [128, 128, 128];
const RED: [u8; 3] = [255, 59, 48];
const WHITE: [u8; 3] = [255, 255, 255];

/// A grey picture with one of each mark drawn on it.
fn marked() -> (Picture, PictureEdit) {
    let picture = flat(320, 240, [128, 128, 128]);
    let mut edit = PictureEdit::of(Path::new("grey.png"), 320, 240);
    let arrow = ShapeMark::Arrow.drawn((0.1, 0.9), (0.45, 0.55)).unwrap();
    let circle = ShapeMark::Circle.drawn((0.55, 0.1), (0.95, 0.5)).unwrap();
    let rectangle = ShapeMark::Rectangle.drawn((0.1, 0.1), (0.4, 0.4)).unwrap();
    let pen: Vec<(f64, f64)> = (0..=50)
        .map(|step| {
            let x = 0.55 + 0.4 * f64::from(step) / 50.0;
            (x, 0.75 + 0.1 * (x * 40.0).sin())
        })
        .collect();
    edit.add_mark(arrow, MARK_COLOUR);
    edit.add_mark(circle, MARK_COLOUR);
    edit.add_mark(rectangle, recorder_core::edit::text::Colour::WHITE);
    edit.add_mark(pen_line(&pen).unwrap(), MARK_COLOUR);
    (picture, edit)
}

#[test]
fn a_pen_line_and_each_shape_are_drawn_over_the_picture() {
    let (picture, edit) = marked();
    let drawn = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, ANY)
        .unwrap();

    // The rectangle (32 to 128 across, 24 to 96 down) has a white edge
    // and is grey inside and out.
    assert!(is(&drawn, 80, 24, WHITE));
    assert!(is(&drawn, 32, 60, WHITE));
    assert!(is(&drawn, 80, 60, GREY));
    assert!(is(&drawn, 80, 140, GREY));
    // The circle (176 to 304 across, 24 to 120 down) at its top and its
    // left, and not at its corner.
    assert!(is(&drawn, 240, 24, RED));
    assert!(is(&drawn, 176, 72, RED));
    assert!(is(&drawn, 180, 30, GREY));
    looks_like(&drawn, "picture-marks");
}

#[test]
fn marks_are_cropped_with_the_picture_and_keep_their_thickness() {
    let (picture, mut edit) = marked();
    edit.set_crop(Some(Area {
        left: 0.0,
        top: 0.0,
        width: 0.5,
        height: 0.5,
    }));
    let drawn = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, ANY)
        .unwrap();
    assert_eq!((drawn.width, drawn.height), (160, 120));
    // The rectangle's top edge, where it was on the whole picture, and
    // as thin.
    assert!(is(&drawn, 80, 24, WHITE));
    assert!(is(&drawn, 80, 27, GREY));
    assert!(is(&drawn, 80, 21, GREY));
    looks_like(&drawn, "picture-marks-cropped");
}

#[test]
fn everything_at_once() {
    let (picture, mut edit) = screenshot();
    edit.set_crop(edit.crop_drawn(Shape::Wide, (0.05, 0.1), (0.9, 0.8)));
    edit.add_blur(Area {
        left: 0.5,
        top: 0.5,
        width: 0.3,
        height: 0.3,
    });
    edit.set_colours(Colours {
        look: Some(Chosen {
            look: Look::Noir,
            strength: 1.0,
        }),
        ..Colours::default()
    });
    edit.add_mark(
        ShapeMark::Arrow.drawn((0.2, 0.7), (0.45, 0.45)).unwrap(),
        MARK_COLOUR,
    );
    let place = edit.add_text();
    edit.texts[place].words = "Look here".into();
    edit.texts[place].style = Style::Box;
    edit.texts[place].place = recorder_core::edit::text::Place::Top;

    let drawn = PictureCanvas::new(&renderer())
        .draw(&picture, &edit, ANY)
        .unwrap();

    // The arrow keeps its colour: only the picture is in the look.
    let (width, height) = (f64::from(drawn.width), f64::from(drawn.height));
    let crop = edit.crop.unwrap();
    let on_the_arrow = |share: f64| {
        let (x, y) = (0.2 + 0.25 * share, 0.7 - 0.25 * share);
        (
            ((x - crop.left) / crop.width * width) as u32,
            ((y - crop.top) / crop.height * height) as u32,
        )
    };
    let (x, y) = on_the_arrow(0.5);
    assert!(is(&drawn, x, y, RED), "{:?}", colour_at(&drawn, x, y));
    looks_like(&drawn, "picture-dressed");
}
