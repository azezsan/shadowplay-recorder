//! Speed, reverse and hold (#64) as a person uses them: the Speed and
//! Hold tiles, the sheet beside the picture, and what the part cards and
//! the time say afterwards.

use gpui_kit::point;

use super::*;
use crate::editor::pace::{
    HOLD, HOLD_LENGTH, HOLD_SLIDER, REVERSE, SHEET, SHEET_FOR, SMOOTH, SPEED, SPEED_SLIDER,
    SPEED_VALUE, preset_id,
};

/// The places of the speeds on the sheet's buttons.
const HALF: usize = 1;
const TWICE: usize = 4;
const THREE_TIMES: usize = 5;

fn is_checked(id: &'static str, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| window.find(id).checked() == Some(true))
}

/// Where on the slider in `area` a share of its way along is.
fn along(
    area: &'static str,
    share: f32,
    cx: &mut TestAppContext,
) -> gpui_kit::Point<gpui_kit::Pixels> {
    in_window(cx, |window, _| {
        let bounds = window.within(area).find("slider-bar-container").bounds();
        point(bounds.left() + bounds.size.width * share, bounds.center().y)
    })
}

/// Presses the slider in `area` at one share of its way along, drags it
/// to another, and lets go.
fn drag_slider(area: &'static str, from: f32, to: f32, cx: &mut TestAppContext) {
    let (from, to) = (along(area, from, cx), along(area, to, cx));
    in_window(cx, |window, cx| {
        window.pointer_move(from, None, cx);
        window.pointer_down(from, MouseButton::Left, cx);
    });
    // The first move with the button held starts the drag; the slider
    // follows the moves after it.
    for _ in 0..2 {
        in_window(cx, |window, cx| {
            window.pointer_move(to, Some(MouseButton::Left), cx);
        });
    }
    in_window(cx, |window, cx| {
        window.pointer_up(to, MouseButton::Left, cx);
    });
}

#[gpui_kit::test]
fn speed_opens_a_sheet_whose_buttons_change_the_whole_video(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    assert!(!is_shown(SHEET, cx));

    click(SPEED, cx);

    assert!(is_shown(SHEET, cx));
    assert_eq!(shown(SHEET_FOR, cx), "The whole video");
    assert_eq!(shown(SPEED_VALUE, cx), "1×");
    let said: Vec<String> = (0..6).map(|place| label(preset_id(place), cx)).collect();
    assert_eq!(said, ["0.25×", "0.5×", "1×", "1.5×", "2×", "3×"]);
    // With no part chosen there is nothing to play backwards.
    assert!(!is_shown(REVERSE, cx));

    click(preset_id(TWICE), cx);

    assert_eq!(shown(SPEED_VALUE, cx), "2×");
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:02.0");
    assert_eq!(parts(cx), ["Part 1 of 1, 0:02.0 · 2×"]);

    click(UNDO, cx);
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:04.0");
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
}

#[gpui_kit::test]
fn a_chosen_part_alone_changes_speed_and_stays_chosen(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);
    click(part_id(1), cx);
    click(SPEED, cx);
    assert_eq!(shown(SHEET_FOR, cx), "1 part");

    click(preset_id(HALF), cx);

    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:04.0 · 0.5×"]
    );
    assert_eq!(shown(TIME, cx), "0:02.0 / 0:06.0");
    assert!(is_chosen(1, cx));
    // And once more, on the same part.
    click(preset_id(THREE_TIMES), cx);
    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:00.6 · 3×"]
    );
}

#[gpui_kit::test]
fn the_slider_sets_any_speed_and_a_drag_is_one_undo_step(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    click(SPEED, cx);

    // From a quarter to four times: 60% of the way is 2.5, 80% is 3.25.
    drag_slider(SPEED_SLIDER, 0.6, 0.8, cx);

    assert_eq!(shown(SPEED_VALUE, cx), "3.25×");
    assert_eq!(parts(cx), ["Part 1 of 1, 0:01.2 · 3.25×"]);

    click(UNDO, cx);
    assert_eq!(shown(SPEED_VALUE, cx), "1×");
    assert!(is_disabled(UNDO, cx));

    // The ends of the slider are the slowest and the fastest.
    drag_slider(SPEED_SLIDER, 0.5, 0.0, cx);
    assert_eq!(shown(SPEED_VALUE, cx), "0.25×");
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:16.0");
    drag_slider(SPEED_SLIDER, 0.5, 1.0, cx);
    assert_eq!(shown(SPEED_VALUE, cx), "4×");
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:01.0");
}

#[gpui_kit::test]
fn a_chosen_part_is_played_backwards_and_forwards_again(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);
    click(part_id(0), cx);
    click(SPEED, cx);
    assert!(!is_checked(REVERSE, cx));

    click(REVERSE, cx);

    assert!(is_checked(REVERSE, cx));
    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:02.0 · backwards", "Part 2 of 2, 0:02.0"]
    );
    // The playhead was on the cut, which is the start of the other part.
    assert_eq!(shown(TIME, cx), "0:02.0 / 0:04.0");
    // It can no longer be cut.
    press("home", cx);
    press("right", cx);
    click(SPLIT, cx);
    assert_eq!(parts(cx).len(), 2);

    // It is still the chosen part.
    click(REVERSE, cx);
    assert!(!is_checked(REVERSE, cx));
    assert_eq!(parts(cx), ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0"]);
}

#[gpui_kit::test]
fn neighbours_at_different_speeds_ease_into_each_other(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);
    click(part_id(1), cx);
    click(SPEED, cx);
    click(preset_id(THREE_TIMES), cx);
    assert_eq!(shown(TIME, cx), "0:02.0 / 0:02.6");
    assert!(!is_checked(SMOOTH, cx));

    click(SMOOTH, cx);

    // A quarter of a second on each side of the cut goes by at speeds
    // between the two, which takes a little from the slow part and gives
    // a little to the fast one.
    assert!(is_checked(SMOOTH, cx));
    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:01.8", "Part 2 of 2, 0:00.7 · 3×"]
    );
    assert_eq!(shown(TIME, cx), "0:01.8 / 0:02.5");

    click(SMOOTH, cx);
    assert_eq!(shown(TIME, cx), "0:02.0 / 0:02.6");
}

#[gpui_kit::test]
fn hold_adds_a_hold_at_the_playhead_whose_length_is_adjusted(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    press("right", cx);
    press("right", cx);

    click(HOLD, cx);

    assert_eq!(
        parts(cx),
        [
            "Part 1 of 3, 0:02.0",
            "Part 2 of 3, 0:02.0 · hold",
            "Part 3 of 3, 0:02.0"
        ]
    );
    // The playhead is where the hold starts, the hold is chosen, and the
    // sheet is open on how long it stays.
    assert_eq!(shown(TIME, cx), "0:02.0 / 0:06.0");
    assert!(is_chosen(1, cx));
    assert_eq!(shown(SHEET_FOR, cx), "A hold");
    assert_eq!(shown(HOLD_LENGTH, cx), "2.0 s");

    // From 0.2 to 10 seconds: half-way is 5.1, and the far end ten.
    drag_slider(HOLD_SLIDER, 0.3, 0.5, cx);
    assert_eq!(shown(HOLD_LENGTH, cx), "5.1 s");
    assert_eq!(shown(TIME, cx), "0:02.0 / 0:09.1");
    drag_slider(HOLD_SLIDER, 0.5, 1.0, cx);
    assert_eq!(shown(HOLD_LENGTH, cx), "10.0 s");
    drag_slider(HOLD_SLIDER, 0.5, 0.0, cx);
    assert_eq!(shown(HOLD_LENGTH, cx), "0.2 s");

    // Each drag was one step, and the hold another.
    click(UNDO, cx);
    click(UNDO, cx);
    click(UNDO, cx);
    assert_eq!(parts(cx).len(), 3);
    click(UNDO, cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
}

#[gpui_kit::test]
fn a_hold_is_deleted_like_any_part(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    press("right", cx);
    click(HOLD, cx);
    assert_eq!(parts(cx).len(), 3);

    press("delete", cx);

    assert_eq!(parts(cx).len(), 2);
    assert_eq!(shown(TIME, cx), "0:01.0 / 0:04.0");
}

#[gpui_kit::test]
fn escape_shuts_the_sheet_before_it_lets_go_of_the_chosen_part(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);
    click(part_id(0), cx);
    click(SPEED, cx);
    assert!(is_shown(SHEET, cx));

    press("escape", cx);
    assert!(!is_shown(SHEET, cx));
    assert!(is_chosen(0, cx));

    press("escape", cx);
    assert!(!is_chosen(0, cx));
    assert!(is_shown(EDITOR, cx));

    // The tile shuts the sheet it opened.
    click(SPEED, cx);
    click(SPEED, cx);
    assert!(!is_shown(SHEET, cx));
}

#[gpui_kit::test]
fn the_preview_plays_through_a_hold_and_a_part_at_another_speed(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    press("right", cx);
    click(HOLD, cx);
    drag_slider(HOLD_SLIDER, 0.5, 0.0, cx);
    click(part_id(2), cx);
    click(preset_id(TWICE), cx);
    // One second, a hold of a fifth of one, and three seconds at twice
    // the speed.
    assert_eq!(shown(TIME, cx), "0:01.0 / 0:02.7");
    press("home", cx);
    until("showed the start", cx, |cx| is_shown(PICTURE, cx));

    press("space", cx);

    until("played past the hold", cx, |cx| playhead(cx) >= 1.5);
    assert_eq!(label(PLAY, cx), "Pause", "it stopped at the hold");
    until("played to the end", cx, |cx| label(PLAY, cx) == "Play");
    assert_eq!(shown(TIME, cx), "0:02.7 / 0:02.7");
}

#[gpui_kit::test]
fn an_export_is_as_long_as_the_edit_plays(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = cut_in_two(&mut f, cx);
    // Two seconds at twice the speed, a hold of two seconds, and two
    // seconds backwards: five in all.
    click(HOLD, cx);
    click(part_id(0), cx);
    click(preset_id(TWICE), cx);
    click(part_id(2), cx);
    click(REVERSE, cx);
    assert_eq!(shown(TIME, cx).split(" / ").last(), Some("0:05.0"));

    click(EXPORT, cx);
    click(export_panel::START, cx);

    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));
    assert_eq!(shown(EXPORT_STATE, cx), "Saved as a (edited).mp4");
    let media = recorder_media::open(&video.with_file_name("a (edited).mp4")).unwrap();
    let length = media.facts().length.as_secs_f64();
    assert!((length - 5.).abs() < 0.1, "{length} s");
    assert_eq!(media.facts().sound_tracks.len(), 1);
}

#[gpui_kit::test]
fn an_edit_s_speeds_are_in_its_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = cut_in_two(&mut f, cx);
    click(part_id(1), cx);
    click(SPEED, cx);
    click(preset_id(HALF), cx);
    click(REVERSE, cx);

    cx.executor()
        .advance_clock(crate::editor::drafts::SAVE_AFTER);
    cx.run_until_parked();

    let draft = f.files.drafts.of(&video, Duration::from_secs(4)).unwrap();
    assert_eq!(draft.parts[1].speed, 0.5);
    assert!(draft.parts[1].reversed);
    assert_eq!(draft.lengths(), [2.0, 4.0]);
}

#[gpui_kit::test]
fn one_sheet_is_beside_the_picture_at_a_time(cx: &mut TestAppContext) {
    use crate::editor::zoom::{SHEET as ZOOM_SHEET, TILE as ZOOM};
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);

    click(ZOOM, cx);
    click(SPEED, cx);
    assert!(is_shown(SHEET, cx));
    assert!(!is_shown(ZOOM_SHEET, cx));

    click(ZOOM, cx);
    assert!(is_shown(ZOOM_SHEET, cx));
    assert!(!is_shown(SHEET, cx));

    // Adding a hold opens the speed sheet on it.
    click(HOLD, cx);
    assert!(is_shown(SHEET, cx));
    assert!(!is_shown(ZOOM_SHEET, cx));

    // The colours panel (#68) takes its place, and gives it back.
    click(crate::editor::colours::COLOURS, cx);
    assert!(!is_shown(SHEET, cx));
    assert!(is_shown(crate::editor::colours::PANEL, cx));
    click(SPEED, cx);
    assert!(is_shown(SHEET, cx));
    assert!(!is_shown(crate::editor::colours::PANEL, cx));

    // And so does the transitions sheet (#71).
    click(crate::editor::transitions::TILE, cx);
    assert!(!is_shown(SHEET, cx));
    assert!(is_shown(crate::editor::transitions::SHEET, cx));
    click(SPEED, cx);
    assert!(is_shown(SHEET, cx));
    assert!(!is_shown(crate::editor::transitions::SHEET, cx));
}
