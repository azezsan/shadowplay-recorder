//! Marked moments, kept by recording.
//!
//! A mark is how far into a video a moment is that the player marked with
//! the mark key while it was recorded. Marks are something only the app
//! knows, so they belong in the library's index
//! (`docs/adr/0005-file-system-is-the-librarys-truth.md`). Until the index
//! holds them they are kept here: one JSON file in the app's data folder,
//! from a recording's path to its marks in seconds.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

/// The marks file's name inside the app's data folder.
pub const FILE: &str = "marks.json";

type Stored = BTreeMap<String, Vec<f64>>;

fn read(file: &Path) -> Stored {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Adds `marks` to those of `recording` in the marks file `file`.
pub fn add(file: &Path, recording: &Path, marks: &[Duration]) -> io::Result<()> {
    if marks.is_empty() {
        return Ok(());
    }
    let mut stored = read(file);
    let of_recording = stored
        .entry(recording.to_string_lossy().into_owned())
        .or_default();
    of_recording.extend(marks.iter().map(Duration::as_secs_f64));
    of_recording.sort_by(f64::total_cmp);
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, serde_json::to_string_pretty(&stored)?)
}

/// The marks of `recording`, earliest first.
pub fn of(file: &Path, recording: &Path) -> Vec<Duration> {
    read(file)
        .get(&*recording.to_string_lossy())
        .map(|marks| {
            marks
                .iter()
                .filter(|seconds| seconds.is_finite() && **seconds >= 0.0)
                .map(|seconds| Duration::from_secs_f64(*seconds))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_kept_by_recording() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data").join(FILE);
        let (first, second) = (Path::new("D:/Videos/1.mp4"), Path::new("D:/Videos/2.mp4"));
        let secs = Duration::from_secs_f64;

        add(&file, first, &[secs(80.0), secs(12.5)]).unwrap();
        add(&file, second, &[secs(3.0)]).unwrap();
        add(&file, first, &[secs(40.0)]).unwrap();

        assert_eq!(of(&file, first), [secs(12.5), secs(40.0), secs(80.0)]);
        assert_eq!(of(&file, second), [secs(3.0)]);
        assert_eq!(of(&file, Path::new("D:/Videos/3.mp4")), []);
    }

    #[test]
    fn a_recording_without_marks_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);

        add(&file, Path::new("a.mp4"), &[]).unwrap();

        assert!(!file.exists());
    }

    #[test]
    fn a_marks_file_that_cannot_be_read_is_started_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        fs::write(&file, "not json").unwrap();

        add(&file, Path::new("a.mp4"), &[Duration::from_secs(5)]).unwrap();

        assert_eq!(of(&file, Path::new("a.mp4")), [Duration::from_secs(5)]);
    }
}
