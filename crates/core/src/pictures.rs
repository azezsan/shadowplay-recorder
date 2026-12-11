//! Pictures in the library: where the player's "Save this picture" puts
//! its file, what the picture viewer's keys ask for, and how a picture is
//! laid out for Windows's clipboard.
//!
//! A saved picture is named like a screenshot and sits beside the video it
//! came from, in that game's folder:
//!
//! `<recordings folder>\<Game>\<Game> yyyy-MM-dd HH-mm-ss[ (n)].png`
//!
//! The time is when it was saved. The game is the name of the folder the
//! video is in, which is how the recordings folder names a game.
//!
//! Copying a picture puts two things on the clipboard: the picture, for an
//! app that pastes pictures, and its file, for one that pastes files.
//! [`clipboard_bitmap`] and [`clipboard_files`] are the bytes Windows wants
//! for each; the call that hands them over is `platform::copy_picture`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::tz::TimeZone;

use crate::recording_name;

/// The ending of a saved picture's file.
pub const SAVED_PICTURE_EXTENSION: &str = "png";
/// How many pictures saved in one second are told apart by a number.
const MOST_PARTS: u32 = 99;
/// The game of a video that is in no folder.
const NO_GAME: &str = "Screenshot";

/// The name, without its ending, of a picture saved at `now` from `video`.
pub fn saved_picture_stem(video: &Path, now: SystemTime, zone: &TimeZone) -> String {
    let game = video
        .parent()
        .and_then(Path::file_name)
        .map(|folder| folder.to_string_lossy().into_owned())
        .filter(|folder| !folder.trim().is_empty())
        .unwrap_or_else(|| NO_GAME.to_string());
    recording_name::stem(&game, now, zone, None)
}

/// Gives the finished picture file `written` its name beside `video`. A
/// taken name gets " (2)", " (3)" and so on: nothing is ever replaced.
/// Returns where the picture is now.
pub fn place_saved_picture(
    written: &Path,
    video: &Path,
    now: SystemTime,
    zone: &TimeZone,
) -> io::Result<PathBuf> {
    let folder = video.parent().unwrap_or(Path::new(""));
    let stem = saved_picture_stem(video, now, zone);
    for part in 1..=MOST_PARTS {
        let name = match part {
            1 => format!("{stem}.{SAVED_PICTURE_EXTENSION}"),
            _ => format!("{stem} ({part}).{SAVED_PICTURE_EXTENSION}"),
        };
        let target = folder.join(name);
        match recording_name::move_without_replacing(written, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{MOST_PARTS} pictures are named {stem}"),
    ))
}

/// Something asked of the picture viewer by a key or a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerRequest {
    /// Show the item before this one in the library.
    Previous,
    /// Show the item after it.
    Next,
    /// Put the picture and its file on the clipboard.
    Copy,
    ShowInFolder,
    /// Move the picture to the Recycle Bin.
    Recycle,
    /// Mark the picture kept, or take the mark off.
    KeepOrNot,
    /// Close the viewer.
    Leave,
}

/// What a key asks of the picture viewer. `key` is the key's name as GPUI
/// gives it, and `control` whether Ctrl is held. A key the viewer does not
/// use is `None`.
pub fn viewer_key_request(key: &str, control: bool) -> Option<ViewerRequest> {
    use ViewerRequest::*;
    if control {
        return match key {
            "c" => Some(Copy),
            "d" => Some(KeepOrNot),
            _ => None,
        };
    }
    Some(match key {
        "left" | "pageup" => Previous,
        "right" | "pagedown" => Next,
        "delete" => Recycle,
        "escape" => Leave,
        _ => return None,
    })
}

/// A picture as Windows's clipboard takes one (`CF_DIB`): a 40-byte header
/// and then the rows from the bottom one up, four bytes a pixel. `bgra` is
/// `width * height` pixels, rows from the top down. `None` if it is not.
pub fn clipboard_bitmap(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    let row = usize::try_from(width).ok()?.checked_mul(4)?;
    let size = row.checked_mul(usize::try_from(height).ok()?)?;
    if size == 0 || bgra.len() != size {
        return None;
    }
    let mut bitmap = Vec::with_capacity(40 + size);
    bitmap.extend(40u32.to_le_bytes());
    bitmap.extend(i32::try_from(width).ok()?.to_le_bytes());
    // A positive height: the rows run bottom to top.
    bitmap.extend(i32::try_from(height).ok()?.to_le_bytes());
    // One plane, 32 bits a pixel, not compressed.
    bitmap.extend(1u16.to_le_bytes());
    bitmap.extend(32u16.to_le_bytes());
    bitmap.extend(0u32.to_le_bytes());
    bitmap.extend(u32::try_from(size).ok()?.to_le_bytes());
    // No print size, no colour table.
    bitmap.extend([0u8; 16]);
    for line in bgra.chunks_exact(row).rev() {
        bitmap.extend(line);
    }
    Some(bitmap)
}

/// One file as Windows's clipboard takes a list of files (`CF_HDROP`): a
/// 20-byte header, then the path in UTF-16 with its end marked, then the
/// end of the list.
pub fn clipboard_files(file: &Path) -> Vec<u8> {
    let mut files = Vec::new();
    // Where the names start.
    files.extend(20u32.to_le_bytes());
    // No drop point, and not in a window's frame.
    files.extend([0u8; 12]);
    // The names are wide characters.
    files.extend(1u32.to_le_bytes());
    let path = file.to_string_lossy();
    for unit in path.encode_utf16().chain([0, 0]) {
        files.extend(unit.to_le_bytes());
    }
    files
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;

    /// Tuesday 8 December 2026, 19:03:00 UTC.
    fn eighth_of_december() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_756_580)
    }

    #[test]
    fn a_saved_picture_is_named_like_a_screenshot_of_the_video_s_game() {
        let video = Path::new("Videos")
            .join("Deadlock")
            .join("the pentakill 2026-12-01 10-00-00 match 81038409.mp4");

        let stem = saved_picture_stem(&video, eighth_of_december(), &TimeZone::UTC);

        assert_eq!(stem, "Deadlock 2026-12-08 19-03-00");
    }

    #[test]
    fn a_saved_picture_goes_beside_its_video_and_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Deadlock");
        fs::create_dir(&game).unwrap();
        let video = game.join("Deadlock 2026-12-01 10-00-00.mp4");
        let save = |bytes: &[u8]| {
            let written = game.join("picture.part");
            fs::write(&written, bytes).unwrap();
            place_saved_picture(&written, &video, eighth_of_december(), &TimeZone::UTC).unwrap()
        };

        let first = save(b"first");
        let second = save(b"second");

        assert_eq!(first, game.join("Deadlock 2026-12-08 19-03-00.png"));
        assert_eq!(second, game.join("Deadlock 2026-12-08 19-03-00 (2).png"));
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert_eq!(fs::read(second).unwrap(), b"second");
        // Only the two pictures are left.
        assert_eq!(fs::read_dir(&game).unwrap().count(), 2);
    }

    #[test]
    fn the_viewer_s_keys_ask_for_their_own_things() {
        use ViewerRequest::*;
        let keys = [
            ("left", false, Previous),
            ("right", false, Next),
            ("pageup", false, Previous),
            ("pagedown", false, Next),
            ("delete", false, Recycle),
            ("escape", false, Leave),
            ("c", true, Copy),
            ("d", true, KeepOrNot),
        ];
        for (key, control, request) in keys {
            assert_eq!(viewer_key_request(key, control), Some(request), "{key}");
        }
        for (key, control) in [("c", false), ("d", false), ("left", true), ("space", false)] {
            assert_eq!(viewer_key_request(key, control), None, "{key}");
        }
    }

    #[test]
    fn a_picture_for_the_clipboard_is_a_header_and_its_rows_bottom_up() {
        // Two pixels wide, two high: the top row is 1 and 2, the bottom 3
        // and 4.
        let bgra = [1, 1, 1, 255, 2, 2, 2, 255, 3, 3, 3, 255, 4, 4, 4, 255];

        let bitmap = clipboard_bitmap(2, 2, &bgra).unwrap();

        let number = |at: usize| u32::from_le_bytes(bitmap[at..at + 4].try_into().unwrap());
        assert_eq!(bitmap.len(), 40 + 16);
        assert_eq!(number(0), 40, "the header's size");
        assert_eq!((number(4), number(8)), (2, 2), "width and height");
        assert_eq!(&bitmap[12..16], [1, 0, 32, 0], "one plane of 32 bits");
        assert_eq!(number(16), 0, "not compressed");
        assert_eq!(number(20), 16, "the pixels' size");
        assert_eq!(
            &bitmap[40..],
            [3, 3, 3, 255, 4, 4, 4, 255, 1, 1, 1, 255, 2, 2, 2, 255]
        );
    }

    #[test]
    fn a_picture_whose_bytes_do_not_fit_its_size_is_not_copied() {
        assert_eq!(clipboard_bitmap(2, 2, &[0; 15]), None);
        assert_eq!(clipboard_bitmap(0, 2, &[]), None);
    }

    #[test]
    fn a_file_for_the_clipboard_is_a_header_and_its_path_in_wide_characters() {
        let files = clipboard_files(Path::new("D:\\é.png"));

        let number = |at: usize| u32::from_le_bytes(files[at..at + 4].try_into().unwrap());
        assert_eq!(number(0), 20, "where the names start");
        assert_eq!(number(16), 1, "wide characters");
        let units: Vec<u16> = files[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        let mut expected: Vec<u16> = "D:\\é.png".encode_utf16().collect();
        expected.extend([0, 0]);
        assert_eq!(units, expected);
    }
}
