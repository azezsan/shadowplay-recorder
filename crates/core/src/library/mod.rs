//! The library: every recording, clip, screenshot and export under the
//! recordings folder, as the app lists them.
//!
//! The files are the truth (`docs/adr/0005-file-system-is-the-librarys-truth.md`).
//! The parts, in the order a refresh uses them:
//!
//! - [`scan`] walks the folder and returns the [`File`]s a library lists.
//!   It reads names, sizes and times only, so it is quick.
//! - [`Index`] is the SQLite file in the app's data folder. [`Index::list`]
//!   turns the scanned files into [`Item`]s, adding what the index holds
//!   about each and forgetting files that are gone.
//! - [`Listing`] is what a page shows: the items under a [`Filter`], the
//!   counts beside each filter, which items are new, and the rows of cards
//!   under their day headings.
//! - [`Thumbnails`] names each item's cached thumbnail file.
//! - [`watch`] says when the folder has changed and gone quiet again.
//!
//! What a person does to items is beside those: [`Index::keep`] marks one
//! as kept, [`rename`] gives one another title, [`recycle`] sends some to
//! the Recycle Bin (a [`Bin`]) and [`delete_permanently`] does what it
//! says. The rules that keep a file from being lost are in `actions.rs`.
//!
//! [`HoverPreview`] is the rule for the video a card plays while the
//! pointer rests on it.
//!
//! Nothing here opens a video. What is slow to read from one (its length,
//! its picture's size) is read by the caller for the cards on screen and
//! handed to [`Index::remember`].

mod actions;
// The hover preview (#43).
mod hover;
mod index;
mod listing;
mod scan;
mod text;
mod thumbnails;
mod watch;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::recording_name;

pub use actions::{
    Bin, BinError, Removed, RenameError, SystemBin, delete_permanently, recycle, rename, testing,
};
pub use index::Index;
pub use listing::{Counts, Filter, Heading, Listing, Row, Show, columns};
pub use scan::{DEPTH, File, scan};
pub use text::{length_text, size_text, when_text};
// Match id search (#44).
pub use text::match_text;
pub use thumbnails::{THUMBNAIL_HEIGHT, THUMBNAIL_WIDTH, THUMBNAILS_HELD, Thumbnails};
pub use watch::{QUIET, Watcher, watch};
// The hover preview (#43).
pub use hover::{HOVER_PREVIEW_WIDTH, HoverPreview, REST, Rest, plays_a_hover_preview};

/// What a library item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Recording,
    Clip,
    Screenshot,
    Export,
}

impl Kind {
    pub fn is_video(self) -> bool {
        self != Self::Screenshot
    }

    /// The word the index stores for the kind.
    fn word(self) -> &'static str {
        match self {
            Self::Recording => "recording",
            Self::Clip => "clip",
            Self::Screenshot => "screenshot",
            Self::Export => "export",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        [Self::Recording, Self::Clip, Self::Screenshot, Self::Export]
            .into_iter()
            .find(|kind| kind.word() == word)
    }
}

/// What is slow to read from a file, and so kept in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    /// `None` for a picture, and for a video whose length cannot be read.
    pub length: Option<Duration>,
    /// The picture's width and height in pixels.
    pub picture: Option<(u32, u32)>,
}

/// One file of the library, with what the index knows about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub kind: Kind,
    /// The first folder under the recordings folder that holds the file:
    /// its game. `None` for a file in the recordings folder itself.
    pub group: Option<String>,
    /// The file's name without the date the app puts in it.
    pub title: String,
    pub modified: SystemTime,
    /// In bytes.
    pub size: u64,
    /// `None` until the file has been read, see [`Index::remember`].
    pub facts: Option<Facts>,
    /// The app or its recorder made the file. Another program's file is
    /// listed and never deleted by a retention rule.
    pub made_by_the_app: bool,
    /// The item is kept: no retention rule deletes or counts it.
    pub kept: bool,
    /// The match a match recording is of (#44): from the file's name, or
    /// what the index kept when the name no longer says.
    pub match_id: Option<String>,

    // Cloud folders (#47).
    /// Where the file's content is. Always here until `cloud::mark` has
    /// read it for a library in a cloud folder.
    pub presence: crate::cloud::Presence,
}

impl Item {
    /// The file's content is only in the cloud: opening it downloads it.
    pub fn is_online_only(&self) -> bool {
        self.presence == crate::cloud::Presence::OnlineOnly
    }

    pub fn length(&self) -> Option<Duration> {
        self.facts.and_then(|facts| facts.length)
    }

    /// Names this file as it is now: a changed file gets another key, so
    /// what was cached for the old one is not shown for the new.
    pub fn key(&self) -> String {
        key(&self.path, self.size, self.modified)
    }
}

fn key(path: &Path, size: u64, modified: SystemTime) -> String {
    // FNV-1a, written out because the key names files on disk and must not
    // change with the Rust version, as the standard hasher may.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(path.as_os_str().as_encoded_bytes());
    feed(&size.to_le_bytes());
    feed(&millis(modified).to_le_bytes());
    format!("{hash:016x}")
}

/// Milliseconds since 1970, the form times take in the index.
fn millis(time: SystemTime) -> i64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

/// The file name without its extension and without what the app puts
/// after the title in a name (`recording_name`): the start
/// (`Game 2026-12-10 21-03-11`), the match (` match 81038409`), the " (2)"
/// of a second file with the same name, and an export's " (edited)". A file
/// named only with a match id is titled after its game, Deadlock.
fn title(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let recording = stem.strip_suffix(EDITED).unwrap_or(&stem);
    match recording_name::read(recording) {
        Some(named) => named.title,
        None => stem.into_owned(),
    }
}

/// The match id a file's name carries, in the name the app gives a match
/// recording or in today's app's (the id alone). An export of a match
/// recording carries its match's.
pub fn match_id_in_name(path: &Path) -> Option<String> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let recording = stem.strip_suffix(EDITED).unwrap_or(&stem);
    recording_name::read(recording)?.match_id
}

/// What the editor adds to the name of the video an export was made from.
pub(crate) const EDITED: &str = " (edited)";

/// A file's kind when the index does not know what made it: a picture is a
/// screenshot, a video the editor named is an export, any other video is a
/// recording.
fn kind_by_name(file: &File) -> Kind {
    let stem = file.path.file_stem().unwrap_or_default().to_string_lossy();
    if file.picture {
        Kind::Screenshot
    } else if stem.ends_with(EDITED) {
        Kind::Export
    } else {
        Kind::Recording
    }
}

/// The library under `root` as it is now: one [`scan`] brought in step
/// with `index`. Fails when the folder cannot be read, as [`scan`] does.
pub fn items(root: &Path, index: &mut Index) -> std::io::Result<Vec<Item>> {
    Ok(index.list(root, scan(root)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_the_name_without_the_date_the_app_adds() {
        let title = |name: &str| title(Path::new(name));

        assert_eq!(title("Deadlock 2026-12-10 21-03-11.mp4"), "Deadlock");
        assert_eq!(title("Deadlock 2026-12-10 21-03-11 (2).mp4"), "Deadlock");
        assert_eq!(
            title("Deadlock 2026-12-10 21-03-11 match 81038409.mp4"),
            "Deadlock"
        );
        assert_eq!(
            title("Deadlock 2026-12-10 21-03-11 match 81038409 (2) (edited).mp4"),
            "Deadlock"
        );
        // Today's app's name for a Deadlock match recording: the card
        // shows the match id beside the title, not as it.
        assert_eq!(title("81038409.mp4"), "Deadlock");
        assert_eq!(title("81038409 (2).mp4"), "Deadlock");
        assert_eq!(
            title("Hades II 2026-12-10 21-03-11 (edited).mp4"),
            "Hades II"
        );
        // A renamed item, and a file another program made, keep their name.
        assert_eq!(title("the pentakill.mp4"), "the pentakill");
        assert_eq!(title("match-81038409.mp4"), "match-81038409");
        assert_eq!(title("2026-12-10 21-03-11.mp4"), "2026-12-10 21-03-11");
    }

    #[test]
    fn a_changed_file_gets_another_key() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let path = Path::new("/videos/Deadlock/a.mp4");

        assert_eq!(key(path, 10, at), key(path, 10, at));
        assert_ne!(key(path, 10, at), key(path, 11, at));
        assert_ne!(
            key(path, 10, at),
            key(path, 10, at + Duration::from_secs(1))
        );
        assert_ne!(key(path, 10, at), key(Path::new("/videos/b.mp4"), 10, at));
    }
}
