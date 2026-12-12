//! Where the library's thumbnails are cached: one small picture file per
//! item, in a folder of the app's data folder.
//!
//! This module names and keeps the files. It makes no thumbnail: that
//! takes a video decoder, which the core does not have.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::Item;

/// A thumbnail's size in pixels: 16 to 9.
pub const THUMBNAIL_WIDTH: u32 = 320;
pub const THUMBNAIL_HEIGHT: u32 = 180;
/// How many thumbnails a page holds in memory at most.
pub const THUMBNAILS_HELD: usize = 300;

/// The extension of a cached thumbnail.
const EXTENSION: &str = "jpg";

#[derive(Debug, Clone)]
pub struct Thumbnails {
    folder: PathBuf,
}

impl Thumbnails {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    /// Where `item`'s thumbnail is, or will be. A file that changes gets
    /// another name, so a thumbnail is never shown for other content.
    pub fn file(&self, item: &Item) -> PathBuf {
        self.folder.join(format!("{}.{EXTENSION}", item.key()))
    }

    /// Caches `picture`, an encoded picture file's bytes, as `item`'s
    /// thumbnail. The file appears whole or not at all.
    pub fn store(&self, item: &Item, picture: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let file = self.file(item);
        let unfinished = file.with_extension("part");
        fs::write(&unfinished, picture)?;
        fs::rename(&unfinished, &file).inspect_err(|_| {
            let _ = fs::remove_file(&unfinished);
        })
    }

    /// Deletes the thumbnails that belong to none of `items`, and returns
    /// how many went. Call it with every item of the library, not with a
    /// filtered list.
    pub fn sweep(&self, items: &[Item]) -> usize {
        let wanted: HashSet<OsString> = items
            .iter()
            .filter_map(|item| Some(self.file(item).file_name()?.to_os_string()))
            .collect();
        let Ok(cached) = fs::read_dir(&self.folder) else {
            return 0;
        };
        let stale = cached
            .flatten()
            .filter(|file| !wanted.contains(&file.file_name()))
            .filter(|file| is_ours(&file.path()));
        stale
            .filter(|file| fs::remove_file(file.path()).is_ok())
            .count()
    }
}

/// Only what this module wrote is swept, whatever else is in the folder.
fn is_ours(file: &Path) -> bool {
    let named_by_key = file.file_stem().is_some_and(|stem| {
        stem.len() == 16 && stem.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
    });
    let extension = file.extension().unwrap_or_default();
    named_by_key && (extension == EXTENSION || extension == "part")
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use tempfile::TempDir;

    use super::super::Kind;
    use super::*;

    fn item(path: &str, size: u64) -> Item {
        Item {
            path: path.into(),
            kind: Kind::Recording,
            group: None,
            title: String::new(),
            modified: SystemTime::UNIX_EPOCH,
            size,
            facts: None,
            made_by_the_app: false,
            kept: false,
            match_id: None,
            presence: crate::cloud::Presence::Here,
        }
    }

    #[test]
    fn a_stored_thumbnail_is_found_under_the_item_s_file() {
        let data = TempDir::new().unwrap();
        let thumbnails = Thumbnails::new(data.path().join("thumbnails"));
        let item = item("/videos/a.mp4", 10);
        assert!(!thumbnails.file(&item).exists());

        thumbnails.store(&item, b"a picture").unwrap();

        assert_eq!(fs::read(thumbnails.file(&item)).unwrap(), b"a picture");
        assert!(thumbnails.file(&item).starts_with(data.path()));
    }

    #[test]
    fn a_changed_file_does_not_get_the_old_thumbnail() {
        let data = TempDir::new().unwrap();
        let thumbnails = Thumbnails::new(data.path());
        thumbnails
            .store(&item("/videos/a.mp4", 10), b"old")
            .unwrap();

        assert!(!thumbnails.file(&item("/videos/a.mp4", 11)).exists());
    }

    #[test]
    fn a_sweep_removes_only_thumbnails_of_items_that_are_gone() {
        let data = TempDir::new().unwrap();
        let thumbnails = Thumbnails::new(data.path());
        let (stays, goes) = (item("/videos/a.mp4", 10), item("/videos/b.mp4", 10));
        thumbnails.store(&stays, b"a").unwrap();
        thumbnails.store(&goes, b"b").unwrap();
        // Not a thumbnail: not this module's to delete.
        fs::write(data.path().join("library.db"), b"index").unwrap();

        let swept = thumbnails.sweep(std::slice::from_ref(&stays));

        assert_eq!(swept, 1);
        assert!(thumbnails.file(&stays).exists());
        assert!(!thumbnails.file(&goes).exists());
        assert!(data.path().join("library.db").exists());
    }

    #[test]
    fn a_sweep_with_no_cache_folder_does_nothing() {
        let data = TempDir::new().unwrap();

        assert_eq!(Thumbnails::new(data.path().join("none")).sweep(&[]), 0);
    }
}
