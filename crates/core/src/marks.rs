//! The marks file of earlier versions.
//!
//! A mark is how far into a video a moment is that the player marked with
//! the mark key while it was recorded. The library's index holds them
//! ([`crate::library::Index::mark`]), so they follow a renamed file. Before
//! that they were kept in one JSON file in the app's data folder, from a
//! recording's path to its marks in seconds; [`move_into`] brings what is
//! in it into the index once.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::library::Index;

/// The marks file's name inside the app's data folder.
pub const FILE: &str = "marks.json";

/// Moves the marks in the marks file `file` into `index`, then deletes
/// the file. Does nothing when there is no such file; one that cannot be
/// read is deleted all the same, as the marks file always was.
pub fn move_into(file: &Path, index: &mut Index) {
    let Ok(text) = fs::read_to_string(file) else {
        return;
    };
    let stored: BTreeMap<String, Vec<f64>> = serde_json::from_str(&text).unwrap_or_default();
    for (recording, seconds) in stored {
        let marks: Vec<Duration> = seconds
            .into_iter()
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .map(Duration::from_secs_f64)
            .collect();
        index.mark(Path::new(&recording), &marks);
    }
    if let Err(e) = fs::remove_file(file) {
        log::warn!("could not delete the old marks file: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_marks_file_is_moved_into_the_index_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let (first, second) = (dir.path().join("1.mp4"), dir.path().join("2.mp4"));
        fs::write(&first, b"1").unwrap();
        fs::write(&second, b"2").unwrap();
        let stored = BTreeMap::from([
            (first.to_string_lossy().into_owned(), vec![12.5, 80.0]),
            (second.to_string_lossy().into_owned(), vec![3.0]),
        ]);
        fs::write(&file, serde_json::to_string(&stored).unwrap()).unwrap();
        let mut index = Index::in_memory();

        move_into(&file, &mut index);
        move_into(&file, &mut index);

        let secs = Duration::from_secs_f64;
        assert_eq!(index.marks(&first), [secs(12.5), secs(80.0)]);
        assert_eq!(index.marks(&second), [secs(3.0)]);
        assert!(!file.exists());
    }

    #[test]
    fn a_marks_file_that_cannot_be_read_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        fs::write(&file, "not json").unwrap();

        move_into(&file, &mut Index::in_memory());

        assert!(!file.exists());
    }
}
