//! Text (#65) as a person adds it: the Text tile, typing, the panel's
//! choices and the chip on the timeline. What the edit holds is read
//! from the chips and the panel, from the draft the editor saves, and
//! from the file an export writes.

use gpui_kit::point;
use recorder_core::edit::text::{Colour, Font, Motion, Place, Style, Text};
use recorder_media::{DecodeOptions, Decoded};

use super::*;
use crate::editor::drafts::SAVE_AFTER;
use crate::editor::text::*;

const EIGHT_SECONDS: Duration = Duration::from_secs(8);

/// The editor on an eight-second video with a text added at two seconds.
fn with_a_text(f: &mut Fixture, cx: &mut TestAppContext) -> PathBuf {
    let video = f.put_video("Deadlock/a.mp4", 8);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    press("right", cx);
    press("right", cx);
    click(TEXT, cx);
    video
}

fn type_words(words: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| window.input(words, cx));
}

/// The texts of the draft the editor saved for `video`.
fn saved_texts(f: &Fixture, video: &Path, cx: &mut TestAppContext) -> Vec<Text> {
    cx.executor().advance_clock(SAVE_AFTER);
    cx.run_until_parked();
    let draft = f.files.drafts.of(video, EIGHT_SECONDS);
    draft.map(|edit| edit.texts).unwrap_or_default()
}

fn is_picked(id: ElementId, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| window.find(id).selected() == Some(true))
}

/// Drags from the middle of `id` by `seconds` of the timeline's scale.
fn drag_by(id: ElementId, seconds: f32, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| {
        let wide = window.find(PARTS).bounds().size.width;
        let from = window.find(id).bounds().center();
        let to = point(from.x + wide * (seconds / 8.), from.y);
        window.drag(from, to, cx);
    });
}

#[gpui_kit::test]
fn the_text_tile_adds_a_text_at_the_playhead_for_five_seconds_ready_to_type(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = with_a_text(&mut f, cx);

    assert_eq!(label(chip_id(0), cx), "Text, 0:02.0 to 0:07.0");
    assert!(is_picked(chip_id(0), cx));
    assert!(is_shown(PANEL, cx));

    // No click first: the keyboard is already in the words.
    type_words("Nice shot", cx);

    assert_eq!(label(chip_id(0), cx), "Text Nice shot, 0:02.0 to 0:07.0");
    let texts = saved_texts(&f, &video, cx);
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].words, "Nice shot");
    assert_eq!((texts[0].start, texts[0].end), (2.0, 7.0));
}

#[gpui_kit::test]
fn t_adds_a_text_and_letters_typed_into_it_are_not_the_editor_s_keys(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 8);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    press("right", cx);

    press("t", cx);
    // S splits and Space plays, anywhere but in the words.
    for key in ["s", "space", "t"] {
        press(key, cx);
    }

    assert_eq!(parts(cx).len(), 1, "S did not split");
    assert_eq!(label(PLAY, cx), "Play", "Space did not play");
    assert!(!is_shown(chip_id(1), cx), "T did not add another text");

    // Escape gives the keys back and lets go of the text.
    press("escape", cx);
    assert!(!is_shown(PANEL, cx));
    assert!(is_shown(chip_id(0), cx));
    press("s", cx);
    assert_eq!(parts(cx).len(), 2);
}

#[gpui_kit::test]
fn the_panel_sets_font_size_colour_style_place_and_motions(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = with_a_text(&mut f, cx);
    type_words("GG", cx);

    // A new text has the usual look, and the panel shows it.
    assert!(is_picked(font_id(0), cx));
    assert!(is_picked(place_id(2), cx));
    assert_eq!(shown(SIZE_SHOWN, cx), "8%");

    click(font_id(1), cx);
    click(colour_id(2), cx);
    click(style_id(1), cx);
    click(place_id(0), cx);
    click(motion_in_id(1), cx);
    click(motion_out_id(3), cx);
    // Near the right end of the size slider.
    in_window(cx, |window, cx| {
        let size = window.find(SIZE).bounds();
        let at = point(size.right() - size.size.width * 0.1, size.center().y);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });

    assert!(is_picked(font_id(1), cx) && !is_picked(font_id(0), cx));
    assert!(is_picked(colour_id(2), cx));
    assert!(is_picked(style_id(1), cx));
    assert!(is_picked(place_id(0), cx));
    assert!(is_picked(motion_in_id(1), cx));
    assert!(is_picked(motion_out_id(3), cx));
    let text = saved_texts(&f, &video, cx).remove(0);
    assert_eq!(text.words, "GG");
    assert_eq!(text.font, Font::Anton);
    assert_eq!(text.colour, Colour([255, 214, 10]));
    assert_eq!(text.style, Style::Box);
    assert_eq!(text.place, Place::Top);
    assert_eq!(text.motion_in, Motion::Fade);
    assert_eq!(text.motion_out, Motion::Pop);
    assert!(text.size > 0.18 && text.size <= 0.25, "size {}", text.size);
    assert_eq!(shown(SIZE_SHOWN, cx), format!("{:.0}%", text.size * 100.));
}

#[gpui_kit::test]
fn words_typed_are_one_undo_step_and_adding_the_text_another(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    type_words("G", cx);
    type_words("G", cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:02.0 to 0:07.0");

    click(UNDO, cx);
    assert_eq!(label(chip_id(0), cx), "Text, 0:02.0 to 0:07.0");

    click(UNDO, cx);
    assert!(!is_shown(chip_id(0), cx));
    assert!(!is_shown(PANEL, cx));
    assert!(is_disabled(UNDO, cx));

    click(REDO, cx);
    click(REDO, cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:02.0 to 0:07.0");
}

#[gpui_kit::test]
fn a_chip_is_moved_by_its_middle_and_trimmed_by_its_edges(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    type_words("GG", cx);

    drag_by(chip_id(0), 1., cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:03.0 to 0:08.0");

    // It stays inside the edit.
    drag_by(chip_id(0), 4., cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:03.0 to 0:08.0");

    drag_by(chip_start_id(0), 2., cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:05.0 to 0:08.0");

    drag_by(chip_end_id(0), -1., cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:05.0 to 0:07.0");

    // Each drag is one step.
    click(UNDO, cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:05.0 to 0:08.0");
    click(UNDO, cx);
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:03.0 to 0:08.0");
}

#[gpui_kit::test]
fn a_press_on_a_chip_chooses_its_text_and_delete_removes_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    type_words("GG", cx);
    press("escape", cx);
    assert!(!is_shown(PANEL, cx));
    assert!(is_disabled(DELETE, cx));
    press("home", cx);
    click(TEXT, cx);
    type_words("WP", cx);
    // The two overlap, so each has a row of its own.
    let (first, second) = in_window(cx, |window, _| {
        let row = |place| window.find(chip_id(place)).bounds().top();
        (row(0), row(1))
    });
    assert!(second > first);

    click(chip_id(0), cx);

    assert!(is_picked(chip_id(0), cx) && !is_picked(chip_id(1), cx));
    assert!(is_shown(PANEL, cx));
    // The keys are the editor's after a press on a chip: Delete removes
    // the text, not a letter.
    press("delete", cx);

    assert_eq!(label(chip_id(0), cx), "Text WP, 0:00.0 to 0:05.0");
    assert!(!is_shown(chip_id(1), cx));
    assert!(!is_shown(PANEL, cx));

    click(chip_id(0), cx);
    click(DELETE, cx);
    assert!(!is_shown(chip_id(0), cx));
    assert_eq!(parts(cx).len(), 1, "the part stayed");
}

#[gpui_kit::test]
fn a_text_box_left_empty_is_no_work(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = with_a_text(&mut f, cx);

    assert!(saved_texts(&f, &video, cx).is_empty());
    // Back leaves without asking.
    click(BACK, cx);
    assert!(!is_shown(EDITOR, cx));
}

#[gpui_kit::test]
fn an_export_has_the_text_in_its_pictures(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    click(TEXT, cx);
    type_words("GG", cx);
    click(style_id(0), cx);

    // Export opens its options (#63); as they are, they start it.
    click(EXPORT, cx);
    click(crate::editor::export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));

    assert_eq!(shown(EXPORT_STATE, cx), "Saved as a (edited).mp4");
    let export = video.with_file_name("a (edited).mp4");
    let mut decoder = recorder_media::open(&export)
        .unwrap()
        .decoder(DecodeOptions::default())
        .unwrap();
    let mut pictures = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            pictures.push(picture);
        }
    }
    // The video is red, then green: white is only where the words are.
    let white = |picture: &recorder_media::Picture| {
        let pixels = picture.bgra.as_chunks::<4>().0.iter();
        pixels.filter(|p| p[0].min(p[1]).min(p[2]) > 200).count()
    };
    assert!(white(&pictures[15]) > 100, "{} white", white(&pictures[15]));
    assert!(white(&pictures[45]) > 100);
}

#[gpui_kit::test]
fn the_text_panel_and_the_zoom_sheet_take_each_other_s_place(cx: &mut TestAppContext) {
    use crate::editor::zoom;

    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    assert!(is_shown(PANEL, cx));

    click(zoom::TILE, cx);

    assert!(is_shown(zoom::SHEET, cx));
    assert!(!is_shown(PANEL, cx));

    click(chip_id(0), cx);

    assert!(is_shown(PANEL, cx));
    assert!(!is_shown(zoom::SHEET, cx));
}

#[gpui_kit::test]
fn the_text_panel_and_the_colours_panel_take_each_other_s_place(cx: &mut TestAppContext) {
    use crate::editor::colours;

    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    assert!(is_shown(PANEL, cx));

    click(colours::COLOURS, cx);

    assert!(is_shown(colours::PANEL, cx));
    assert!(!is_shown(PANEL, cx));

    click(chip_id(0), cx);

    assert!(is_shown(PANEL, cx));
    assert!(!is_shown(colours::PANEL, cx));

    // And a new text shuts the colours panel too.
    click(colours::COLOURS, cx);
    assert!(!is_shown(PANEL, cx));
    press("end", cx);
    click(TEXT, cx);
    assert!(is_shown(PANEL, cx));
    assert!(!is_shown(colours::PANEL, cx));
}

#[gpui_kit::test]
fn a_text_s_chip_and_a_blur_s_share_the_rows_and_one_is_chosen_at_a_time(cx: &mut TestAppContext) {
    use crate::editor::blur;

    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    type_words("GG", cx);
    assert!(is_picked(chip_id(0), cx));

    // A box dragged over the middle of the preview makes a blur, whose
    // chip is the chosen one.
    click(blur::TILE, cx);
    let area = in_window(cx, |window, _| window.find(PREVIEW).bounds());
    let middle = area.center();
    let to = point(
        middle.x + area.size.width / 8.,
        middle.y + area.size.height / 8.,
    );
    in_window(cx, |window, cx| window.drag(middle, to, cx));

    let blur_is_picked = |cx: &mut TestAppContext| {
        in_window(cx, |window, _| {
            window.find(blur::chip_id(0)).selected() == Some(true)
        })
    };
    assert!(blur_is_picked(cx));
    assert!(!is_picked(chip_id(0), cx));
    assert!(!is_shown(PANEL, cx));

    // Both chips are in the one chip area, in rows of their own.
    let (area, text, blur) = in_window(cx, |window, _| {
        (
            window.find(blur::CHIPS).bounds(),
            window.find(chip_id(0)).bounds(),
            window.find(blur::chip_id(0)).bounds(),
        )
    });
    assert!(area.contains(&text.center()) && area.contains(&blur.center()));
    assert_ne!(text.top(), blur.top());

    // Delete takes the blur, not the text and not a letter of it.
    press("delete", cx);
    assert!(!is_shown(blur::chip_id(0), cx));
    assert_eq!(label(chip_id(0), cx), "Text GG, 0:02.0 to 0:07.0");

    click(blur::TILE, cx);
    in_window(cx, |window, cx| window.drag(middle, to, cx));
    assert!(blur_is_picked(cx));
    click(chip_id(0), cx);
    assert!(is_picked(chip_id(0), cx));
    assert!(!blur_is_picked(cx));
}

#[gpui_kit::test]
fn the_text_panel_and_the_transitions_sheet_take_each_other_s_place(cx: &mut TestAppContext) {
    use crate::editor::transitions;

    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    assert!(is_shown(PANEL, cx));

    click(transitions::TILE, cx);

    assert!(is_shown(transitions::SHEET, cx));
    assert!(!is_shown(PANEL, cx));

    click(chip_id(0), cx);

    assert!(is_shown(PANEL, cx));
    assert!(!is_shown(transitions::SHEET, cx));
}

#[gpui_kit::test]
fn the_text_panel_and_the_speed_sheet_take_each_other_s_place(cx: &mut TestAppContext) {
    use crate::editor::pace;

    let mut f = Fixture::new();
    with_a_text(&mut f, cx);
    assert!(is_shown(PANEL, cx));

    click(pace::SPEED, cx);

    assert!(is_shown(pace::SHEET, cx));
    assert!(!is_shown(PANEL, cx));

    click(chip_id(0), cx);

    assert!(is_shown(PANEL, cx));
    assert!(!is_shown(pace::SHEET, cx));
}
