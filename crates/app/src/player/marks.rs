//! Where the player reads a video's marked moments from.
//!
//! The engine writes them to the marks file as each recording is saved
//! (`recorder_core::marks`). [`keep_in`] names that file once, at the
//! start; without it (tests, a run with no data folder) no video has
//! marks.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, Global};

struct MarksFile(PathBuf);

impl Global for MarksFile {}

/// Reads marks from `file` from now on.
pub fn keep_in(file: PathBuf, cx: &mut App) {
    cx.set_global(MarksFile(file));
}

/// The marked moments of `video`, earliest first.
pub fn of(video: &Path, cx: &App) -> Vec<Duration> {
    cx.try_global::<MarksFile>()
        .map(|file| recorder_core::marks::of(&file.0, video))
        .unwrap_or_default()
}
