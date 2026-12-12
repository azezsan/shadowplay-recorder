//! Drafts (#62) as a person meets them: the edit is there again when the
//! video is reopened, and Back asks before work is left.

use recorder_core::edit::Edit;

use super::*;
use crate::editor::drafts::{
    CONTINUE, KEEP_EDITING, LEAVE, QUESTION, QUESTION_TITLE, SAVE_AFTER, START_OVER,
};

const FOUR_SECONDS: Duration = Duration::from_secs(4);

/// The draft kept for `video`, as its parts' lengths in seconds.
fn draft(f: &Fixture, video: &Path) -> Option<Vec<f64>> {
    let edit: Edit = f.files.drafts.of(video, FOUR_SECONDS)?;
    Some(edit.parts.iter().map(|part| part.length()).collect())
}

/// Lets `time` pass on the app's clock.
fn wait(time: Duration, cx: &mut TestAppContext) {
    cx.executor().advance_clock(time);
    cx.run_until_parked();
}

/// Asks for the editor on `video` again, as a card's Edit does.
fn reopen(video: &Path, cx: &mut TestAppContext) {
    cx.update(|cx| crate::editor::open(video.to_path_buf(), cx));
    cx.run_until_parked();
    assert!(is_shown(EDITOR, cx));
}

/// Cuts a four-second video in two, deletes the first half and leaves the
/// editor.
fn leave_an_edit(f: &mut Fixture, cx: &mut TestAppContext) -> PathBuf {
    let video = cut_in_two(f, cx);
    click(part_id(0), cx);
    click(DELETE, cx);
    click(BACK, cx);
    click(LEAVE, cx);
    assert!(!is_shown(EDITOR, cx));
    video
}

#[gpui_kit::test]
fn the_draft_is_saved_one_second_after_the_last_change(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    let almost = SAVE_AFTER - Duration::from_millis(100);

    press("right", cx);
    press("s", cx);
    wait(almost, cx);
    assert_eq!(draft(&f, &video), None);

    // Another change within the second: the second starts again.
    press("right", cx);
    press("s", cx);
    wait(almost, cx);
    assert_eq!(draft(&f, &video), None);

    wait(Duration::from_millis(100), cx);
    assert_eq!(draft(&f, &video), Some(vec![1., 1., 2.]));
}

#[gpui_kit::test]
fn reopening_the_video_asks_and_continue_brings_the_edit_back_as_one_undo_step(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    // Left within the second: closing the editor saved the draft.
    let video = leave_an_edit(&mut f, cx);

    reopen(&video, cx);

    assert_eq!(shown(QUESTION_TITLE, cx), "Continue your last edit?");
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
    // Nothing is done to the edit until the question is answered.
    press("right", cx);
    press("s", cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);

    click(CONTINUE, cx);

    assert!(!is_shown(QUESTION, cx));
    assert_eq!(parts(cx), ["Part 1 of 1, 0:02.0"]);
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:02.0");
    until("showed the edit", cx, |cx| is_shown(PICTURE, cx));

    click(UNDO, cx);

    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
    assert!(is_disabled(UNDO, cx));
}

#[gpui_kit::test]
fn start_over_gives_the_whole_video_and_forgets_the_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = leave_an_edit(&mut f, cx);
    reopen(&video, cx);

    click(START_OVER, cx);

    assert!(!is_shown(QUESTION, cx));
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
    assert!(is_disabled(UNDO, cx));
    assert_eq!(draft(&f, &video), None);

    // Nothing was changed, so Back leaves at once, and nothing is asked
    // the next time.
    click(BACK, cx);
    assert!(!is_shown(EDITOR, cx));
    reopen(&video, cx);
    assert!(!is_shown(QUESTION, cx));
}

#[gpui_kit::test]
fn a_draft_not_answered_for_is_asked_about_again(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let other = f.put_video("Deadlock/b.mp4", 2);
    let video = leave_an_edit(&mut f, cx);
    reopen(&video, cx);
    assert!(is_shown(QUESTION, cx));

    // Another video takes the editor while the question is open: the
    // whole video under the question is not what the draft becomes.
    reopen(&other, cx);
    assert!(!is_shown(QUESTION, cx));

    reopen(&video, cx);
    assert_eq!(shown(QUESTION_TITLE, cx), "Continue your last edit?");
}

#[gpui_kit::test]
fn back_with_changes_asks_before_leaving(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);

    click(BACK, cx);

    assert_eq!(shown(QUESTION_TITLE, cx), "Leave without exporting?");
    assert!(is_shown(EDITOR, cx));

    // Keep editing: the edit is as it was.
    click(KEEP_EDITING, cx);
    assert!(!is_shown(QUESTION, cx));
    assert_eq!(parts(cx), ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0"]);

    // Escape answers the same, and never leaves.
    click(BACK, cx);
    press("escape", cx);
    assert!(!is_shown(QUESTION, cx));
    assert!(is_shown(EDITOR, cx));

    click(BACK, cx);
    click(LEAVE, cx);
    assert!(!is_shown(EDITOR, cx));
}

#[gpui_kit::test]
fn back_asks_nothing_once_every_change_was_undone(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = cut_in_two(&mut f, cx);
    wait(SAVE_AFTER, cx);
    assert!(draft(&f, &video).is_some());
    press("ctrl-z", cx);

    click(BACK, cx);

    assert!(!is_shown(EDITOR, cx));
    // The video is as it was, so there is nothing to continue.
    assert_eq!(draft(&f, &video), None);
}

#[gpui_kit::test]
fn a_successful_export_deletes_its_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = cut_in_two(&mut f, cx);
    click(part_id(0), cx);
    click(DELETE, cx);
    wait(SAVE_AFTER, cx);
    assert_eq!(draft(&f, &video), Some(vec![2.]));

    // Export opens its options (#63), and Done follows the export.
    click(EXPORT, cx);
    click(export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));
    click(export_panel::DONE, cx);

    assert_eq!(draft(&f, &video), None);
    // What was made is in a file: Back leaves at once and the video opens
    // whole the next time.
    click(BACK, cx);
    assert!(!is_shown(EDITOR, cx));
    assert_eq!(draft(&f, &video), None);
    reopen(&video, cx);
    assert!(!is_shown(QUESTION, cx));
}

#[gpui_kit::test]
fn a_change_after_an_export_is_a_draft_again(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = cut_in_two(&mut f, cx);
    // Export opens its options (#63), and Done follows the export.
    click(EXPORT, cx);
    click(export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));
    click(export_panel::DONE, cx);
    assert_eq!(draft(&f, &video), None);

    press("home", cx);
    press("right", cx);
    press("s", cx);
    wait(SAVE_AFTER, cx);

    assert_eq!(draft(&f, &video), Some(vec![1., 1., 2.]));
    click(BACK, cx);
    assert!(is_shown(QUESTION, cx));
}

#[gpui_kit::test]
fn a_cancelled_export_keeps_the_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 20);
    f.edit(&video, cx);
    press("right", cx);
    press("s", cx);
    click(part_id(0), cx);
    click(DELETE, cx);
    wait(SAVE_AFTER, cx);

    click(EXPORT, cx);
    click(export_panel::START, cx);
    click(EXPORT, cx);
    until("stopped", cx, |cx| label(EXPORT, cx) == "Export");

    let kept = f.files.drafts.of(&video, Duration::from_secs(20));
    assert!(kept.is_some());
    click(BACK, cx);
    assert!(is_shown(QUESTION, cx));
}

#[gpui_kit::test]
fn a_renamed_video_is_offered_its_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = leave_an_edit(&mut f, cx);
    let renamed = video.with_file_name("the best fight.mp4");
    fs::rename(&video, &renamed).unwrap();

    reopen(&renamed, cx);
    click(CONTINUE, cx);

    assert_eq!(shown(TITLE, cx), "Edit the best fight");
    assert_eq!(parts(cx), ["Part 1 of 1, 0:02.0"]);
}
