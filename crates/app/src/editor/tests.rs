//! The editor as a person uses it: opened from a card and the player,
//! worked with clicks and keys, and read from what the window shows. The
//! videos are made when the tests run, and an export is checked by
//! reading the facts of the file it wrote.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{Modifiers, MouseButton, TestAppContext};
use recorder_core::library::Kind;
use recorder_core::settings::Settings;
use recorder_media::testing::{TestCodec, TestVideo};
use tempfile::TempDir;

use super::*;
use crate::app::AppEvent;
use crate::app::tests::{click, send, shown, start_app_with};
use crate::pages::library;
use crate::player;

const HOUR: Duration = Duration::from_secs(60 * 60);

/// The app with a recordings folder in a temp folder.
struct Fixture {
    dir: TempDir,
    files: LibraryFiles,
    events: Option<Sender<AppEvent>>,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("videos")).unwrap();
        let files = LibraryFiles::in_folder(&dir.path().join("data"));
        Self {
            dir,
            files,
            events: None,
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("videos").canonicalize().unwrap()
    }

    /// Puts a video this many seconds long, with sound, in the recordings
    /// folder.
    fn put_video(&self, path: &str, seconds: u32) -> PathBuf {
        let video = TestVideo {
            seconds,
            ..TestVideo::new(TestCodec::H264)
        };
        let made = video.make();
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(made.path(), &path).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - HOUR).unwrap();
        path
    }

    fn start(&mut self, cx: &mut TestAppContext) {
        let settings = Settings {
            recordings_folder: Some(self.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let settings = crate::settings::SettingsStore::detached(settings);
        self.events = Some(start_app_with(
            settings,
            self.files.clone(),
            None,
            false,
            cx,
        ));
    }

    /// Starts the app and opens the editor on `video`.
    fn edit(&mut self, video: &Path, cx: &mut TestAppContext) {
        self.start(cx);
        cx.update(|cx| crate::editor::open(video.to_path_buf(), cx));
        cx.run_until_parked();
        assert!(is_shown(EDITOR, cx));
    }

    /// The names of the files beside the video in `folder`.
    fn names(&self, folder: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.folder().join(folder))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

fn in_window<R>(cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    let window = cx.windows()[0];
    let result = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    result
}

fn is_shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| {
        window.try_find(id).is_some_and(|element| element.visible())
    })
}

fn label(id: impl Into<ElementId>, cx: &mut TestAppContext) -> String {
    let id = id.into();
    in_window(cx, |window, _| {
        window.find(id).label().unwrap_or_default().to_string()
    })
}

fn is_disabled(id: &'static str, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| window.find(id).disabled() == Some(true))
}

fn is_chosen(place: usize, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| {
        window.find(part_id(place)).selected() == Some(true)
    })
}

fn press(key: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| window.press(key, cx));
}

/// What the part cards say, from the left.
fn parts(cx: &mut TestAppContext) -> Vec<String> {
    let mut said = Vec::new();
    while is_shown(part_id(said.len()), cx) {
        said.push(label(part_id(said.len()), cx));
    }
    said
}

/// Draws the window until `done`, letting the editor's timers run. The
/// decoder and the export work on their own threads in real time.
fn until(what: &str, cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let started = Instant::now();
    while !done(cx) {
        assert!(
            started.elapsed() < crate::window::testing::REAL_WORK_WITHIN,
            "never {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
    }
}

/// Where the playhead is, in seconds, read from the time shown.
fn playhead(cx: &mut TestAppContext) -> f64 {
    let time = shown(TIME, cx);
    let at = time.split(" / ").next().unwrap();
    let (minutes, seconds) = at.split_once(':').unwrap();
    minutes.parse::<f64>().unwrap() * 60. + seconds.parse::<f64>().unwrap()
}

/// The editor on a four-second video cut in two at two seconds.
fn cut_in_two(f: &mut Fixture, cx: &mut TestAppContext) -> PathBuf {
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    press("right", cx);
    press("right", cx);
    click(SPLIT, cx);
    video
}

#[gpui_kit::test]
fn edit_on_a_card_opens_the_editor_with_a_preview_one_part_and_the_tiles(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.put_video("Deadlock/a match.mp4", 4);
    f.start(cx);
    until("listed the video", cx, |cx| {
        is_shown(library::card_id(0), cx)
    });

    in_window(cx, |window, cx| window.hover(library::card_id(0), cx));
    click(library::edit_id(0), cx);

    assert_eq!(shown(TITLE, cx), "Edit a match");
    assert!(!is_shown(player::PLAYER, cx), "the card was not opened");
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
    assert_eq!(label(SPLIT, cx), "Split");
    assert_eq!(label(DELETE, cx), "Delete");
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:04.0");
}

#[gpui_kit::test]
fn edit_in_a_card_s_menu_opens_the_editor(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    f.put_video("Deadlock/a.mp4", 2);
    f.start(cx);
    until("listed the video", cx, |cx| {
        is_shown(library::card_id(0), cx)
    });

    in_window(cx, |window, cx| window.right_click(library::card_id(0), cx));
    in_window(cx, |window, cx| {
        let entry = window.find_by_label(library::MENU_EDIT).bounds().center();
        window.pointer_down(entry, MouseButton::Left, cx);
        window.pointer_up(entry, MouseButton::Left, cx);
    });

    assert_eq!(shown(TITLE, cx), "Edit a");
}

#[gpui_kit::test]
fn edit_in_the_player_opens_the_editor_and_back_gives_the_player_the_keys_again(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a match.mp4", 2);
    f.start(cx);
    send(f.events.as_ref().unwrap(), AppEvent::PlayVideo(video), cx);
    until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));

    click(player::EDIT, cx);

    assert_eq!(shown(TITLE, cx), "Edit a match");

    click(BACK, cx);

    assert!(!is_shown(EDITOR, cx));
    // The player waited under the editor, paused, and has the keyboard
    // again: Space plays.
    assert_eq!(label(player::PLAY, cx), "Play");
    press("space", cx);
    assert_eq!(label(player::PLAY, cx), "Pause");
}

#[gpui_kit::test]
fn e_in_the_player_opens_the_editor(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.start(cx);
    send(f.events.as_ref().unwrap(), AppEvent::PlayVideo(video), cx);
    until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));

    press("e", cx);

    assert!(is_shown(EDITOR, cx));
}

#[gpui_kit::test]
fn split_cuts_the_part_under_the_playhead_in_two(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    press("right", cx);
    assert_eq!(shown(TIME, cx), "0:01.0 / 0:04.0");

    click(SPLIT, cx);

    assert_eq!(parts(cx), ["Part 1 of 2, 0:01.0", "Part 2 of 2, 0:03.0"]);
    // The edit runs as long as before: a cut removes nothing.
    assert_eq!(shown(TIME, cx), "0:01.0 / 0:04.0");

    // The S key cuts too.
    press("right", cx);
    press("s", cx);

    assert_eq!(
        parts(cx),
        [
            "Part 1 of 3, 0:01.0",
            "Part 2 of 3, 0:01.0",
            "Part 3 of 3, 0:02.0"
        ]
    );
}

#[gpui_kit::test]
fn a_cut_on_another_cut_or_at_the_very_start_is_ignored(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);

    // On the cut that is there.
    click(SPLIT, cx);
    // At the start, where the part before would be nothing.
    press("home", cx);
    click(SPLIT, cx);

    assert_eq!(parts(cx), ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0"]);
}

#[gpui_kit::test]
fn delete_removes_the_chosen_part_and_closes_the_gap(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);
    assert!(is_disabled(DELETE, cx), "nothing is chosen");

    click(part_id(0), cx);
    assert!(is_chosen(0, cx));
    assert!(!is_chosen(1, cx));
    click(DELETE, cx);

    assert_eq!(parts(cx), ["Part 1 of 1, 0:02.0"]);
    // The playhead was on the cut: it is at the start of what is left.
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:02.0");
    until("showed the part left", cx, |cx| is_shown(PICTURE, cx));
}

#[gpui_kit::test]
fn one_part_always_remains(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    cut_in_two(&mut f, cx);

    // Both parts chosen, the second with Ctrl held.
    click(part_id(0), cx);
    in_window(cx, |window, cx| {
        window.click_with_modifiers(part_id(1), Modifiers::control(), cx);
    });
    assert!(is_chosen(0, cx) && is_chosen(1, cx));

    assert!(is_disabled(DELETE, cx));
    press("delete", cx);
    assert_eq!(parts(cx).len(), 2);

    // Escape lets go of the choice, and does not leave the editor.
    press("escape", cx);
    assert!(!is_chosen(0, cx) && !is_chosen(1, cx));
    assert!(is_shown(EDITOR, cx));
}

#[gpui_kit::test]
fn every_change_can_be_undone_and_redone(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    assert!(is_disabled(UNDO, cx));
    assert!(is_disabled(REDO, cx));
    let whole = parts(cx);

    // Three changes: two cuts and a delete.
    press("right", cx);
    press("s", cx);
    let one_cut = parts(cx);
    press("right", cx);
    press("s", cx);
    let two_cuts = parts(cx);
    click(part_id(1), cx);
    press("delete", cx);
    let deleted = parts(cx);
    assert_eq!(deleted, ["Part 1 of 2, 0:01.0", "Part 2 of 2, 0:02.0"]);

    // All the way back, by button and by key.
    click(UNDO, cx);
    assert_eq!(parts(cx), two_cuts);
    assert_eq!(shown(TIME, cx), "0:02.0 / 0:04.0");
    press("ctrl-z", cx);
    assert_eq!(parts(cx), one_cut);
    press("ctrl-z", cx);
    assert_eq!(parts(cx), whole);
    assert!(is_disabled(UNDO, cx));

    // And forward again.
    click(REDO, cx);
    assert_eq!(parts(cx), one_cut);
    press("ctrl-shift-z", cx);
    assert_eq!(parts(cx), two_cuts);
    press("ctrl-y", cx);
    assert_eq!(parts(cx), deleted);
    assert!(is_disabled(REDO, cx));
}

#[gpui_kit::test]
fn the_preview_plays_on_across_a_cut_that_removed_footage(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    // The second of four seconds goes: the cut is at one second.
    press("right", cx);
    press("s", cx);
    press("right", cx);
    press("s", cx);
    click(part_id(1), cx);
    click(DELETE, cx);
    press("home", cx);
    until("showed the start", cx, |cx| is_shown(PICTURE, cx));

    press("space", cx);
    assert_eq!(label(PLAY, cx), "Pause");

    until("played past the cut", cx, |cx| playhead(cx) >= 1.3);
    assert_eq!(label(PLAY, cx), "Pause", "it stopped at the cut");
    press("k", cx);
    assert_eq!(label(PLAY, cx), "Play");
}

#[gpui_kit::test]
fn a_step_moves_the_playhead_by_one_picture_and_pauses(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    // Ten pictures a second, so that the time shown tells them apart.
    let video = TestVideo {
        seconds: 4,
        frame_rate: 10,
        ..TestVideo::new(TestCodec::H264)
    };
    let made = video.make();
    let video = f.folder().join("a.mp4");
    fs::copy(made.path(), &video).unwrap();
    f.edit(&video, cx);
    press("right", cx);
    assert_eq!(shown(TIME, cx), "0:01.0 / 0:04.0");

    // A step waits for the picture before it to be there, so the key is
    // pressed until it takes; each time it takes moves one picture.
    let step = |key: &str, cx: &mut TestAppContext| {
        let before = shown(TIME, cx);
        until("stepped", cx, |cx| {
            press(key, cx);
            shown(TIME, cx) != before
        });
        shown(TIME, cx)
    };

    assert_eq!(step(".", cx), "0:01.1 / 0:04.0");
    assert_eq!(step(".", cx), "0:01.2 / 0:04.0");
    assert_eq!(step(",", cx), "0:01.1 / 0:04.0");
    assert_eq!(label(PLAY, cx), "Play");
    assert!(is_shown(PICTURE, cx));
}

#[gpui_kit::test]
fn export_writes_the_edit_beside_the_video_and_the_library_knows_it_made_it(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = cut_in_two(&mut f, cx);
    click(part_id(0), cx);
    click(DELETE, cx);

    // Export opens its options (#63); as they are, they start it.
    click(EXPORT, cx);
    click(export_panel::START, cx);

    // While it is made the button cancels, and says how far along it is.
    let going = label(EXPORT, cx);
    assert!(
        going.starts_with("Cancel (") && going.ends_with("%)"),
        "{going}"
    );
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));
    assert_eq!(shown(EXPORT_STATE, cx), "Saved as a (edited).mp4");
    assert_eq!(label(EXPORT, cx), "Export");
    // Only the export is beside the video: nothing under a temporary name.
    assert_eq!(f.names("Deadlock"), ["a (edited).mp4", "a.mp4"]);
    let export = video.with_file_name("a (edited).mp4");
    let media = recorder_media::open(&export).unwrap();
    let length = media.facts().length.as_secs_f64();
    assert!((length - 2.).abs() < 0.1, "{length} s");
    assert_eq!(media.facts().sound_tracks.len(), 1);
    assert_eq!(
        f.files.index(|index| index.made_as(&export)),
        Some(Kind::Export)
    );
}

#[gpui_kit::test]
fn cancel_stops_an_export_and_leaves_nothing_behind(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 20);
    f.edit(&video, cx);
    // The first second goes, so that every frame is drawn and encoded.
    press("right", cx);
    press("s", cx);
    click(part_id(0), cx);
    click(DELETE, cx);

    click(EXPORT, cx);
    click(export_panel::START, cx);
    click(EXPORT, cx);

    until("stopped", cx, |cx| label(EXPORT, cx) == "Export");
    assert!(!is_shown(EXPORT_STATE, cx));
    assert_eq!(f.names("Deadlock"), ["a.mp4"]);
}

#[gpui_kit::test]
fn a_file_that_is_no_video_says_so_and_can_be_left(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let file = f.folder().join("Deadlock/broken.mp4");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"not a video").unwrap();
    f.edit(&file, cx);

    assert!(is_shown(ERROR, cx));
    assert!(is_disabled(EXPORT, cx));
    assert!(is_disabled(SPLIT, cx));

    click(BACK, cx);

    assert!(!is_shown(EDITOR, cx));
}

// Drafts (#62).
mod drafts;
// Speed, reverse and hold (#64).
mod pace;
// Export options (#63).
mod export_options;
// Zoom (#66).
mod zoom;
// Blur (#69).
mod blur;
// Colours (#68).
mod colours;
// Transitions (#71).
mod transitions;
// Sound and joined videos (#70).
mod sound;
// Text (#65).
mod text;
// Vertical 9:16 (#67).
mod vertical;
