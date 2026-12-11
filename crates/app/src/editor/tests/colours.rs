//! Colours (#68) as a person uses them: the tile, the looks, the strength
//! and the manual sliders, for the whole video or the chosen part, seen
//! in the preview and found again in the export and the draft.

use gpui_kit::{Pixels, Point, point};
use recorder_core::edit::colours::{LOOKS, Look, SLIDERS, Slider};
use recorder_media::{DecodeOptions, Decoded};

use super::*;
use crate::editor::colours::{
    COLOURS, PANEL, RESET, STRENGTH, STRENGTH_VALUE, WHOSE, look_id, slider_id, value_id,
};
use crate::editor::drafts::{LEAVE, QUESTION, SAVE_AFTER};

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
/// Pure red in black and white: 21.26% of white.
const RED_AS_GREY: [u8; 3] = [54, 54, 54];

fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    (0..3).all(|i| a[i].abs_diff(b[i]) <= 14)
}

/// The colour in the middle of the picture the preview shows.
fn preview_colour(cx: &mut TestAppContext) -> Option<[u8; 3]> {
    in_window(cx, |_, cx| {
        let editor = crate::editor::zoom::shown_editor(cx)?;
        let open = editor.read(cx).open.as_ref()?;
        let picture = open.playback.as_ref()?.picture()?;
        let size = picture.size(0);
        let (width, height) = (size.width.0 as usize, size.height.0 as usize);
        let middle = (height / 2 * width + width / 2) * 4;
        let bgra = picture.as_bytes(0)?;
        Some([bgra[middle + 2], bgra[middle + 1], bgra[middle]])
    })
}

/// Waits until the preview's middle is `colour`.
fn until_preview_is(colour: [u8; 3], cx: &mut TestAppContext) {
    let mut last = None;
    let started = Instant::now();
    loop {
        let now = preview_colour(cx);
        if now.is_some_and(|now| close(now, colour)) {
            return;
        }
        last = now.or(last);
        assert!(
            started.elapsed() < crate::window::testing::REAL_WORK_WITHIN,
            "the preview never showed {colour:?}; it shows {last:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }
}

/// A place on the slider `id`: `share` of the way from its left end.
fn place_on(id: impl Into<ElementId>, share: f32, cx: &mut TestAppContext) -> Point<Pixels> {
    let id = id.into();
    let bounds = in_window(cx, |window, _| window.find(id).bounds());
    point(
        bounds.origin.x + bounds.size.width * share,
        bounds.center().y,
    )
}

/// Clicks the slider `id` at `share` of the way from its left end.
fn click_slider(id: impl Into<ElementId>, share: f32, cx: &mut TestAppContext) {
    let at = place_on(id, share, cx);
    in_window(cx, |window, cx| window.drag(at, at, cx));
}

/// Drags the slider `id` from one share of its width to another.
fn drag_slider(id: impl Into<ElementId> + Clone, from: f32, to: f32, cx: &mut TestAppContext) {
    let (from, to) = (place_on(id.clone(), from, cx), place_on(id, to, cx));
    in_window(cx, |window, cx| window.drag(from, to, cx));
}

/// The number a value label shows, without its sign of per cent.
fn number(id: impl Into<ElementId>, cx: &mut TestAppContext) -> i32 {
    let said = shown(id, cx);
    said.trim_end_matches('%').parse().unwrap()
}

fn is_look_chosen(look: Option<Look>, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| {
        window.find(look_id(look)).selected() == Some(true)
    })
}

/// The editor on a four-second video (red, green, blue and red, a second
/// each) with the colours panel open.
fn with_the_panel(f: &mut Fixture, cx: &mut TestAppContext) -> PathBuf {
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    until_preview_is(RED, cx);
    click(COLOURS, cx);
    assert!(is_shown(PANEL, cx));
    video
}

#[gpui_kit::test]
fn the_colours_tile_opens_a_panel_of_thirteen_looks_a_strength_and_the_manual_sliders(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    assert!(!is_shown(PANEL, cx));

    click(COLOURS, cx);

    assert!(is_shown(PANEL, cx));
    assert_eq!(shown(WHOSE, cx), "Whole video");
    assert_eq!(LOOKS.len(), 13);
    for look in LOOKS {
        assert_eq!(label(look_id(Some(look)), cx), look.name());
        assert!(!is_look_chosen(Some(look), cx));
    }
    assert!(is_look_chosen(None, cx));
    assert!(is_shown(STRENGTH, cx));
    for slider in SLIDERS {
        assert!(is_shown(slider_id(slider), cx), "{slider:?}");
        assert_eq!(number(value_id(slider), cx), 0);
    }

    // Escape steps out of the panel, and C opens it again.
    press("escape", cx);
    assert!(!is_shown(PANEL, cx));
    assert!(is_shown(EDITOR, cx));
    press("c", cx);
    assert!(is_shown(PANEL, cx));
    click(COLOURS, cx);
    assert!(!is_shown(PANEL, cx));
}

#[gpui_kit::test]
fn a_look_shows_in_the_preview_at_once_and_is_one_undo_step(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    with_the_panel(&mut f, cx);

    click(look_id(Some(Look::BlackAndWhite)), cx);

    until_preview_is(RED_AS_GREY, cx);
    assert!(is_look_chosen(Some(Look::BlackAndWhite), cx));
    assert!(!is_look_chosen(None, cx));
    assert_eq!(number(STRENGTH_VALUE, cx), 100);
    // The playhead stayed where it was.
    assert_eq!(playhead(cx), 0.0);

    click(UNDO, cx);
    until_preview_is(RED, cx);
    assert!(is_look_chosen(None, cx));
    assert!(is_disabled(UNDO, cx));
    click(REDO, cx);
    until_preview_is(RED_AS_GREY, cx);

    // No look takes it away again.
    click(look_id(None), cx);
    until_preview_is(RED, cx);
}

#[gpui_kit::test]
fn the_strength_says_how_much_of_the_look_is_applied(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    with_the_panel(&mut f, cx);
    click(look_id(Some(Look::BlackAndWhite)), cx);
    until_preview_is(RED_AS_GREY, cx);

    click_slider(STRENGTH, 0.5, cx);

    let strength = number(STRENGTH_VALUE, cx);
    assert!((45..=55).contains(&strength), "{strength}%");
    // Half the way from red to its grey.
    until_preview_is([154, 27, 27], cx);
}

#[gpui_kit::test]
fn a_manual_slider_changes_the_picture_and_a_drag_of_it_is_one_undo_step(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    with_the_panel(&mut f, cx);

    // Saturation all the way down: no colour is left.
    drag_slider(slider_id(Slider::Saturation), 0.5, 0.0, cx);

    assert_eq!(number(value_id(Slider::Saturation), cx), -100);
    until_preview_is(RED_AS_GREY, cx);

    // Brightness up on top of it.
    drag_slider(slider_id(Slider::Brightness), 0.5, 1.0, cx);
    assert_eq!(number(value_id(Slider::Brightness), cx), 100);
    // A quarter of the way to white.
    until_preview_is([118, 118, 118], cx);

    click(UNDO, cx);
    until_preview_is(RED_AS_GREY, cx);
    assert_eq!(number(value_id(Slider::Brightness), cx), 0);
    click(UNDO, cx);
    until_preview_is(RED, cx);
    assert_eq!(number(value_id(Slider::Saturation), cx), 0);
    assert!(is_disabled(UNDO, cx));
}

#[gpui_kit::test]
fn with_a_part_chosen_the_colours_are_that_part_s_alone(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    // Cut at two seconds, where the playhead now is: on blue.
    cut_in_two(&mut f, cx);
    until_preview_is(BLUE, cx);
    click(part_id(0), cx);
    click(COLOURS, cx);
    assert_eq!(shown(WHOSE, cx), "This part");

    click(look_id(Some(Look::BlackAndWhite)), cx);

    // The part is still the chosen one, and the other part is untouched.
    assert!(is_chosen(0, cx));
    assert!(is_look_chosen(Some(Look::BlackAndWhite), cx));
    until_preview_is(BLUE, cx);
    press("home", cx);
    until_preview_is(RED_AS_GREY, cx);

    // The other part, and the whole video, have no look.
    click(part_id(1), cx);
    assert_eq!(shown(WHOSE, cx), "This part");
    assert!(is_look_chosen(None, cx));
    click(part_id(1), cx);
    assert_eq!(shown(WHOSE, cx), "Whole video");
    assert!(is_look_chosen(None, cx));

    // Reset gives the part the video's colours back.
    click(part_id(0), cx);
    click(RESET, cx);
    until_preview_is(RED, cx);
    assert!(is_look_chosen(None, cx));
}

#[gpui_kit::test]
fn reset_takes_the_whole_video_s_colours_back_in_one_step(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    with_the_panel(&mut f, cx);
    assert!(is_disabled(RESET, cx));
    click(look_id(Some(Look::Sepia)), cx);
    drag_slider(slider_id(Slider::Contrast), 0.5, 0.9, cx);
    assert!(number(value_id(Slider::Contrast), cx) > 50);

    click(RESET, cx);

    until_preview_is(RED, cx);
    assert!(is_look_chosen(None, cx));
    assert_eq!(number(value_id(Slider::Contrast), cx), 0);
    click(UNDO, cx);
    assert!(is_look_chosen(Some(Look::Sepia), cx));
    assert!(number(value_id(Slider::Contrast), cx) > 50);
}

#[gpui_kit::test]
fn an_export_has_the_colours_the_preview_showed(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = with_the_panel(&mut f, cx);
    click(look_id(Some(Look::BlackAndWhite)), cx);
    until_preview_is(RED_AS_GREY, cx);

    // Export opens its options (#63); as they are, they start it.
    click(EXPORT, cx);
    click(export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));

    assert_eq!(shown(EXPORT_STATE, cx), "Saved as a (edited).mp4");
    let export = video.with_file_name("a (edited).mp4");
    let mut decoder = recorder_media::open(&export)
        .unwrap()
        .decoder(DecodeOptions::default())
        .unwrap();
    let first = loop {
        if let Decoded::Picture(picture) = decoder.next().unwrap().expect("a picture") {
            break picture;
        }
    };
    let middle = ((first.height / 2 * first.width + first.width / 2) * 4) as usize;
    let colour = [
        first.bgra[middle + 2],
        first.bgra[middle + 1],
        first.bgra[middle],
    ];
    assert!(close(colour, RED_AS_GREY), "{colour:?}");
}

#[gpui_kit::test]
fn colours_are_work_that_the_draft_keeps(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = with_the_panel(&mut f, cx);
    click(look_id(Some(Look::Noir)), cx);
    drag_slider(slider_id(Slider::Warmth), 0.5, 1.0, cx);

    cx.executor().advance_clock(SAVE_AFTER);
    cx.run_until_parked();

    let draft = f
        .files
        .drafts
        .of(&video, Duration::from_secs(4))
        .expect("a draft");
    assert_eq!(
        draft.colours.look.map(|chosen| chosen.look),
        Some(Look::Noir)
    );
    assert_eq!(draft.colours.warmth, 1.0);

    // Back asks before the colours are left.
    click(BACK, cx);
    assert!(is_shown(QUESTION, cx));
    click(LEAVE, cx);
    assert!(!is_shown(EDITOR, cx));
}
