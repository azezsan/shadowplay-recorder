//! Blur in the editor (#69): a box dragged over the picture, its chip
//! moved, trimmed and deleted, seen in the preview and found in the
//! export.

use gpui_kit::{Bounds, Pixels, point, px};
use recorder_media::testing::TestPicture;
use recorder_media::{DecodeOptions, Decoded};

use super::*;
use crate::editor::blur::{CHIPS, DRAWN, HINT, TILE, chip_id, end_id, start_id};

/// The clock in the top left of the test pattern, as shares of the
/// picture: where the box is dragged, and the inside of it that is read.
const CLOCK: ((f32, f32), (f32, f32)) = ((0.0, 0.0), (0.34, 0.17));
const INSIDE: ((f32, f32), (f32, f32)) = ((0.02, 0.02), (0.31, 0.15));

impl Fixture {
    /// Puts a video with a clock written in its top left corner, 320 by
    /// 240 and this many seconds long, in the recordings folder.
    fn put_words(&self, path: &str, seconds: u32) -> PathBuf {
        let video = TestVideo {
            seconds,
            shows: TestPicture::Words,
            ..TestVideo::new(TestCodec::H264)
        };
        let made = video.make();
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(made.path(), &path).unwrap();
        path
    }
}

/// How much there is to read in a stretch of a picture of BGRA bytes:
/// the mean step in brightness from each pixel to the next along its
/// row, in levels of 255. Letters are sharp steps a pixel or two apart.
fn detail(bgra: &[u8], width: usize, height: usize, stretch: ((f32, f32), (f32, f32))) -> f64 {
    let ((left, top), (right, bottom)) = stretch;
    let across = (width as f32 * left) as usize..(width as f32 * right) as usize;
    let down = (height as f32 * top) as usize..(height as f32 * bottom) as usize;
    let light = |x: usize, y: usize| {
        let at = (y * width + x) * 4;
        (f64::from(bgra[at]) + f64::from(bgra[at + 1]) + f64::from(bgra[at + 2])) / 3.0
    };
    let (mut sum, mut steps) = (0.0, 0.0);
    for y in down {
        for x in across.start..across.end - 1 {
            sum += (light(x, y) - light(x + 1, y)).abs();
            steps += 1.0;
        }
    }
    sum / steps
}

/// How much there is to read where the clock is in the picture the
/// preview shows.
fn preview_detail(cx: &mut TestAppContext) -> Option<f64> {
    in_window(cx, |_, cx| {
        let editor = crate::editor::zoom::shown_editor(cx)?;
        let picture = editor
            .read(cx)
            .open
            .as_ref()?
            .playback
            .as_ref()?
            .picture()?;
        let size = picture.size(0);
        let (width, height) = (size.width.0 as usize, size.height.0 as usize);
        Some(detail(picture.as_bytes(0)?, width, height, INSIDE))
    })
}

/// The same in the picture a video file shows at `at`.
fn file_detail(video: &Path, at: Duration) -> f64 {
    let media = recorder_media::open(video).unwrap();
    let mut decoder = media.decoder(DecodeOptions::default()).unwrap();
    let mut shown = None;
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            if picture.starts > at {
                break;
            }
            shown = Some(picture);
        }
    }
    let picture = shown.expect("a picture at that time");
    detail(
        &picture.bgra,
        picture.width as usize,
        picture.height as usize,
        INSIDE,
    )
}

/// Where a 4:3 picture is shown in the preview's area.
fn picture_in_preview(cx: &mut TestAppContext) -> Bounds<Pixels> {
    let area = in_window(cx, |window, _| window.find(PREVIEW).bounds());
    let (width, height) = (area.size.width.as_f32(), area.size.height.as_f32());
    let shown_width = width.min(height * 4. / 3.);
    let shown_height = shown_width * 3. / 4.;
    Bounds::new(
        point(
            area.origin.x + px((width - shown_width) / 2.),
            area.origin.y + px((height - shown_height) / 2.),
        ),
        gpui_kit::size(px(shown_width), px(shown_height)),
    )
}

/// Drags over the preview from one place in the picture to another, each
/// as shares of the picture's width and height.
fn drag_over_the_picture(from: (f32, f32), to: (f32, f32), cx: &mut TestAppContext) {
    let picture = picture_in_preview(cx);
    let place = |(x, y): (f32, f32)| {
        point(
            picture.origin.x + picture.size.width * x,
            picture.origin.y + picture.size.height * y,
        )
    };
    in_window(cx, |window, cx| window.drag(place(from), place(to), cx));
}

/// Drags what has `id` along the timeline by `seconds` of an edit that
/// is `length` seconds long.
fn drag_along(id: ElementId, seconds: f32, length: f32, cx: &mut TestAppContext) {
    let (from, width) = in_window(cx, |window, _| {
        (
            window.find(id).bounds().center(),
            window.find(CHIPS).bounds().size.width,
        )
    });
    let to = point(from.x + width * (seconds / length), from.y);
    in_window(cx, |window, cx| window.drag(from, to, cx));
}

/// What the chips say, in the order of the edit's blurs.
fn chips(cx: &mut TestAppContext) -> Vec<String> {
    let mut said = Vec::new();
    while is_shown(chip_id(said.len()), cx) {
        said.push(label(chip_id(said.len()), cx));
    }
    said
}

fn chip_is_chosen(place: usize, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| {
        window.find(chip_id(place)).selected() == Some(true)
    })
}

/// The editor on a ten-second video, a second in, with a box drawn over
/// the top left of its picture.
fn one_blur(f: &mut Fixture, cx: &mut TestAppContext) -> PathBuf {
    let video = f.put_video("Deadlock/a.mp4", 10);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    press("right", cx);
    click(TILE, cx);
    drag_over_the_picture(CLOCK.0, CLOCK.1, cx);
    video
}

#[gpui_kit::test]
fn the_blur_tile_lets_a_box_be_dragged_over_the_picture(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 10);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    press("right", cx);
    assert_eq!(label(TILE, cx), "Blur");
    assert!(!is_shown(HINT, cx));
    assert!(!is_shown(CHIPS, cx));

    click(TILE, cx);
    assert_eq!(shown(HINT, cx), "Drag a box over what to hide");
    drag_over_the_picture((0.1, 0.1), (0.4, 0.3), cx);

    // The box hides from the playhead for five seconds, and shows as a
    // chip under the parts.
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:01.0 to 0:06.0"]);
    assert!(chip_is_chosen(0, cx));
    assert!(!is_shown(HINT, cx), "one drag is one box");
    assert!(!is_shown(DRAWN, cx));
    // The drag was no click on the preview: nothing plays.
    assert_eq!(label(PLAY, cx), "Play");
    // And the parts are as they were.
    assert_eq!(parts(cx), ["Part 1 of 1, 0:10.0"]);
}

#[gpui_kit::test]
fn a_click_on_the_picture_makes_no_box_and_escape_stops_drawing(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 10);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    click(TILE, cx);

    drag_over_the_picture((0.5, 0.5), (0.501, 0.502), cx);

    assert!(chips(cx).is_empty());
    assert!(is_shown(HINT, cx), "the box is still to be drawn");
    assert_eq!(label(PLAY, cx), "Play");

    press("escape", cx);
    assert!(!is_shown(HINT, cx));
    assert!(is_shown(EDITOR, cx), "Escape never leaves the editor");
    // The tile stops it too.
    click(TILE, cx);
    click(TILE, cx);
    assert!(!is_shown(HINT, cx));
}

#[gpui_kit::test]
fn the_preview_hides_what_is_under_the_box(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_words("Deadlock/words.mp4", 4);
    f.edit(&video, cx);
    until("showed the clock", cx, |cx| {
        preview_detail(cx).is_some_and(|detail| detail > 10.0)
    });

    click(TILE, cx);
    drag_over_the_picture(CLOCK.0, CLOCK.1, cx);

    assert_eq!(chips(cx), ["Blur 1 of 1, 0:00.0 to 0:04.0"]);
    until("hid the clock", cx, |cx| {
        preview_detail(cx).is_some_and(|detail| detail < 1.5)
    });

    // Deleted, the clock is back.
    press("delete", cx);
    assert!(chips(cx).is_empty());
    until("showed the clock again", cx, |cx| {
        preview_detail(cx).is_some_and(|detail| detail > 10.0)
    });
}

#[gpui_kit::test]
fn a_chip_is_moved_by_dragging_it_and_that_is_one_undo_step(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    one_blur(&mut f, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:01.0 to 0:06.0"]);

    drag_along(chip_id(0), 2.0, 10.0, cx);

    assert_eq!(chips(cx), ["Blur 1 of 1, 0:03.0 to 0:08.0"]);
    assert!(chip_is_chosen(0, cx));

    // Dragged past the end, it stops there.
    drag_along(chip_id(0), 4.0, 10.0, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:05.0 to 0:10.0"]);

    press("ctrl-z", cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:03.0 to 0:08.0"]);
    press("ctrl-z", cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:01.0 to 0:06.0"]);
    press("ctrl-z", cx);
    assert!(chips(cx).is_empty());
    press("ctrl-y", cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:01.0 to 0:06.0"]);
}

#[gpui_kit::test]
fn a_chip_is_trimmed_by_dragging_its_edges(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    one_blur(&mut f, cx);

    drag_along(start_id(0), 1.0, 10.0, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:02.0 to 0:06.0"]);

    drag_along(end_id(0), 3.0, 10.0, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:02.0 to 0:09.0"]);

    drag_along(end_id(0), -2.0, 10.0, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:02.0 to 0:07.0"]);
    // An edge dragged past the other stops a tenth of a second short.
    drag_along(start_id(0), 8.0, 10.0, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:06.9 to 0:07.0"]);
}

#[gpui_kit::test]
fn a_click_chooses_a_chip_and_delete_removes_the_chosen_one(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    one_blur(&mut f, cx);
    press("right", cx);
    press("right", cx);
    click(SPLIT, cx);
    assert_eq!(parts(cx).len(), 2);
    assert!(chip_is_chosen(0, cx), "a new chip is the chosen one");

    // A click lets go of it, and the next chooses it again.
    click(chip_id(0), cx);
    assert!(!chip_is_chosen(0, cx));
    assert!(is_disabled(DELETE, cx));
    click(chip_id(0), cx);
    assert!(chip_is_chosen(0, cx));
    // Escape lets go of it too.
    press("escape", cx);
    assert!(!chip_is_chosen(0, cx));
    // A chosen chip takes the place of chosen parts.
    click(part_id(0), cx);
    click(chip_id(0), cx);
    assert!(chip_is_chosen(0, cx) && !is_chosen(0, cx));

    click(DELETE, cx);

    assert!(chips(cx).is_empty());
    assert!(!is_shown(CHIPS, cx));
    assert_eq!(parts(cx).len(), 2, "no part went with it");
    press("ctrl-z", cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:01.0 to 0:06.0"]);
}

#[gpui_kit::test]
fn chips_that_overlap_go_in_rows_of_their_own(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    one_blur(&mut f, cx);
    click(TILE, cx);
    drag_over_the_picture((0.5, 0.5), (0.8, 0.8), cx);

    assert_eq!(
        chips(cx),
        [
            "Blur 1 of 2, 0:01.0 to 0:06.0",
            "Blur 2 of 2, 0:01.0 to 0:06.0"
        ]
    );
    let top = |place, cx: &mut TestAppContext| {
        in_window(cx, |window, _| {
            window.find(chip_id(place)).bounds().origin.y
        })
    };
    assert!(top(1, cx) > top(0, cx));
}

#[gpui_kit::test]
fn a_blur_stays_on_what_it_hides_when_a_part_before_it_is_deleted(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 10);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    for _ in 0..2 {
        press("right", cx);
    }
    click(SPLIT, cx);
    for _ in 0..2 {
        press("right", cx);
    }
    click(TILE, cx);
    drag_over_the_picture(CLOCK.0, CLOCK.1, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:04.0 to 0:09.0"]);

    press("escape", cx);
    click(part_id(0), cx);
    click(DELETE, cx);

    assert_eq!(parts(cx), ["Part 1 of 1, 0:08.0"]);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:02.0 to 0:07.0"]);
}

#[gpui_kit::test]
fn an_export_holds_nothing_to_read_under_the_box(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_words("Deadlock/words.mp4", 2);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    click(TILE, cx);
    drag_over_the_picture(CLOCK.0, CLOCK.1, cx);
    assert_eq!(chips(cx), ["Blur 1 of 1, 0:00.0 to 0:02.0"]);

    // Export opens its options (#63); as they are, they start it.
    click(EXPORT, cx);
    click(crate::editor::export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));

    assert_eq!(shown(EXPORT_STATE, cx), "Saved as words (edited).mp4");
    let export = f.folder().join("Deadlock/words (edited).mp4");
    for at in [Duration::ZERO, Duration::from_secs(1)] {
        assert!(file_detail(&video, at) > 10.0, "the source has its clock");
        let left = file_detail(&export, at);
        assert!(left < 2.5, "at {at:?} the clock can be read: {left}");
    }
}

#[gpui_kit::test]
fn a_blur_is_in_the_draft_and_comes_back_with_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = one_blur(&mut f, cx);

    click(BACK, cx);
    click(crate::editor::drafts::LEAVE, cx);
    cx.update(|cx| crate::editor::open(video.clone(), cx));
    cx.run_until_parked();
    click(crate::editor::drafts::CONTINUE, cx);

    assert_eq!(chips(cx), ["Blur 1 of 1, 0:01.0 to 0:06.0"]);
}
