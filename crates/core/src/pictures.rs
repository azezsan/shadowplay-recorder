//! Pictures in the library: where the player's "Save this picture" puts
//! its file, what the picture viewer's keys ask for, and how a picture is
//! laid out for Windows's clipboard.
//!
//! A saved picture is named like a screenshot and goes in the folder of
//! the video's game:
//!
//! `<recordings folder>\<Game>\<Game> yyyy-MM-dd HH-mm-ss[ (n)].png`
//!
//! The time is when it was saved. The game is the game's folder the video
//! is in, at any depth, which is how the recordings folder names a game.
//! A video in the Shared folder, or loose in the recordings folder, is of
//! the game its name starts with. A video outside the recordings folder
//! has its picture put beside it, named after its folder.
//!
//! Copying a picture puts two things on the clipboard: the picture, for an
//! app that pastes pictures, and its file, for one that pastes files.
//! [`clipboard_bitmap`] and [`clipboard_files`] are the bytes Windows wants
//! for each; the call that hands them over is `platform::copy_picture`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use jiff::tz::TimeZone;
use regex::Regex;

use crate::{recording_name, share};

/// The ending of a saved picture's file.
pub const SAVED_PICTURE_EXTENSION: &str = "png";
/// How many pictures saved in one second are told apart by a number.
const MOST_PARTS: u32 = 99;
/// The game of a video that is in no folder.
const NO_GAME: &str = "Screenshot";

/// The game `video` is of, and the folder a picture saved from it goes
/// in. `root` is the recordings folder.
fn game_of(video: &Path, root: Option<&Path>) -> (String, PathBuf) {
    let beside = video.parent().unwrap_or(Path::new("")).to_path_buf();
    let under_root = root.and_then(|root| Some((root, video.strip_prefix(root).ok()?)));
    let Some((root, inside)) = under_root else {
        let game = beside
            .file_name()
            .map(|folder| folder.to_string_lossy().into_owned())
            .filter(|folder| !folder.trim().is_empty())
            .unwrap_or_else(|| NO_GAME.to_string());
        return (game, beside);
    };
    let mut folders = inside.components();
    folders.next_back();
    let first = folders
        .next()
        .map(|folder| folder.as_os_str().to_string_lossy().into_owned());
    let game = match first {
        Some(folder) if folder != share::FOLDER => folder,
        // The Shared folder, or none: the game the name starts with.
        _ => game_in_name(video),
    };
    let folder = root.join(recording_name::game_folder(&game));
    (game, folder)
}

/// The game a video's name starts with: a recording's, an export's or a
/// shared copy's, all of which begin with the recording's name.
fn game_in_name(video: &Path) -> String {
    static DATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?) \d{4}-\d{2}-\d{2} \d{2}-\d{2}-\d{2}\b").unwrap());
    static MATCH_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+(?: |$)").unwrap());
    let stem = video.file_stem().unwrap_or_default().to_string_lossy();
    if let Some(name) = DATED.captures(&stem) {
        return name[1].to_string();
    }
    // Today's app names a match recording with its match id alone.
    if MATCH_ID.is_match(&stem) {
        return crate::game::DEADLOCK.name.to_string();
    }
    NO_GAME.to_string()
}

/// The name, without its ending, of a picture saved at `now` from `video`.
/// `root` is the recordings folder.
pub fn saved_picture_stem(
    video: &Path,
    root: Option<&Path>,
    now: SystemTime,
    zone: &TimeZone,
) -> String {
    recording_name::stem(&game_of(video, root).0, now, zone, None)
}

/// Gives the finished picture file `written` its name in the folder of
/// `video`'s game; `root` is the recordings folder. A taken name gets
/// " (2)", " (3)" and so on: nothing is ever replaced. Returns where the
/// picture is now.
pub fn place_saved_picture(
    written: &Path,
    video: &Path,
    root: Option<&Path>,
    now: SystemTime,
    zone: &TimeZone,
) -> io::Result<PathBuf> {
    let (game, folder) = game_of(video, root);
    fs::create_dir_all(&folder)?;
    let stem = recording_name::stem(&game, now, zone, None);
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

        let stem = saved_picture_stem(&video, None, eighth_of_december(), &TimeZone::UTC);

        assert_eq!(stem, "Deadlock 2026-12-08 19-03-00");
    }

    #[test]
    fn a_picture_of_a_shared_copy_or_of_a_video_in_a_subfolder_goes_in_its_game_s_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let shared = root.join("Shared");
        let older = root.join("Elden Ring").join("older");
        fs::create_dir_all(&shared).unwrap();
        fs::create_dir_all(&older).unwrap();
        let save = |video: PathBuf| {
            let written = root.join("picture.part");
            fs::write(&written, b"picture").unwrap();
            let at = eighth_of_december();
            place_saved_picture(&written, &video, Some(root), at, &TimeZone::UTC).unwrap()
        };

        let copy =
            shared.join("Deadlock 2026-12-01 10-00-00 match 42 (0.05.0-0.17.3) 1f2e3d4c 20 MB.mp4");
        let in_a_subfolder = older.join("the boss.mp4");

        assert_eq!(
            save(copy),
            root.join("Deadlock")
                .join("Deadlock 2026-12-08 19-03-00.png")
        );
        assert_eq!(
            save(in_a_subfolder),
            root.join("Elden Ring")
                .join("Elden Ring 2026-12-08 19-03-00.png")
        );
        // Outside the recordings folder it goes beside the video.
        let elsewhere = tempfile::tempdir().unwrap();
        let video = elsewhere.path().join("Clips").join("x.mp4");
        fs::create_dir_all(video.parent().unwrap()).unwrap();
        assert_eq!(
            save(video),
            elsewhere
                .path()
                .join("Clips")
                .join("Clips 2026-12-08 19-03-00.png")
        );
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
            place_saved_picture(&written, &video, None, eighth_of_december(), &TimeZone::UTC)
                .unwrap()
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
