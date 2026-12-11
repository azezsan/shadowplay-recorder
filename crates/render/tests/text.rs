//! Text over the video: drawn by the renderer, and so the same in the
//! preview and in an export.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{bars, colour_at, flat, looks_like, looks_like_the_stored, renderer};
use recorder_core::edit::Edit;
use recorder_core::edit::text::{Colour, Font, Motion, Place, Shown, Style, Text};
use recorder_media::testing::{TestCodec, TestPicture, TestVideo};
use recorder_media::{DecodeOptions, Decoded, Picture};
use recorder_render::{EditFrames, Exported, Size, export};
use tempfile::TempDir;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;
/// The colour of the picture the texts are drawn over.
const BEHIND: [u8; 3] = [40, 60, 90];

/// "GG" in plain white letters a third of the picture high, in the
/// middle.
fn gg() -> Text {
    Text {
        words: "GG".to_string(),
        size: 0.3,
        style: Style::Plain,
        place: Place::Middle,
        ..Text::default()
    }
}

/// `text` as it shows when no motion is on its way.
fn still(text: &Text) -> Shown<'_> {
    Shown {
        text,
        place: 0,
        opacity: 1.0,
        down: 0.0,
        scale: 1.0,
    }
}

/// A frame of the flat picture with `shown` over it.
fn frame_with(shown: &[Shown]) -> Picture {
    let picture = flat(WIDTH, HEIGHT, BEHIND);
    renderer()
        .canvas()
        .draw_with(&picture, Size::new(WIDTH, HEIGHT), shown)
        .unwrap()
}

fn frame_of(text: &Text) -> Picture {
    frame_with(&[still(text)])
}

/// The box around every pixel of `frame` that is not the picture behind:
/// left, top, right, bottom, the last two one past the ink.
fn ink(frame: &Picture) -> (u32, u32, u32, u32) {
    ink_over(frame, BEHIND)
}

/// The same over a picture of the colour `behind`, with room for what an
/// encoder does to a flat colour.
fn ink_over(frame: &Picture, behind: [u8; 3]) -> (u32, u32, u32, u32) {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for y in 0..frame.height {
        for x in 0..frame.width {
            let colour = colour_at(frame, x, y);
            if (0..3).all(|i| colour[i].abs_diff(behind[i]) <= 12) {
                continue;
            }
            let (l, t, r, b) = found.unwrap_or((x, y, x + 1, y + 1));
            found = Some((l.min(x), t.min(y), r.max(x + 1), b.max(y + 1)));
        }
    }
    found.expect("something drawn over the picture")
}

/// The pixel of `frame` nearest to white, as its lowest colour value.
fn whitest(frame: &Picture) -> u8 {
    let mut whitest = 0;
    for y in 0..frame.height {
        for x in 0..frame.width {
            whitest = whitest.max(*colour_at(frame, x, y).iter().min().unwrap());
        }
    }
    whitest
}

#[test]
fn a_text_is_drawn_over_the_picture_in_its_colour() {
    let frame = frame_of(&gg());

    looks_like(&frame, "text-plain");
    // The letters are in the middle and leave the rest of the picture
    // as it was.
    let (left, top, right, bottom) = ink(&frame);
    assert!(left > 60 && right < 260, "from {left} to {right}");
    assert!(top > 40 && bottom < 140, "from {top} to {bottom}");
    assert!((left + right).abs_diff(WIDTH) <= 4, "{left} to {right}");
    assert!(whitest(&frame) > 250);
    assert_eq!(colour_at(&frame, 5, 5), BEHIND);

    let yellow = Text {
        colour: Colour([255, 214, 10]),
        ..gg()
    };
    let frame = frame_of(&yellow);
    let mut yellowest = [0u8; 3];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let colour = colour_at(&frame, x, y);
            if colour[0] > yellowest[0] {
                yellowest = colour;
            }
        }
    }
    assert_eq!(yellowest, [255, 214, 10]);
}

#[test]
fn a_frame_with_no_text_is_the_picture() {
    let picture = flat(WIDTH, HEIGHT, BEHIND);
    let size = Size::new(WIDTH, HEIGHT);
    let mut canvas = renderer().canvas();

    let plain = canvas.draw(&picture, size).unwrap();
    let with_none = canvas.draw_with(&picture, size, &[]).unwrap();

    assert_eq!(plain.bgra, with_none.bgra);
}

#[test]
fn each_style_sets_the_letters_off_in_its_own_way() {
    for style in Style::ALL {
        let text = Text { style, ..gg() };
        let name = format!("text-{}", style.name().to_lowercase());

        looks_like(&frame_of(&text), &name);
    }
    // A box, a shadow and an outline all reach further than the letters.
    let width = |style| {
        let (left, _, right, _) = ink(&frame_of(&Text { style, ..gg() }));
        right - left
    };
    let plain = width(Style::Plain);
    for style in [Style::Box, Style::Shadow, Style::Outline] {
        assert!(width(style) > plain, "{style:?}");
    }
}

#[test]
fn each_font_draws_its_own_letters() {
    let mut frames: Vec<Picture> = Vec::new();
    for font in Font::ALL {
        let text = Text {
            words: "Nice shot".to_string(),
            size: 0.2,
            font,
            ..gg()
        };
        let frame = frame_of(&text);
        let name = format!("text-font-{}", font.name().to_lowercase().replace(' ', "-"));

        looks_like(&frame, &name);
        assert!(
            frames.iter().all(|other| other.bgra != frame.bgra),
            "{font:?} looks like another font"
        );
        frames.push(frame);
    }
}

#[test]
fn a_text_sits_at_the_top_in_the_middle_or_at_the_bottom() {
    let rows = |place| {
        let text = Text {
            size: 0.15,
            place,
            ..gg()
        };
        let (_, top, _, bottom) = ink(&frame_of(&text));
        (top, bottom)
    };

    let (top, bottom) = rows(Place::Top);
    assert!(top >= 10 && bottom <= 60, "top: {top} to {bottom}");
    let (top, bottom) = rows(Place::Middle);
    assert!(top >= 65 && bottom <= 115, "middle: {top} to {bottom}");
    let (top, bottom) = rows(Place::Bottom);
    assert!(top >= 120 && bottom <= 170, "bottom: {top} to {bottom}");
}

#[test]
fn long_words_wrap_inside_the_picture() {
    let text = Text {
        words: "That was the best round we ever played".to_string(),
        size: 0.15,
        ..gg()
    };

    let frame = frame_of(&text);

    looks_like(&frame, "text-wrapped");
    let (left, top, right, bottom) = ink(&frame);
    assert!(left >= 8 && right <= WIDTH - 8, "from {left} to {right}");
    // More than one line of letters 27 pixels high.
    assert!(bottom - top > 50, "from {top} to {bottom}");
}

#[test]
fn a_motion_fades_moves_and_sizes_the_text() {
    let text = gg();
    let (left, top, right, bottom) = ink(&frame_of(&text));

    // Half there: white letters over the picture come out half-way
    // between the two.
    let faded = frame_with(&[Shown {
        opacity: 0.5,
        ..still(&text)
    }]);
    let expected = (255 + u16::from(BEHIND[0])) / 2;
    assert!(u16::from(whitest(&faded)).abs_diff(expected) <= 3);

    // Down by a tenth of the picture's height.
    let lower = frame_with(&[Shown {
        down: 0.1,
        ..still(&text)
    }]);
    let moved = ink(&lower);
    assert!(moved.1.abs_diff(top + 18) <= 1 && moved.3.abs_diff(bottom + 18) <= 1);
    assert!(moved.0.abs_diff(left) <= 1 && moved.2.abs_diff(right) <= 1);

    // At half its size, about its own middle.
    let smaller = frame_with(&[Shown {
        scale: 0.5,
        ..still(&text)
    }]);
    let sized = ink(&smaller);
    assert!((sized.2 - sized.0).abs_diff((right - left) / 2) <= 2);
    assert!((sized.0 + sized.2).abs_diff(left + right) <= 2);
    assert!((sized.1 + sized.3).abs_diff(top + bottom) <= 2);

    // Not there at all.
    let gone = frame_with(&[Shown {
        opacity: 0.0,
        ..still(&text)
    }]);
    assert_eq!(gone.bgra, flat(WIDTH, HEIGHT, BEHIND).bgra);
}

#[test]
fn a_later_text_is_drawn_over_an_earlier_one() {
    let under = Text {
        colour: Colour([255, 59, 48]),
        ..gg()
    };
    let over = gg();

    let frame = frame_with(&[
        still(&under),
        Shown {
            place: 1,
            ..still(&over)
        },
    ]);

    // Both sit in the same place, so only the white one shows, with at
    // most a rim of the red one.
    assert!(whitest(&frame) > 250);
    assert_eq!(ink(&frame), ink(&frame_of(&over)));
}

// ---- The preview and the export ----

/// The edit of the colour bars with a text over all of it.
fn bars_with_text(video: &Path) -> Edit {
    let length = recorder_media::open(video).unwrap().facts().length;
    let mut edit = Edit::of(video, length);
    let place = edit.add_text(0.0);
    edit.texts[place] = Text {
        words: "Clutch".to_string(),
        size: 0.2,
        style: Style::Outline,
        colour: Colour([255, 214, 10]),
        ..edit.texts[place].clone()
    };
    edit
}

#[test]
fn a_text_looks_the_same_in_the_preview_and_in_the_export() {
    // Grey, so that what an encoder does to the edge between two colours
    // is not what is measured.
    let file = TestVideo {
        shows: TestPicture::Flat([70, 70, 70]),
        seconds: 1,
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("grey.mp4");
    std::fs::copy(file.path(), &video).unwrap();
    let mut edit = bars_with_text(&video);
    edit.texts[0].colour = Colour::WHITE;
    edit.texts[0].motion_in = Motion::Pop;
    edit.texts[0].motion_out = Motion::Slide;
    let middle = Duration::from_millis(500);

    // The preview: the frame at the video's own size, and at the size a
    // small window has room for.
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let preview = frames.frame(middle, Size::new(320, 240)).unwrap();
    looks_like(&preview, "text-over-grey-320x240");
    let small = frames.frame(middle, Size::new(200, 150)).unwrap();
    looks_like(&small, "text-over-grey-200x150");

    // The export: the pictures of the file that was written.
    let exported = export(&renderer(), &edit, &mut |_| {}, &|| false).unwrap();
    let Exported::Whole { file, copied } = exported else {
        panic!("the export was cancelled");
    };
    assert!(!copied, "an edit with a text is drawn, not copied");
    let mut decoder = recorder_media::open(&file)
        .unwrap()
        .decoder(DecodeOptions::default())
        .unwrap();
    let mut pictures = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            pictures.push(picture);
        }
    }
    assert_eq!(pictures.len(), 30);
    looks_like_the_stored(&pictures[15], "text-over-grey-320x240");
    // Its motion is in the file too: the text is still small three
    // pictures in, and lower three before the end.
    let (left, top, right, bottom) = ink_over(&pictures[15], [70, 70, 70]);
    let arriving = ink_over(&pictures[3], [70, 70, 70]);
    assert!(arriving.2 - arriving.0 < right - left - 6, "{arriving:?}");
    let leaving = ink_over(&pictures[27], [70, 70, 70]);
    assert!(leaving.1 > top && leaving.3 > bottom, "{leaving:?}");
}

#[test]
fn a_text_shows_only_while_its_time_lasts_and_moves_in() {
    let file = bars(false);
    let mut edit = bars_with_text(file.path());
    // From a third of a second in, to two thirds.
    edit.texts[0].start = 1.0 / 3.0;
    edit.texts[0].end = 2.0 / 3.0;
    edit.texts[0].motion_in = Motion::Fade;
    // Over the bars the text is stored at two sizes.
    let mut whole = EditFrames::open(&renderer(), &bars_with_text(file.path()), u32::MAX).unwrap();
    let at_size = |frames: &mut EditFrames, w, h| frames.frame(Duration::ZERO, Size::new(w, h));
    looks_like(
        &at_size(&mut whole, 320, 240).unwrap(),
        "text-over-bars-320x240",
    );
    looks_like(
        &at_size(&mut whole, 200, 150).unwrap(),
        "text-over-bars-200x150",
    );

    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let size = Size::new(320, 240);
    let mut frame = |seconds: f64| {
        frames
            .frame(Duration::from_secs_f64(seconds), size)
            .unwrap()
    };

    looks_like_the_stored(&frame(0.1), "bars-320x240");
    looks_like_the_stored(&frame(0.5), "text-over-bars-320x240");
    looks_like_the_stored(&frame(0.9), "bars-320x240");
    // On its way in it is neither gone nor all there.
    let arriving = frame(1.0 / 3.0 + 0.11);
    let (gone, there) = (frame(0.1), frame(0.5));
    let apart = |a: &Picture, b: &Picture| -> u64 {
        let pairs = a.bgra.iter().zip(&b.bgra);
        pairs.map(|(a, b)| u64::from(a.abs_diff(*b))).sum()
    };
    let whole = apart(&gone, &there);
    let (from_gone, from_there) = (apart(&arriving, &gone), apart(&arriving, &there));
    assert!(from_gone > whole / 8 && from_there > whole / 8);
}

/// A text keeps the colour it was given over a picture in a look (#68):
/// the look changes the picture under it, not the letters.
#[test]
fn a_text_keeps_its_colour_over_a_picture_in_a_look() {
    use recorder_core::edit::Area;
    use recorder_core::edit::colours::{Colours, Look};

    let text = Text {
        colour: Colour([255, 214, 10]),
        ..gg()
    };
    let picture = flat(WIDTH, HEIGHT, BEHIND);
    let noir = Colours::default()
        .with_look(Some(Look::Noir))
        .with_strength(1.0);
    let frame = renderer()
        .canvas()
        .draw_dressed(
            &picture,
            Area::WHOLE,
            &[],
            &noir,
            Size::new(WIDTH, HEIGHT),
            &[still(&text)],
            &[],
        )
        .unwrap();

    // The picture went grey; the middle of a letter is still yellow.
    let corner = colour_at(&frame, 2, 2);
    assert!(corner[0].abs_diff(corner[2]) <= 3, "{corner:?}");
    let (left, top, right, bottom) = ink_over(&frame, corner);
    let yellow = (left..right)
        .flat_map(|x| (top..bottom).map(move |y| (x, y)))
        .map(|(x, y)| colour_at(&frame, x, y))
        .filter(|c| c[0] > 240 && c[1] > 200 && c[2] < 30)
        .count();
    assert!(yellow > 100, "{yellow} yellow pixels");
}
