//! Deletes the oldest videos in the recordings folder under the retention
//! rule: the size cap keeps the folder under a total size, and fill the disk
//! keeps the free-space reserve free on the folder's disk.
//!
//! Which videos a rule counts and deletes is its [`Scope`]. Today's app
//! works on every video directly in the one folder ShadowPlay saves in. The
//! new app's recordings folder holds one folder per game and whatever else
//! the user keeps there, so its rules work on the recordings the app named
//! (`recording_name::read`), in every game's folder, and on nothing else.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::recorder::has_extension;
use crate::recording_name;

const VIDEO_EXTENSIONS: [&str; 5] = ["mp4", "mkv", "avi", "mov", "wmv"];
pub const GIB: u64 = 1024 * 1024 * 1024;
/// The automatic reserve is this many times the largest recording.
const AUTOMATIC_RESERVE_FACTOR: f64 = 1.5;
/// The automatic reserve while the folder holds no recording to learn from.
pub const STARTING_RESERVE: u64 = 30 * GIB;

pub fn gib_to_bytes(gib: f64) -> u64 {
    (gib.max(0.0) * GIB as f64) as u64
}

/// The videos of the recordings folder that a retention rule works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Every video directly in the folder: the one folder ShadowPlay saves
    /// a game's recordings in.
    Folder,
    /// The recordings the app named, in every game's folder: the folders
    /// directly inside the recordings folder, and the recordings folder
    /// itself, where a file named only with a match id may be left from
    /// today's app. A video with any other name is the user's own, or an
    /// export or a shared copy, and is never counted or deleted.
    GameFolders,
}

struct Video {
    modified: SystemTime,
    size: u64,
    path: PathBuf,
}

/// The video files directly in `folder`, in no order.
fn videos_in(folder: &Path) -> Vec<Video> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| has_extension(&e.path(), &VIDEO_EXTENSIONS))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| {
                Some(Video {
                    modified: meta.modified().ok()?,
                    size: meta.len(),
                    path: e.path(),
                })
            })?
        })
        .collect()
}

/// The folders directly inside `folder`. A link to a folder is not one: a
/// rule never leaves the recordings folder.
fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|e| e.path())
        .collect()
}

/// True for a video the app named as a recording.
fn is_named_recording(video: &Video) -> bool {
    video
        .path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| recording_name::read(stem).is_some())
}

/// The videos of `folder` in `scope`, oldest first.
fn videos(folder: &Path, scope: Scope) -> Vec<Video> {
    let mut videos = videos_in(folder);
    if scope == Scope::GameFolders {
        for game in folders_in(folder) {
            videos.extend(videos_in(&game));
        }
        videos.retain(is_named_recording);
    }
    videos.sort_by(|a, b| (a.modified, &a.path).cmp(&(b.modified, &b.path)));
    videos
}

/// Deletes `video`, returning whether it went.
fn delete(video: &Video, rule: &str) -> bool {
    match fs::remove_file(&video.path) {
        Ok(()) => {
            log::info!(
                "{rule}: deleted {:?} ({:.2} GB)",
                video.path.file_name().unwrap_or_default(),
                video.size as f64 / GIB as f64
            );
            true
        }
        // In use: a later run will catch it.
        Err(e) => {
            log::warn!("{rule}: could not delete {:?}: {e}", video.path);
            false
        }
    }
}

/// Deletes the oldest videos until those in `scope` fit in `cap_bytes`.
pub fn enforce_size_cap(folder: &Path, scope: Scope, cap_bytes: u64) {
    let videos = videos(folder, scope);
    let mut total: u64 = videos.iter().map(|v| v.size).sum();
    for video in videos {
        if total <= cap_bytes {
            break;
        }
        if delete(&video, "size cap") {
            total -= video.size;
        }
    }
}

/// True for a recording named after its match, which is how the app leaves
/// every match it recorded. Test recordings and other videos keep
/// ShadowPlay's own name.
fn is_match_recording(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

/// The automatic free-space reserve: enough for a recording as large as the
/// largest one there is, with a margin. In one folder that is the largest
/// match recording; across the games' folders it is the largest recording
/// of any game.
pub fn automatic_reserve(folder: &Path, scope: Scope) -> u64 {
    videos(folder, scope)
        .iter()
        .filter(|v| scope == Scope::GameFolders || is_match_recording(&v.path))
        .map(|v| v.size)
        .max()
        .map_or(STARTING_RESERVE, |largest| {
            (largest as f64 * AUTOMATIC_RESERVE_FACTOR) as u64
        })
}

/// What keeping the free-space reserve came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveOutcome {
    /// The reserve was already free, or deleting made it free.
    Kept,
    /// Even deleting every recording would not free the reserve, so nothing
    /// was deleted.
    Short,
}

/// Deletes the oldest videos until `free` plus what was deleted reaches
/// `reserve`. Videos modified at or after `keep_since` belong to the
/// recording in progress: they are never deleted or counted. If deleting
/// every other video would still fall short, nothing is deleted.
pub fn keep_reserve(
    folder: &Path,
    scope: Scope,
    free: u64,
    reserve: u64,
    keep_since: Option<SystemTime>,
) -> ReserveOutcome {
    if free >= reserve {
        return ReserveOutcome::Kept;
    }
    let needed = reserve - free;
    let videos: Vec<_> = videos(folder, scope)
        .into_iter()
        .filter(|v| keep_since.is_none_or(|since| v.modified < since))
        .collect();
    if videos.iter().map(|v| v.size).sum::<u64>() < needed {
        return ReserveOutcome::Short;
    }
    let mut freed = 0;
    for video in videos {
        if freed >= needed {
            break;
        }
        if delete(&video, "free-space reserve") {
            freed += video.size;
        }
    }
    // A video that could not be deleted is retried at the next check.
    ReserveOutcome::Kept
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::time::Duration;

    use super::*;

    const MIB: u64 = 1024 * 1024;

    /// Writes a video of `mib` MiB, last modified `age_hours` ago.
    fn video(folder: &Path, name: &str, mib: u64, age_hours: u64) -> PathBuf {
        let path = folder.join(name);
        let file = File::create(&path).unwrap();
        file.set_len(mib * MIB).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age_hours * 3600))
            .unwrap();
        path
    }

    /// A recordings folder with two games' folders. Its recordings, oldest
    /// first: Deadlock's from today's app, Hollow Mole's, Deadlock's.
    fn library() -> (tempfile::TempDir, [PathBuf; 3]) {
        let dir = tempfile::tempdir().unwrap();
        let deadlock = dir.path().join("Deadlock");
        let mole = dir.path().join("Hollow Mole");
        fs::create_dir(&deadlock).unwrap();
        fs::create_dir(&mole).unwrap();
        let recordings = [
            video(&deadlock, "81038409.mp4", 2, 5),
            video(&mole, "Hollow Mole 2026-12-08 19-03-00.mp4", 4, 4),
            video(
                &deadlock,
                "Deadlock 2026-12-09 20-00-00 match 81038410.mp4",
                2,
                3,
            ),
        ];
        (dir, recordings)
    }

    #[test]
    fn the_size_cap_runs_over_every_games_folder() {
        let (dir, [oldest, mole, newest]) = library();

        enforce_size_cap(dir.path(), Scope::GameFolders, 3 * MIB);

        assert!(!oldest.exists());
        assert!(!mole.exists(), "another game's, and the next oldest");
        assert!(newest.exists());
    }

    #[test]
    fn across_game_folders_only_recordings_the_app_named_are_counted_or_deleted() {
        let (dir, [oldest, mole, newest]) = library();
        // All older and larger than any recording: the user's own video in
        // the recordings folder and in a folder of theirs, an export, a
        // shared copy, a recording two folders down, and a recording never
        // named.
        let others = [
            video(dir.path(), "wedding.mp4", 50, 90),
            video(&dir.path().join("Deadlock"), "the pentakill.mp4", 50, 90),
            video(
                &dir.path().join("Deadlock"),
                "Deadlock 2026-12-01 20-00-00 (edited).mp4",
                50,
                90,
            ),
            video(dir.path(), "recording-1796756580.mp4", 50, 90),
        ];
        let shared = dir.path().join("Shared");
        let deep = dir.path().join("Hollow Mole").join("old");
        fs::create_dir(&shared).unwrap();
        fs::create_dir(&deep).unwrap();
        let shared = video(
            &shared,
            "Deadlock 2026-12-01 20-00-00 (0.05-0.20).mp4",
            50,
            90,
        );
        let deep = video(&deep, "Hollow Mole 2026-11-01 19-03-00.mp4", 50, 90);

        // 8 MiB of recordings: nothing is over a cap of 8.
        enforce_size_cap(dir.path(), Scope::GameFolders, 8 * MIB);
        assert!(oldest.exists());
        enforce_size_cap(dir.path(), Scope::GameFolders, 0);
        assert_eq!(
            keep_reserve(dir.path(), Scope::GameFolders, 0, MIB, None),
            ReserveOutcome::Short,
            "nothing is left that a rule may delete"
        );

        for gone in [oldest, mole, newest] {
            assert!(!gone.exists(), "{gone:?}");
        }
        for kept in others.iter().chain([&shared, &deep]) {
            assert!(kept.exists(), "{kept:?}");
        }
    }

    #[test]
    fn a_recording_named_only_with_a_match_id_in_the_recordings_folder_is_still_one() {
        let dir = tempfile::tempdir().unwrap();
        let old = video(dir.path(), "81038409.mp4", 2, 3);
        let part = video(dir.path(), "81038409 (2).mp4", 2, 2);

        assert_eq!(automatic_reserve(dir.path(), Scope::GameFolders), 3 * MIB);
        enforce_size_cap(dir.path(), Scope::GameFolders, 2 * MIB);

        assert!(!old.exists());
        assert!(part.exists());
    }

    #[test]
    fn the_automatic_reserve_follows_the_largest_recording_of_any_game() {
        let (dir, _) = library();
        video(dir.path(), "wedding.mp4", 50, 90);

        // Hollow Mole's 4 MiB recording, not Deadlock's 2 MiB ones.
        assert_eq!(automatic_reserve(dir.path(), Scope::GameFolders), 6 * MIB);

        let empty = tempfile::tempdir().unwrap();
        video(empty.path(), "wedding.mp4", 50, 90);
        assert_eq!(
            automatic_reserve(empty.path(), Scope::GameFolders),
            STARTING_RESERVE
        );
    }

    #[test]
    fn the_reserve_is_kept_by_deleting_the_oldest_recording_of_any_game() {
        let (dir, [oldest, mole, newest]) = library();
        let since = SystemTime::now() - Duration::from_secs(3 * 3600 + 60);

        // The newest belongs to the recording in progress.
        assert_eq!(
            keep_reserve(dir.path(), Scope::GameFolders, 0, 5 * MIB, Some(since)),
            ReserveOutcome::Kept
        );

        assert!(!oldest.exists());
        assert!(!mole.exists());
        assert!(newest.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_is_not_a_games_folder() {
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = video(elsewhere.path(), "81038409.mp4", 2, 3);
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join("Deadlock")).unwrap();

        enforce_size_cap(dir.path(), Scope::GameFolders, 0);

        assert!(outside.exists());
    }

    #[test]
    fn deletes_the_oldest_videos_first_and_leaves_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let old = video(dir.path(), "old.mp4", 1, 3);
        let mid = video(dir.path(), "mid.mkv", 1, 2);
        let new = video(dir.path(), "new.mp4", 1, 1);
        fs::write(dir.path().join("notes.txt"), vec![b'y'; MIB as usize]).unwrap();

        enforce_size_cap(dir.path(), Scope::Folder, 2 * MIB);
        assert!(!old.exists());
        assert!(mid.exists());
        assert!(new.exists());
        assert!(dir.path().join("notes.txt").exists());
    }

    #[test]
    fn does_nothing_under_the_cap_or_without_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.mp4"), b"x").unwrap();
        enforce_size_cap(dir.path(), Scope::Folder, gib_to_bytes(1.0));
        assert!(dir.path().join("a.mp4").exists());
        enforce_size_cap(&dir.path().join("missing"), Scope::Folder, 0);
    }

    #[test]
    fn the_automatic_reserve_follows_the_largest_match_recording() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            automatic_reserve(dir.path(), Scope::Folder),
            STARTING_RESERVE
        );

        // A test recording is no guide to how large a match gets.
        video(dir.path(), "DefaultShadowPlay.mp4", 1, 1);
        assert_eq!(
            automatic_reserve(dir.path(), Scope::Folder),
            STARTING_RESERVE
        );

        video(dir.path(), "81038409.mp4", 4, 2);
        video(dir.path(), "81038410.mp4", 2, 1);
        assert_eq!(automatic_reserve(dir.path(), Scope::Folder), 6 * MIB);
    }

    #[test]
    fn deletes_the_oldest_videos_until_the_reserve_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let old = video(dir.path(), "1.mp4", 2, 3);
        let mid = video(dir.path(), "2.mp4", 2, 2);
        let new = video(dir.path(), "3.mp4", 2, 1);

        let outcome = keep_reserve(dir.path(), Scope::Folder, MIB, 4 * MIB, None);
        assert_eq!(outcome, ReserveOutcome::Kept);
        assert!(!old.exists());
        assert!(!mid.exists());
        assert!(new.exists());
    }

    #[test]
    fn deletes_nothing_when_the_reserve_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let old = video(dir.path(), "1.mp4", 2, 3);
        assert_eq!(
            keep_reserve(dir.path(), Scope::Folder, 4 * MIB, 4 * MIB, None),
            ReserveOutcome::Kept
        );
        assert!(old.exists());
    }

    #[test]
    fn deletes_nothing_when_every_video_would_not_be_enough() {
        let dir = tempfile::tempdir().unwrap();
        let old = video(dir.path(), "1.mp4", 2, 3);
        let new = video(dir.path(), "2.mp4", 2, 2);
        assert_eq!(
            keep_reserve(dir.path(), Scope::Folder, 0, 5 * MIB, None),
            ReserveOutcome::Short
        );
        assert!(old.exists());
        assert!(new.exists());
    }

    #[test]
    fn never_deletes_or_counts_the_recording_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let old = video(dir.path(), "1.mp4", 2, 3);
        let in_progress = video(dir.path(), "DefaultShadowPlay.mp4", 8, 0);
        let match_started = SystemTime::now() - Duration::from_secs(1800);

        // Deleting the recording in progress would be enough, but it is not
        // a candidate, so the old one alone falls short.
        assert_eq!(
            keep_reserve(dir.path(), Scope::Folder, 0, 4 * MIB, Some(match_started)),
            ReserveOutcome::Short
        );
        assert!(old.exists());

        assert_eq!(
            keep_reserve(dir.path(), Scope::Folder, 0, 2 * MIB, Some(match_started)),
            ReserveOutcome::Kept
        );
        assert!(!old.exists());
        assert!(in_progress.exists());
    }
}
