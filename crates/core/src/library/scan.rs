//! Walks the recordings folder for the files a library lists.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::platform;

/// How many folders under the recordings folder are looked into.
pub const DEPTH: usize = 8;

/// Lower case, without the dot.
const VIDEOS: [&str; 6] = ["mp4", "mkv", "mov", "webm", "m4v", "avi"];
const PICTURES: [&str; 5] = ["png", "jpg", "jpeg", "webp", "bmp"];

/// A video or picture found under the recordings folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    /// In bytes.
    pub size: u64,
    pub modified: SystemTime,
    /// A picture, not a video.
    pub picture: bool,
    /// The first folder under the recordings folder that holds the file.
    pub group: Option<String>,
}

/// Every video and picture under `root`, up to [`DEPTH`] folders deep, in
/// no particular order. Left out: hidden and dot-named files and folders,
/// links to folders, and files still being written (an empty file, and a
/// name that ends in `.part` or anything else that is not a video's or a
/// picture's). A folder inside that cannot be read is skipped.
///
/// Fails when `root` itself cannot be read: a folder on a drive that is
/// unplugged is not an empty library, and must not make the index forget
/// what it knows.
pub fn scan(root: &Path) -> io::Result<Vec<File>> {
    let mut found = Vec::new();
    look_in(fs::read_dir(root)?, 0, None, &mut found);
    Ok(found)
}

fn look_in(entries: fs::ReadDir, depth: usize, group: Option<&str>, found: &mut Vec<File>) {
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Not followed through a link: a link can point back up the tree.
        let Ok(facts) = entry.metadata() else {
            continue;
        };
        if name.starts_with('.') || platform::is_hidden(&facts) {
            continue;
        }
        let path = entry.path();
        if facts.is_dir() {
            if depth < DEPTH
                && let Ok(entries) = fs::read_dir(&path)
            {
                let group = Some(group.unwrap_or(&name));
                look_in(entries, depth + 1, group, found);
            }
            continue;
        }
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let picture = PICTURES.contains(&extension.as_str());
        if !facts.is_file()
            || facts.len() == 0
            || !(picture || VIDEOS.contains(&extension.as_str()))
        {
            continue;
        }
        found.push(File {
            path,
            size: facts.len(),
            modified: facts.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            picture,
            group: group.map(str::to_string),
        });
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    /// Writes a small file at `path` under `root`, making its folders.
    fn put(root: &TempDir, path: &str) -> PathBuf {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"video").unwrap();
        path
    }

    /// The scanned files' paths under `root`, sorted.
    fn listed(root: &TempDir) -> Vec<String> {
        let mut paths: Vec<String> = scan(root.path())
            .unwrap()
            .into_iter()
            .map(|file| {
                let path = file.path.strip_prefix(root.path()).unwrap();
                path.to_string_lossy().replace('\\', "/")
            })
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn videos_and_pictures_are_listed_whoever_made_them() {
        let root = TempDir::new().unwrap();
        put(&root, "Deadlock/Deadlock 2026-12-10 21-03-11.mp4");
        put(&root, "Deadlock/shot.PNG");
        put(&root, "from-obs.mkv");
        put(&root, "notes.txt");
        put(&root, "Deadlock/video.mp4.json");

        assert_eq!(
            listed(&root),
            [
                "Deadlock/Deadlock 2026-12-10 21-03-11.mp4",
                "Deadlock/shot.PNG",
                "from-obs.mkv"
            ]
        );
    }

    #[test]
    fn a_file_carries_its_size_its_time_and_whether_it_is_a_picture() {
        let root = TempDir::new().unwrap();
        let video = put(&root, "a.mp4");
        put(&root, "b.jpg");

        let mut files = scan(root.path()).unwrap();
        files.sort_by(|a, b| a.path.cmp(&b.path));

        assert_eq!(files[0].size, 5);
        assert_eq!(
            files[0].modified,
            fs::metadata(video).unwrap().modified().unwrap()
        );
        assert!(!files[0].picture);
        assert!(files[1].picture);
    }

    #[test]
    fn the_group_is_the_first_folder_under_the_root() {
        let root = TempDir::new().unwrap();
        put(&root, "loose.mp4");
        put(&root, "Deadlock/a.mp4");
        put(&root, "Deadlock/clips/deeper/b.mp4");

        let files = scan(root.path()).unwrap();
        let mut groups: Vec<Option<String>> = files.into_iter().map(|f| f.group).collect();
        groups.sort();

        let deadlock = Some("Deadlock".to_string());
        assert_eq!(groups, [None, deadlock.clone(), deadlock]);
    }

    #[test]
    fn folders_are_looked_into_eight_deep_and_no_deeper() {
        let root = TempDir::new().unwrap();
        put(&root, "1/2/3/4/5/6/7/8/eight.mp4");
        put(&root, "1/2/3/4/5/6/7/8/9/nine.mp4");

        assert_eq!(listed(&root), ["1/2/3/4/5/6/7/8/eight.mp4"]);
    }

    #[test]
    fn dot_names_and_half_written_files_are_skipped() {
        let root = TempDir::new().unwrap();
        put(&root, ".hidden.mp4");
        put(&root, ".thumbnails/a.png");
        put(&root, "Deadlock/saving.mp4.part");
        let empty = put(&root, "Deadlock/just-started.mp4");
        fs::write(empty, b"").unwrap();
        put(&root, "Deadlock/whole.mp4");

        assert_eq!(listed(&root), ["Deadlock/whole.mp4"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_is_not_followed() {
        let root = TempDir::new().unwrap();
        put(&root, "Deadlock/a.mp4");
        std::os::unix::fs::symlink(root.path(), root.path().join("Deadlock/up")).unwrap();

        assert_eq!(listed(&root), ["Deadlock/a.mp4"]);
    }

    #[test]
    fn a_folder_that_is_not_there_is_an_error_not_an_empty_library() {
        let root = TempDir::new().unwrap();

        assert!(scan(&root.path().join("gone")).is_err());
        assert_eq!(scan(root.path()).unwrap(), []);
    }
}
