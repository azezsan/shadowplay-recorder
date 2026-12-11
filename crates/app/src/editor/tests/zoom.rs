//! Zoom in the editor (#66): picked, drawn, removed, seen in the preview
//! and found in the export.

use gpui_kit::{Bounds, Pixels, point, px};
use recorder_media::testing::TestPicture;
use recorder_media::{DecodeOptions, Decoded};

use super::*;
use crate::editor::zoom::{DRAW, DRAWN, REMOVE, SHEET, STATE, TILE, WHOSE, times_id};

/// Green, the first bar of the top right quarter of the colour bars, and
/// what is left of it in the whole picture: grey.
const GREEN: [u8; 3] = [0, 255, 0];

impl Fixture {
    /// Puts a video of colour bars, 320 by 240 and this many seconds
    /// long, in the recordings folder.
    fn put_bars(&self, path: &str, seconds: u32) -> PathBuf {
        let video = TestVideo {
            seconds,
            shows: TestPicture::Bars,
            ..TestVideo::new(TestCodec::H264)
        };
        let made = video.make();
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(made.path(), &path).unwrap();
        path
    }
}

/// The colour (red, green, blue) at a place in the picture the preview
/// shows, as shares of its width and height, each colour rounded to all
/// or nothing.
fn preview_colour(x: f32, y: f32, cx: &mut TestAppContext) -> Option<[u8; 3]> {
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
        let at = ((height as f32 * y) as usize * width + (width as f32 * x) as usize) * 4;
        let bgra = picture.as_bytes(0)?;
        Some([bgra[at + 2], bgra[at + 1], bgra[at]].map(|v| if v > 128 { 255 } else { 0 }))
    })
}

/// The colour at a place in the picture a video file shows at `at`.
fn file_colour(video: &Path, at: Duration, x: f32, y: f32) -> [u8; 3] {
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
    let (width, height) = (picture.width as usize, picture.height as usize);
    let at = ((height as f32 * y) as usize * width + (width as f32 * x) as usize) * 4;
    [picture.bgra[at + 2], picture.bgra[at + 1], picture.bgra[at]]
        .map(|v| if v > 128 { 255 } else { 0 })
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

#[gpui_kit::test]
fn the_zoom_tile_opens_a_sheet_with_the_three_zooms_draw_and_remove(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    assert_eq!(label(TILE, cx), "Zoom");
    assert!(!is_shown(SHEET, cx));

    click(TILE, cx);

    assert!(is_shown(SHEET, cx));
    let picks: Vec<String> = (0..3).map(|pick| label(times_id(pick), cx)).collect();
    assert_eq!(picks, ["1.5×", "2×", "3×"]);
    assert_eq!(label(DRAW, cx), "Draw an area");
    assert_eq!(label(REMOVE, cx), "Remove zoom");
    assert_eq!(shown(WHOSE, cx), "For the part that is playing");
    assert_eq!(shown(STATE, cx), "No zoom");
    // There is nothing to remove yet.
    assert!(is_disabled(REMOVE, cx));

    // The tile closes it again.
    click(TILE, cx);
    assert!(!is_shown(SHEET, cx));
}

#[gpui_kit::test]
fn a_picked_zoom_is_for_the_playing_part_and_remove_takes_it_away(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);
    // The playhead is on the cut, which is the start of the second part.
    click(TILE, cx);

    click(times_id(1), cx);

    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0, zoomed 2×"]
    );
    assert_eq!(shown(STATE, cx), "Zoomed 2×");
    assert!(!is_disabled(REMOVE, cx));

    // Another pick takes the place of the first.
    click(times_id(2), cx);
    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0, zoomed 3×"]
    );

    click(REMOVE, cx);

    assert_eq!(parts(cx), ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0"]);
    assert_eq!(shown(STATE, cx), "No zoom");
    assert!(is_disabled(REMOVE, cx));
}

#[gpui_kit::test]
fn a_zoom_is_for_the_chosen_parts_when_parts_are_chosen(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    for _ in 0..3 {
        press("right", cx);
        click(SPLIT, cx);
    }
    // The playhead is in the last part; the first two are chosen.
    click(part_id(0), cx);
    in_window(cx, |window, cx| {
        window.click_with_modifiers(part_id(1), Modifiers::control(), cx);
    });
    click(TILE, cx);
    assert_eq!(shown(WHOSE, cx), "For the 2 chosen parts");

    click(times_id(0), cx);

    assert_eq!(
        parts(cx),
        [
            "Part 1 of 4, 0:01.0, zoomed 1.5×",
            "Part 2 of 4, 0:01.0, zoomed 1.5×",
            "Part 3 of 4, 0:01.0",
            "Part 4 of 4, 0:01.0"
        ]
    );
    // The parts stay chosen, so the zoom can be changed or removed.
    assert!(is_chosen(0, cx) && is_chosen(1, cx));
    click(REMOVE, cx);
    assert_eq!(parts(cx).concat().matches("zoomed").count(), 0);
}

#[gpui_kit::test]
fn a_zoom_can_be_undone_and_redone(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    click(TILE, cx);
    click(times_id(1), cx);
    click(times_id(2), cx);

    press("ctrl-z", cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0, zoomed 2×"]);
    press("ctrl-z", cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
    press("ctrl-y", cx);
    press("ctrl-y", cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0, zoomed 3×"]);
}

#[gpui_kit::test]
fn an_area_is_drawn_over_the_picture(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    click(TILE, cx);

    click(DRAW, cx);
    assert_eq!(label(DRAW, cx), "Drag over the picture");
    // A quarter of each side, in the middle: four times.
    drag_over_the_picture((0.375, 0.375), (0.625, 0.625), cx);

    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0, zoomed 4×"]);
    assert_eq!(label(DRAW, cx), "Draw an area");
    // The drag was no click on the preview: nothing plays.
    assert_eq!(label(PLAY, cx), "Play");
    assert!(!is_shown(DRAWN, cx));
}

#[gpui_kit::test]
fn the_smallest_area_drawn_is_a_tenth_of_each_side(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    click(TILE, cx);

    click(DRAW, cx);
    drag_over_the_picture((0.50, 0.50), (0.52, 0.53), cx);

    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0, zoomed 10×"]);
}

#[gpui_kit::test]
fn escape_steps_out_of_drawing_then_the_sheet_then_the_choice(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);
    click(part_id(0), cx);
    click(TILE, cx);
    click(DRAW, cx);
    assert_eq!(label(DRAW, cx), "Drag over the picture");

    press("escape", cx);
    assert_eq!(label(DRAW, cx), "Draw an area");
    assert!(is_shown(SHEET, cx));

    press("escape", cx);
    assert!(!is_shown(SHEET, cx));
    assert!(is_chosen(0, cx));

    press("escape", cx);
    assert!(!is_chosen(0, cx));
    assert!(is_shown(EDITOR, cx), "Escape never leaves the editor");
}

#[gpui_kit::test]
fn the_preview_shows_the_zoom_and_the_whole_picture_while_an_area_is_drawn(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = f.put_bars("Deadlock/bars.mp4", 4);
    f.edit(&video, cx);
    // Past the ease in, and paused.
    press("right", cx);
    let left_edge = |cx: &mut TestAppContext| preview_colour(0.03, 0.3, cx);
    until("showed the whole picture", cx, |cx| {
        left_edge(cx).is_some_and(|colour| colour != GREEN)
    });
    click(TILE, cx);

    // The top right quarter starts with the green bar.
    click(DRAW, cx);
    drag_over_the_picture((0.5, 0.0), (1.0, 0.5), cx);

    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0, zoomed 2×"]);
    until("showed the zoom", cx, |cx| left_edge(cx) == Some(GREEN));

    // Drawing again starts from the whole picture, with the area that is
    // zoomed to marked on it.
    click(DRAW, cx);
    until("showed the whole picture again", cx, |cx| {
        left_edge(cx).is_some_and(|colour| colour != GREEN)
    });
    assert!(is_shown(DRAWN, cx));
    press("escape", cx);
    until("showed the zoom again", cx, |cx| {
        left_edge(cx) == Some(GREEN)
    });

    click(REMOVE, cx);
    until("showed the whole picture once more", cx, |cx| {
        left_edge(cx).is_some_and(|colour| colour != GREEN)
    });
}

#[gpui_kit::test]
fn an_export_holds_the_zoom_eased_in(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_bars("Deadlock/bars.mp4", 2);
    f.edit(&video, cx);
    click(TILE, cx);
    click(DRAW, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    drag_over_the_picture((0.5, 0.0), (1.0, 0.5), cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:02.0, zoomed 2×"]);

    // Export opens its options (#63); as they are, they start it.
    click(EXPORT, cx);
    click(export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));

    assert_eq!(shown(EXPORT_STATE, cx), "Saved as bars (edited).mp4");
    let export = f.folder().join("Deadlock/bars (edited).mp4");
    // The first frame is the whole picture; a second in, the zoom.
    assert_ne!(file_colour(&export, Duration::ZERO, 0.03, 0.3), GREEN);
    assert_eq!(
        file_colour(&export, Duration::from_secs(1), 0.03, 0.3),
        GREEN
    );
}
