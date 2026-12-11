//! How an edit becomes a file: copied or encoded, and under which name.
//!
//! [`plan`] is the one place that decides whether an export can be made by
//! copying the source's own video and sound, which is instant and loses
//! nothing, or must be drawn by the renderer and encoded. A later kind of
//! edit that changes a picture or a sound makes its edit [`Plan::Encode`]
//! here, as a zoom does.
//!
//! An export is written beside its source under a name that marks it as
//! not whole ([`temporary`]) and given its real name only once it is
//! ([`keep`]). The library leaves a `.part` file out.

use std::io;
use std::path::{Path, PathBuf};

use super::Edit;
use crate::library::EDITED;
use crate::recording_name::move_without_replacing;

/// How close to a key frame a part must start or end, in seconds, to count
/// as being on it. Times are kept to the microsecond; this is rounding.
pub const KEY_FRAME_SLACK: f64 = 0.001;
/// How many exports of one video can sit side by side.
const MOST_EXPORTS: u32 = 99;
/// Every export is an MP4, whatever its source is.
const EXTENSION: &str = "mp4";

/// How an export is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// The source's own video and sound are copied, not encoded again.
    Copy,
    /// Every frame is drawn by the renderer and encoded.
    Encode,
}

/// How `edit` is exported from a source that is `source_length` seconds
/// long. `key_frame_before(time)` is the start of the last key frame at or
/// before a time in the source, if the source could be asked.
///
/// An edit is copied when it only trims on key frames: every stretch of
/// the source it keeps starts on a key frame, and ends on one or at the
/// source's end. Anything else is encoded.
pub fn plan(
    edit: &Edit,
    source_length: f64,
    key_frame_before: impl Fn(f64) -> Option<f64>,
) -> Plan {
    // Speed, reverse and hold (#64): a part that does not play as it was
    // recorded has pictures and sound the source does not hold.
    if !edit.plays_as_recorded() {
        return Plan::Encode;
    }
    // Zoom (#66): a zoomed part's frames are drawn, so nothing is copied.
    if edit.is_zoomed() {
        return Plan::Encode;
    }
    // Blur (#69): a blurred frame is drawn too.
    if edit.draws_blur() {
        return Plan::Encode;
    }
    // Transitions (#71): the frames around a cut are mixed, so drawn.
    if edit.has_transitions() {
        return Plan::Encode;
    }
    // Sound and joined videos (#70): a changed sound is mixed, a joined
    // video is another file, and a cut is faded so that it does not click.
    if edit.changes_sound() || edit.footage().len() > 1 {
        return Plan::Encode;
    }
    // Vertical 9:16 (#67): a frame of another shape is drawn as well.
    if edit.vertical.is_some() {
        return Plan::Encode;
    }
    let on_key_frame = |time: f64| {
        key_frame_before(time + KEY_FRAME_SLACK)
            .is_some_and(|key_frame| (key_frame - time).abs() <= KEY_FRAME_SLACK)
    };
    let copied = edit.footage().iter().all(|stretch| {
        let (start, end) = (stretch.start.as_secs_f64(), stretch.end.as_secs_f64());
        (start <= KEY_FRAME_SLACK || on_key_frame(start))
            && (end >= source_length - KEY_FRAME_SLACK || on_key_frame(end))
    });
    // Colours (#68): a picture that is changed must be drawn.
    if edit.changes_colours() {
        return Plan::Encode;
    }
    // A text is drawn by the renderer, so its edit is encoded (#65).
    if copied && !edit.draws_text() {
        Plan::Copy
    } else {
        Plan::Encode
    }
}

/// The name an export of `source` is written under until it is whole:
/// beside the source, `name (edited).mp4.part`.
pub fn temporary(source: &Path) -> PathBuf {
    temporary_as(source, EXTENSION)
}

/// [`temporary`] for a file that ends in `extension` (#72: an edited
/// picture is a PNG).
pub(crate) fn temporary_as(source: &Path, extension: &str) -> PathBuf {
    let mut name = named(source, 1, extension).into_os_string();
    name.push(".part");
    PathBuf::from(name)
}

/// Gives the whole export at `temporary` its name beside `source`:
/// `name (edited).mp4`, or `name (edited) (2).mp4` and so on when that is
/// taken. Nothing is ever replaced. Returns the export's path.
pub fn keep(temporary: &Path, source: &Path) -> io::Result<PathBuf> {
    keep_as(temporary, source, EXTENSION)
}

/// [`keep`] for a file that ends in `extension` (#72).
pub(crate) fn keep_as(temporary: &Path, source: &Path, extension: &str) -> io::Result<PathBuf> {
    for number in 1..=MOST_EXPORTS {
        let target = named(source, number, extension);
        match move_without_replacing(temporary, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{MOST_EXPORTS} exports of this video are already there"),
    ))
}

/// The `number`th name for an export of `source`.
fn named(source: &Path, number: u32, extension: &str) -> PathBuf {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let name = match number {
        1 => format!("{stem}{EDITED}.{extension}"),
        _ => format!("{stem}{EDITED} ({number}).{extension}"),
    };
    source.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use tempfile::TempDir;

    use super::*;

    /// A ten-second video with a key frame every two seconds.
    fn key_frame_before(time: f64) -> Option<f64> {
        Some((time / 2.0).floor() * 2.0)
    }

    fn ten_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(10))
    }

    #[test]
    fn an_untouched_video_is_copied() {
        assert_eq!(plan(&ten_seconds(), 10.0, key_frame_before), Plan::Copy);
    }

    #[test]
    fn cuts_that_remove_nothing_are_still_a_copy() {
        let mut edit = ten_seconds();
        edit.split(3.3);
        edit.split(7.1);

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);
    }

    #[test]
    fn a_trim_on_key_frames_is_copied() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.split(4.0);
        // Keeps 2 to 4 s.
        edit.delete(&[0, 2]);

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);
    }

    #[test]
    fn a_part_that_starts_between_key_frames_is_encoded() {
        let mut edit = ten_seconds();
        edit.split(3.0);
        edit.delete(&[0]);

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Encode);
    }

    #[test]
    fn a_part_that_ends_between_key_frames_is_encoded() {
        let mut edit = ten_seconds();
        edit.split(5.0);
        edit.delete(&[1]);

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Encode);
    }

    #[test]
    fn a_source_that_cannot_say_where_its_key_frames_are_is_encoded() {
        let mut edit = ten_seconds();
        edit.split(2.0);
        edit.delete(&[0]);

        assert_eq!(plan(&edit, 10.0, |_| None), Plan::Encode);
    }

    // Speed, reverse and hold (#64).
    #[test]
    fn a_part_that_does_not_play_as_recorded_is_encoded() {
        let mut faster = ten_seconds();
        faster.set_speed(&[], 2.0);
        assert_eq!(plan(&faster, 10.0, key_frame_before), Plan::Encode);

        let mut held = ten_seconds();
        held.hold(4.0);
        assert_eq!(plan(&held, 10.0, key_frame_before), Plan::Encode);

        let mut backwards = ten_seconds();
        backwards.split(4.0);
        backwards.reverse(&[0], 16.0);
        assert_eq!(plan(&backwards, 10.0, key_frame_before), Plan::Encode);
    }

    // Zoom (#66).
    #[test]
    fn a_zoomed_edit_is_encoded() {
        let mut edit = ten_seconds();
        edit.zoom(&[0], Some(crate::edit::Area::times(2.0)));

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Encode);

        edit.zoom(&[0], None);
        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);
    }

    #[test]
    fn a_key_frame_a_rounding_away_still_counts() {
        let mut edit = ten_seconds();
        edit.split(2.000_000_4);
        edit.delete(&[0]);

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);
    }

    // Colours (#68).
    #[test]
    fn an_edit_that_changes_colours_is_encoded() {
        use crate::edit::colours::{Colours, Look};
        let mut edit = ten_seconds();
        let vivid = Colours::default().with_look(Some(Look::Vivid));
        edit.set_colours(&[], vivid.with_strength(0.0));
        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);
        edit.set_colours(&[], vivid);
        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Encode);
    }

    #[test]
    fn an_export_is_named_after_its_source_and_never_replaces_a_file() {
        let folder = TempDir::new().unwrap();
        let source = folder.path().join("Deadlock 2026-12-10 21-03-11.mkv");
        let export = |words: &str| {
            let temporary = temporary(&source);
            fs::write(&temporary, words).unwrap();
            keep(&temporary, &source).unwrap()
        };

        assert_eq!(
            temporary(&source),
            folder
                .path()
                .join("Deadlock 2026-12-10 21-03-11 (edited).mp4.part")
        );
        let first = export("first");
        let second = export("second");

        let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name(&first), "Deadlock 2026-12-10 21-03-11 (edited).mp4");
        assert_eq!(
            name(&second),
            "Deadlock 2026-12-10 21-03-11 (edited) (2).mp4"
        );
        assert_eq!(fs::read_to_string(&first).unwrap(), "first");
        assert_eq!(fs::read_to_string(&second).unwrap(), "second");
        assert!(!temporary(&source).exists());
    }

    // ---- Blur (#69) ----

    #[test]
    fn an_edit_with_a_blur_to_draw_is_encoded() {
        let mut edit = ten_seconds();
        let name = crate::edit::Area::times(4.0);
        edit.add_blur(1.0, name);

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Encode);

        edit.delete_blur(0);
        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);
    }

    // ---- Text (#65) ----

    #[test]
    fn an_edit_with_a_text_to_draw_is_encoded() {
        let mut edit = ten_seconds();
        let place = edit.add_text(1.0);
        // A text with no words draws nothing, so the copy still holds.
        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Copy);

        edit.texts[place].words = "GG".to_string();

        assert_eq!(plan(&edit, 10.0, key_frame_before), Plan::Encode);
    }
}
