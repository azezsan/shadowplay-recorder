//! Where the player reads a video's marked moments from.
//!
//! The engine hands each saved recording's marks to the app, which notes
//! them in the library's index (`recorder_core::library::Index::mark`).
//! Without the app's library (a run with none) no video has marks.

use std::path::Path;
use std::time::Duration;

use gpui_kit::App;

/// The marked moments of `video`, earliest first.
pub fn of(video: &Path, cx: &App) -> Vec<Duration> {
    crate::app::library_files(cx)
        .map(|library| library.index(|index| index.marks(video)))
        .unwrap_or_default()
}
