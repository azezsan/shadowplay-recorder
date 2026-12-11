//! The edit: how a video is cut and dressed, as plain data.
//!
//! For now an edit is one whole video. The editor's tickets add its parts
//! in order, the items laid over them and their values over time; the
//! renderer (`recorder-render`) draws whatever an edit holds, for the
//! preview and for the export alike.

use std::path::{Path, PathBuf};

/// An edit of one source video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// The video the edit is made from.
    pub source: PathBuf,
}

impl Edit {
    /// The edit a video starts with: all of it, untouched.
    pub fn of(source: &Path) -> Self {
        Self {
            source: source.to_path_buf(),
        }
    }
}
