//! Export options (#63) as a person meets them: Export opens a panel that
//! says what the file will be and where it goes, and what is offered once
//! the file is written.

use recorder_core::edit::export_options::Format;
use recorder_core::library::testing::FakeBin;
use recorder_media::Codec;

use super::*;
use crate::editor::export_panel::{
    CHOOSE_FOLDER, CLOSE, DONE, DONE_TEXT, ESTIMATE, FOLDER, LAST, NAME, NOTE, OPEN_FOLDER, PANEL,
    PickedFolder, REPLACE, Revealed, SHARE, START, TestSizes, format_id, height_button_id,
    height_id, rate_button_id, rate_id, size_button_id, size_id,
};

/// Types `text` in place of what the field with the keyboard holds.
fn type_over(text: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| {
        window.press("secondary-a", cx);
        window.press("backspace", cx);
        window.input(text, cx);
    });
}

fn is_selected(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| window.find(id).selected() == Some(true))
}

/// Presses Export in the panel and waits for the file to be written.
fn export_and_wait(cx: &mut TestAppContext) {
    click(START, cx);
    until("exported", cx, |cx| is_shown(DONE, cx));
}

fn facts(file: &Path) -> recorder_media::Facts {
    recorder_media::open(file).unwrap().facts().clone()
}

#[gpui_kit::test]
fn export_opens_a_panel_that_starts_as_the_reference_says(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);

    click(EXPORT, cx);

    assert!(is_shown(PANEL, cx));
    assert_eq!(shown(NAME, cx), "a (edited)");
    // Beside the original.
    assert_eq!(
        shown(FOLDER, cx),
        f.folder().join("Deadlock").to_string_lossy()
    );
    assert!(is_selected(format_id(Format::H264), cx));
    assert!(is_selected(height_id(None), cx));
    assert!(is_selected(rate_id(None), cx));
    assert!(is_selected(size_id(None), cx));
    // The whole video, as it is: a copy, as big as the file.
    let bytes = fs::metadata(&video).unwrap().len();
    assert_eq!(
        shown(ESTIMATE, cx),
        format!(
            "About {}, copied without re-encoding",
            recorder_core::edit::export_options::size_text(bytes)
        )
    );
    // Nothing is written until Export is pressed, and Cancel leaves.
    click(CLOSE, cx);
    assert!(!is_shown(PANEL, cx));
    assert_eq!(f.names("Deadlock"), ["a.mp4"]);
}

#[gpui_kit::test]
fn the_export_takes_the_name_typed_and_the_folder_chosen(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    let elsewhere = f.dir.path().join("elsewhere");
    cx.update(|cx| cx.set_global(PickedFolder(elsewhere.clone())));
    click(EXPORT, cx);

    click(NAME, cx);
    // An S typed in the field is a letter, not a cut.
    type_over("best fights", cx);
    click(CHOOSE_FOLDER, cx);
    assert_eq!(shown(FOLDER, cx), elsewhere.to_string_lossy());
    export_and_wait(cx);

    assert_eq!(parts(cx).len(), 1);
    assert_eq!(shown(DONE_TEXT, cx), "Saved as best fights.mp4");
    assert!(elsewhere.join("best fights.mp4").is_file());
    assert_eq!(f.names("Deadlock"), ["a.mp4"]);
}

#[gpui_kit::test]
fn a_format_a_height_and_a_frame_rate_under_the_source_s_can_be_chosen(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let made = TestVideo {
        width: 1280,
        height: 720,
        frame_rate: 60,
        seconds: 1,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let video = f.folder().join("Deadlock").join("a.mp4");
    fs::create_dir_all(video.parent().unwrap()).unwrap();
    fs::copy(made.path(), &video).unwrap();
    f.edit(&video, cx);
    click(EXPORT, cx);

    // Only what is under the source's is offered.
    assert!(is_shown(height_id(Some(480)), cx));
    assert!(!is_shown(height_id(Some(720)), cx));
    assert!(!is_shown(height_id(Some(1080)), cx));
    assert!(is_shown(rate_id(Some(30)), cx));
    assert!(!is_shown(rate_id(Some(60)), cx));
    let before = shown(ESTIMATE, cx);

    click(format_id(Format::Hevc), cx);
    click(height_id(Some(480)), cx);
    click(rate_id(Some(30)), cx);

    assert!(is_selected(format_id(Format::Hevc), cx));
    assert!(!is_selected(format_id(Format::H264), cx));
    // The estimate follows what is chosen.
    let after = shown(ESTIMATE, cx);
    assert!(after.starts_with("About ") && after != before, "{after}");
    export_and_wait(cx);
    let facts = facts(&video.with_file_name("a (edited).mp4"));
    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::Hevc);
    assert_eq!((picture.width, picture.height), (852, 480));
    assert_eq!(picture.frame_rate.per_second(), 30.0);
}

#[gpui_kit::test]
fn a_gif_is_exported_as_one_and_has_no_size_or_picture_to_choose(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.edit(&video, cx);
    click(EXPORT, cx);

    click(format_id(Format::Gif), cx);

    assert!(is_disabled_id(size_button_id(Some(0)), cx));
    assert!(is_disabled_id(height_button_id(None), cx));
    assert!(is_disabled_id(rate_button_id(None), cx));
    // 320 by 240, 30 a second, two seconds, a quarter byte a pixel.
    assert_eq!(shown(ESTIMATE, cx), "About 1.2 MB");
    assert_eq!(
        shown(NOTE, cx),
        "A GIF has no sound and holds the last 20 s at most."
    );
    export_and_wait(cx);
    assert_eq!(f.names("Deadlock"), ["a (edited).gif", "a.mp4"]);
    let facts = facts(&video.with_file_name("a (edited).gif"));
    assert!(facts.sound_tracks.is_empty());
    // A GIF is not a video the share panel takes.
    assert!(is_disabled(SHARE, cx));
}

fn is_disabled_id(id: ElementId, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| window.find(id).disabled() == Some(true))
}

#[gpui_kit::test]
fn a_length_that_cannot_fit_the_size_offers_the_last_part_that_does(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    // The smallest size is 40 kB here, which four seconds cannot fit:
    // 320 by 240 at 30 needs 81 kbit/s and the sound 64.
    cx.update(|cx| cx.set_global(TestSizes([500_000_000, 100_000_000, 50_000_000, 40_000])));
    click(EXPORT, cx);
    assert!(!is_shown(LAST, cx));

    click(size_id(Some(1)), cx);
    // A size that has room: no offer, and Export is on.
    assert!(!is_shown(LAST, cx));
    assert!(!is_disabled(START, cx));
    click(size_id(Some(3)), cx);

    assert!(is_selected(size_id(Some(3)), cx));
    assert_eq!(label(LAST, cx), "Export the last 2 s");
    assert!(is_disabled(START, cx));
    assert!(
        shown(NOTE, cx).starts_with("0:04.0 does not fit"),
        "{}",
        shown(NOTE, cx)
    );

    click(LAST, cx);
    until("exported", cx, |cx| is_shown(DONE, cx));

    let export = video.with_file_name("a (edited).mp4");
    let length = facts(&export).length.as_secs_f64();
    assert!((length - 2.).abs() < 0.1, "{length} s");
    assert!(fs::metadata(&export).unwrap().len() <= 40_000);
    // A size carries the mix only.
    assert_eq!(facts(&export).sound_tracks.len(), 1);
    // The edit itself is as it was.
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
}

#[gpui_kit::test]
fn after_an_export_open_folder_done_and_share_are_offered(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.edit(&video, cx);
    let export = video.with_file_name("a (edited).mp4");
    click(EXPORT, cx);
    export_and_wait(cx);

    assert_eq!(shown(DONE_TEXT, cx), "Saved as a (edited).mp4");
    assert!(is_shown(SHARE, cx) && is_shown(OPEN_FOLDER, cx));
    click(OPEN_FOLDER, cx);
    let revealed = cx.update(|cx| cx.try_global::<Revealed>().map(|shown| shown.0.clone()));
    assert_eq!(revealed, Some(export.clone()));

    // Done goes back to the edit.
    click(DONE, cx);
    assert!(!is_shown(DONE, cx));
    assert!(is_shown(EDITOR, cx));

    // Share hands the export to the share panel.
    click(EXPORT, cx);
    export_and_wait(cx);
    click(SHARE, cx);
    assert!(is_shown(crate::share::PANEL, cx));
    assert!(!is_shown(EDITOR, cx));
    assert!(
        shown(crate::share::TITLE, cx).contains("a (edited) (2)"),
        "{}",
        shown(crate::share::TITLE, cx)
    );
}

#[gpui_kit::test]
fn replace_the_original_bins_it_once_the_export_is_written(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = cut_in_two(&mut f, cx);
    let bin = FakeBin::new(f.dir.path().join("data").join("bin"));
    click(part_id(0), cx);
    click(DELETE, cx);
    click(EXPORT, cx);

    click(REPLACE, cx);
    assert!(in_window(cx, |window, _| window.find(REPLACE).checked() == Some(true)));
    click(START, cx);
    // While the export is made the original is where it was.
    assert!(bin.holds().is_empty());
    assert!(video.is_file());
    until("exported", cx, |cx| is_shown(DONE, cx));

    assert_eq!(bin.holds(), ["a.mp4"]);
    assert_eq!(
        shown(DONE_TEXT, cx),
        "Saved as a.mp4, in place of the original"
    );
    // The export has the original's name, and nothing else is there.
    assert_eq!(f.names("Deadlock"), ["a.mp4"]);
    let length = facts(&video).length.as_secs_f64();
    assert!((length - 2.).abs() < 0.1, "{length} s");
    // The video the editor had is gone: Done leaves the editor.
    click(DONE, cx);
    assert!(!is_shown(EDITOR, cx));
}

#[gpui_kit::test]
fn an_original_the_bin_will_not_take_stays_and_the_export_keeps_its_name(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let bin = FakeBin::new(f.dir.path().join("bin"));
    bin.refuse("a.mp4");
    f.files = f.files.clone().with_bin(bin.clone());
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.edit(&video, cx);
    click(EXPORT, cx);
    click(REPLACE, cx);

    export_and_wait(cx);

    assert_eq!(f.names("Deadlock"), ["a (edited).mp4", "a.mp4"]);
    assert_eq!(
        shown(DONE_TEXT, cx),
        "Saved as a (edited).mp4. The original was not replaced: the Recycle Bin will not take it"
    );
    assert!(bin.holds().is_empty());
}
