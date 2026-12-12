//! Transitions in the editor (#71): put on the cut nearest the playhead,
//! made longer and shorter, put on every cut, seen in the preview and
//! found in the export.
//!
//! The test video shows one colour a second: red, green, blue, red.

use recorder_media::{DecodeOptions, Decoded};

use super::*;
use crate::editor::transitions::{
    ALL, LENGTH, LONGER, SHEET, SHORTER, TILE, WHOSE, kind_button_id, kind_id,
};
use crate::editor::zoom;

const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
/// The picks in the sheet, in order.
const NONE: usize = 0;
const FADE: usize = 1;
const THROUGH_BLACK: usize = 2;
const WIPE: usize = 3;
const SLIDE: usize = 4;

fn is_picked(pick: usize, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| {
        window.find(kind_id(pick)).selected() == Some(true)
    })
}

fn pick(pick: usize, cx: &mut TestAppContext) {
    click(kind_button_id(pick), cx);
}

/// The editor on a four-second video cut at one, two and three seconds,
/// with the playhead on the last cut and the transitions sheet open.
fn cut_in_four(f: &mut Fixture, cx: &mut TestAppContext) -> PathBuf {
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    for _ in 0..3 {
        press("right", cx);
        click(SPLIT, cx);
    }
    click(TILE, cx);
    video
}

/// The colour (red, green, blue) at a place in the picture the preview
/// shows, as shares of its width and height, each colour rounded to all
/// or nothing.
fn preview_colour(x: f32, y: f32, cx: &mut TestAppContext) -> Option<[u8; 3]> {
    in_window(cx, |_, cx| {
        let editor = zoom::shown_editor(cx)?;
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

#[gpui_kit::test]
fn the_transitions_tile_opens_a_sheet_that_waits_for_a_cut(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    assert_eq!(label(TILE, cx), "Transitions");
    assert!(!is_shown(SHEET, cx));

    click(TILE, cx);

    assert!(is_shown(SHEET, cx));
    let picks: Vec<String> = (0..5).map(|pick| label(kind_id(pick), cx)).collect();
    assert_eq!(picks, ["None", "Fade", "Through black", "Wipe", "Slide"]);
    assert_eq!(label(ALL, cx), "Apply to all cuts");
    // There is no cut to put one on yet.
    assert_eq!(shown(WHOSE, cx), "Split the video to make a cut");
    assert!(in_window(cx, |window, _| {
        (0..5).all(|pick| window.find(kind_button_id(pick)).disabled() == Some(true))
    }));
    assert!(is_disabled(ALL, cx));

    // The tile closes it again.
    click(TILE, cx);
    assert!(!is_shown(SHEET, cx));
}

#[gpui_kit::test]
fn a_transition_goes_on_the_cut_nearest_the_playhead(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_four(&mut f, cx);
    // The playhead is on the cut at three seconds.
    assert_eq!(shown(WHOSE, cx), "On the cut at 0:03.0");
    assert!(is_picked(NONE, cx));

    pick(FADE, cx);

    assert_eq!(
        parts(cx),
        [
            "Part 1 of 4, 0:01.0",
            "Part 2 of 4, 0:01.0",
            "Part 3 of 4, 0:01.0",
            "Part 4 of 4, 0:01.0, after a fade"
        ]
    );
    assert!(is_picked(FADE, cx) && !is_picked(NONE, cx));

    // Nearer the cut at one second than the one at two.
    press("home", cx);
    press("right", cx);
    for _ in 0..4 {
        press("shift-right", cx);
    }
    assert_eq!(shown(WHOSE, cx), "On the cut at 0:01.0");
    assert!(is_picked(NONE, cx));

    pick(SLIDE, cx);

    assert_eq!(
        parts(cx),
        [
            "Part 1 of 4, 0:01.0",
            "Part 2 of 4, 0:01.0, after a slide",
            "Part 3 of 4, 0:01.0",
            "Part 4 of 4, 0:01.0, after a fade"
        ]
    );
}

#[gpui_kit::test]
fn another_kind_takes_the_place_of_the_first_and_none_takes_it_away(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_four(&mut f, cx);

    pick(WIPE, cx);
    assert_eq!(parts(cx)[3], "Part 4 of 4, 0:01.0, after a wipe");
    pick(THROUGH_BLACK, cx);
    assert_eq!(
        parts(cx)[3],
        "Part 4 of 4, 0:01.0, after a fade through black"
    );
    assert!(is_picked(THROUGH_BLACK, cx) && !is_picked(WIPE, cx));

    pick(NONE, cx);

    assert_eq!(parts(cx)[3], "Part 4 of 4, 0:01.0");
    assert!(is_picked(NONE, cx));
}

#[gpui_kit::test]
fn a_transition_lasts_from_a_fifth_of_a_second_to_two_seconds(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_four(&mut f, cx);
    // A cut without a transition has no length to change.
    assert!(is_disabled(SHORTER, cx) && is_disabled(LONGER, cx));

    pick(FADE, cx);

    assert_eq!(shown(LENGTH, cx), "0.6 s");
    click(LONGER, cx);
    assert_eq!(shown(LENGTH, cx), "0.7 s");
    for _ in 0..5 {
        click(SHORTER, cx);
    }
    assert_eq!(shown(LENGTH, cx), "0.2 s");
    assert!(is_disabled(SHORTER, cx));
    for _ in 0..18 {
        click(LONGER, cx);
    }
    assert_eq!(shown(LENGTH, cx), "2.0 s");
    assert!(is_disabled(LONGER, cx));

    // Another kind keeps the length.
    pick(WIPE, cx);
    assert_eq!(shown(LENGTH, cx), "2.0 s");
}

#[gpui_kit::test]
fn apply_to_all_cuts_gives_every_cut_what_this_one_has(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_four(&mut f, cx);
    pick(WIPE, cx);
    click(LONGER, cx);

    click(ALL, cx);

    assert_eq!(
        parts(cx),
        [
            "Part 1 of 4, 0:01.0",
            "Part 2 of 4, 0:01.0, after a wipe",
            "Part 3 of 4, 0:01.0, after a wipe",
            "Part 4 of 4, 0:01.0, after a wipe"
        ]
    );
    // The length went with it: at another cut it is the same.
    press("home", cx);
    assert_eq!(shown(WHOSE, cx), "On the cut at 0:01.0");
    assert_eq!(shown(LENGTH, cx), "0.7 s");
    // It was one change.
    press("ctrl-z", cx);
    assert_eq!(parts(cx).concat().matches("after a wipe").count(), 1);
    press("ctrl-y", cx);

    // None on all cuts takes every transition away.
    pick(NONE, cx);
    click(ALL, cx);
    assert_eq!(parts(cx).concat().matches("after").count(), 0);
}

#[gpui_kit::test]
fn a_transition_can_be_undone_and_redone(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_four(&mut f, cx);
    pick(FADE, cx);
    click(LONGER, cx);

    press("ctrl-z", cx);
    assert_eq!(shown(LENGTH, cx), "0.6 s");
    press("ctrl-z", cx);
    assert!(is_picked(NONE, cx));
    assert_eq!(parts(cx)[3], "Part 4 of 4, 0:01.0");
    press("ctrl-y", cx);
    press("ctrl-y", cx);
    assert!(is_picked(FADE, cx));
    assert_eq!(shown(LENGTH, cx), "0.7 s");
}

#[gpui_kit::test]
fn one_sheet_is_open_at_a_time_and_escape_closes_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_four(&mut f, cx);
    click(part_id(0), cx);

    click(zoom::TILE, cx);
    assert!(is_shown(zoom::SHEET, cx) && !is_shown(SHEET, cx));
    click(TILE, cx);
    assert!(is_shown(SHEET, cx) && !is_shown(zoom::SHEET, cx));

    press("escape", cx);
    assert!(!is_shown(SHEET, cx));
    assert!(is_chosen(0, cx));
    press("escape", cx);
    assert!(!is_chosen(0, cx));
    assert!(is_shown(EDITOR, cx), "Escape never leaves the editor");
}

#[gpui_kit::test]
fn a_sheet_that_opens_closes_whichever_was_open(cx: &mut TestAppContext) {
    use crate::editor::{colours, sound, vertical};
    let sheets = [
        SHEET,
        colours::PANEL,
        vertical::SHEET,
        sound::SHEET,
        zoom::SHEET,
    ];
    let open = |cx: &mut TestAppContext| -> Vec<&str> {
        sheets
            .into_iter()
            .filter(|sheet| is_shown(*sheet, cx))
            .collect()
    };
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);

    click(TILE, cx);
    click(colours::COLOURS, cx);
    assert_eq!(open(cx), [colours::PANEL]);

    click(vertical::TILE, cx);
    assert_eq!(open(cx), [vertical::SHEET]);

    click(sound::TILE, cx);
    assert_eq!(open(cx), [sound::SHEET]);

    click(zoom::TILE, cx);
    assert_eq!(open(cx), [zoom::SHEET]);

    click(vertical::TILE, cx);
    assert_eq!(open(cx), [vertical::SHEET]);

    click(TILE, cx);
    assert_eq!(open(cx), [SHEET]);
}

#[gpui_kit::test]
fn the_preview_shows_the_transition_around_the_cut(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    // A cut where green gives way to blue, and the playhead a tenth of a
    // second before it: a third of the way through a transition.
    press("right", cx);
    press("right", cx);
    click(SPLIT, cx);
    press("shift-left", cx);
    let colours =
        |cx: &mut TestAppContext| (preview_colour(0.1, 0.5, cx), preview_colour(0.9, 0.5, cx));
    until("showed the green second", cx, |cx| {
        colours(cx) == (Some(GREEN), Some(GREEN))
    });
    click(TILE, cx);

    // Blue is uncovered from the left.
    pick(WIPE, cx);
    until("showed the wipe", cx, |cx| {
        colours(cx) == (Some(BLUE), Some(GREEN))
    });

    // And comes in from the right in a slide.
    pick(SLIDE, cx);
    until("showed the slide", cx, |cx| {
        colours(cx) == (Some(GREEN), Some(BLUE))
    });

    pick(NONE, cx);
    until("showed the green second again", cx, |cx| {
        colours(cx) == (Some(GREEN), Some(GREEN))
    });
}

#[gpui_kit::test]
fn an_export_holds_the_transition(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    press("right", cx);
    press("right", cx);
    click(SPLIT, cx);
    click(TILE, cx);
    pick(WIPE, cx);

    click(EXPORT, cx);
    click(export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));

    assert_eq!(shown(EXPORT_STATE, cx), "Saved as a (edited).mp4");
    let export = f.folder().join("Deadlock/a (edited).mp4");
    let at = |millis, x| file_colour(&export, Duration::from_millis(millis), x, 0.5);
    // Well before the cut, green; a third of the way through the wipe,
    // blue on the left; well after, blue.
    assert_eq!([at(1500, 0.1), at(1500, 0.9)], [GREEN, GREEN]);
    assert_eq!([at(1910, 0.1), at(1910, 0.9)], [BLUE, GREEN]);
    assert_eq!([at(2500, 0.1), at(2500, 0.9)], [BLUE, BLUE]);
}
