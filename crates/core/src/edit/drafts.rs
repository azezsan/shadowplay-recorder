//! Drafts: the edit the app saves by itself for a video, so that it is
//! offered again when the video is reopened.
//!
//! [`Drafts`] is a folder with one JSON file per draft. A draft belongs to
//! its video by the video's path, size and modified time:
//!
//! - a video that was changed since (another size or time) has no draft;
//! - a video that was renamed or moved keeps its draft: a draft whose
//!   size and time are the video's and whose own video is no longer where
//!   it was is taken to be this video's, under its old name.
//!
//! Only the newest [`KEPT`] drafts stay; saving one removes the oldest
//! beyond that.
//!
//! A draft written by a newer version of the app may hold what this
//! version does not know. A field it does not know is ignored, and an item
//! of a list that it cannot read (a kind of item added later) is left out,
//! so the rest of the draft still opens.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_path_to_error::Segment;

use super::Edit;

/// How many drafts are kept, the newest ones.
pub const KEPT: usize = 20;

const ENDING: &str = "json";

/// The drafts in one folder.
#[derive(Clone, Debug)]
pub struct Drafts {
    folder: PathBuf,
}

/// Whose draft a file is and when it was saved: everything in the file
/// but the edit.
#[derive(Debug, Serialize, Deserialize)]
struct Owner {
    video: PathBuf,
    size: u64,
    /// The video's modified time, in nanoseconds since 1970.
    modified: u64,
    /// When the draft was saved, in milliseconds since 1970.
    saved: u64,
}

#[derive(Serialize)]
struct Stored<'a> {
    #[serde(flatten)]
    owner: Owner,
    edit: &'a Edit,
}

impl Drafts {
    pub fn in_folder(folder: &Path) -> Self {
        Self {
            folder: folder.to_path_buf(),
        }
    }

    /// Saves `edit` as the draft of its source video, in place of the one
    /// it had, and removes the oldest drafts beyond [`KEPT`].
    pub fn save(&self, edit: &Edit, now: SystemTime) -> io::Result<()> {
        let video = &edit.source;
        let (size, modified) = facts(video)?;
        fs::create_dir_all(&self.folder)?;
        self.delete(video);
        let stored = Stored {
            owner: Owner {
                video: video.clone(),
                size,
                modified,
                saved: since_1970(now).as_millis() as u64,
            },
            edit,
        };
        let file = self.folder.join(name(video, size, modified));
        // Written beside and renamed, so that a draft is whole or absent.
        let unfinished = file.with_extension("tmp");
        fs::write(&unfinished, serde_json::to_vec(&stored)?)?;
        fs::rename(&unfinished, &file)?;
        self.keep_the_newest();
        Ok(())
    }

    /// The draft of `video`, which runs for `length`. `None` when it has
    /// none, or when what was saved cannot be an edit of this video.
    pub fn of(&self, video: &Path, length: Duration) -> Option<Edit> {
        let (size, modified) = facts(video).ok()?;
        let (file, _) = self
            .files()
            .into_iter()
            .filter_map(|(file, owner)| Some((file, owner?)))
            .filter(|(_, owner)| owner.is_of(video, size, modified))
            .max_by_key(|(_, owner)| owner.saved)?;
        let mut stored: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
        let mut edit: Edit = known(stored.get_mut("edit")?.take())?;
        // The video may have been renamed since.
        edit.source = video.to_path_buf();
        suits(&edit, length.as_secs_f64()).then_some(edit)
    }

    /// Removes the draft of `video`, if it has one.
    pub fn delete(&self, video: &Path) {
        let now = facts(video).ok();
        for (file, owner) in self.files() {
            let Some(owner) = owner else { continue };
            // A draft of an earlier file at this path is nobody's now.
            let gone = owner.video == video
                || now.is_some_and(|(size, modified)| owner.is_of(video, size, modified));
            if gone {
                _ = fs::remove_file(file);
            }
        }
    }

    /// Every draft file, with whose it is when that can be read.
    fn files(&self) -> Vec<(PathBuf, Option<Owner>)> {
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|file| file.extension().is_some_and(|ending| ending == ENDING))
            .map(|file| {
                let owner = fs::read(&file)
                    .ok()
                    .and_then(|stored| serde_json::from_slice(&stored).ok());
                (file, owner)
            })
            .collect()
    }

    fn keep_the_newest(&self) {
        let mut files = self.files();
        // A file that cannot be read counts as the oldest.
        files.sort_by_key(|(_, owner)| std::cmp::Reverse(owner.as_ref().map(|owner| owner.saved)));
        for (file, _) in files.into_iter().skip(KEPT) {
            _ = fs::remove_file(file);
        }
    }
}

impl Owner {
    /// Whether this is the draft of the video now at `video`.
    fn is_of(&self, video: &Path, size: u64, modified: u64) -> bool {
        self.size == size
            && self.modified == modified
            && (self.video == video || !self.video.exists())
    }
}

fn since_1970(time: SystemTime) -> Duration {
    time.duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// A video file's size and modified time.
fn facts(video: &Path) -> io::Result<(u64, u64)> {
    let facts = fs::metadata(video)?;
    Ok((facts.len(), since_1970(facts.modified()?).as_nanos() as u64))
}

/// The name of the draft file of a video: the same for the same path,
/// size and time, in every version of the app (FNV-1a).
fn name(video: &Path, size: u64, modified: u64) -> String {
    let path = video.to_string_lossy();
    let bytes = path
        .bytes()
        .chain(size.to_le_bytes())
        .chain(modified.to_le_bytes());
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}.{ENDING}")
}

/// Whether `edit` can be an edit of a video `length` seconds long: its
/// parts are stretches of it, in its order, and its holds show pictures
/// of it.
fn suits(edit: &Edit, length: f64) -> bool {
    let mut from = 0.0;
    !edit.parts.is_empty()
        // A part of a joined video is not judged by this one's length.
        && edit.parts.iter().filter(|part| part.video == 0).all(|part| {
            if part.is_hold() {
                // A hold shows one picture: the one at a cut, the last one
                // before the end, or the end of a part played backwards.
                // It takes no stretch, so the next part may start before
                // it.
                return part.start == part.end && (0.0..=length + 1e-6).contains(&part.start);
            }
            let fine = part.start >= from && part.end > part.start && part.end <= length + 1e-6;
            from = part.end;
            fine
        })
}

/// Reads `stored` as a `T`, leaving out every item of a list that cannot
/// be read. `None` when what cannot be read is not an item of a list.
fn known<T: DeserializeOwned>(mut stored: Value) -> Option<T> {
    loop {
        match serde_path_to_error::deserialize::<_, T>(&stored) {
            Ok(read) => return Some(read),
            Err(e) => {
                if !leave_out(&mut stored, e.path()) {
                    return None;
                }
            }
        }
    }
}

/// Removes the innermost list item on `path`. Returns whether there was
/// one.
fn leave_out(stored: &mut Value, path: &serde_path_to_error::Path) -> bool {
    let path: Vec<&Segment> = path.iter().collect();
    let Some(item) = path
        .iter()
        .rposition(|segment| matches!(segment, Segment::Seq { .. }))
    else {
        return false;
    };
    let mut list = stored;
    for segment in &path[..item] {
        let inside = match segment {
            Segment::Seq { index } => list.get_mut(*index),
            Segment::Map { key } => list.get_mut(key.as_str()),
            Segment::Enum { variant } => list.get_mut(variant.as_str()),
            Segment::Unknown => None,
        };
        let Some(inside) = inside else {
            return false;
        };
        list = inside;
    }
    match (list.as_array_mut(), path[item]) {
        (Some(list), Segment::Seq { index }) if *index < list.len() => {
            list.remove(*index);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const TEN_SECONDS: Duration = Duration::from_secs(10);

    /// A folder of drafts beside a folder of videos.
    struct Fixture {
        dir: TempDir,
        drafts: Drafts,
        clock: u64,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let drafts = Drafts::in_folder(&dir.path().join("drafts"));
            Self {
                dir,
                drafts,
                clock: 0,
            }
        }

        /// A file standing for a video ten seconds long.
        fn video(&self, name: &str) -> PathBuf {
            let video = self.dir.path().join(name);
            fs::write(&video, b"a video").unwrap();
            video
        }

        /// Saves `edit`, a second after whatever was saved before.
        fn save(&mut self, edit: &Edit) {
            self.clock += 1;
            let now = UNIX_EPOCH + Duration::from_secs(self.clock);
            self.drafts.save(edit, now).unwrap();
        }

        fn draft(&self, video: &Path) -> Option<Edit> {
            self.drafts.of(video, TEN_SECONDS)
        }
    }

    /// An edit of `video` cut at `at` seconds.
    fn cut(video: &Path, at: f64) -> Edit {
        let mut edit = Edit::of(video, TEN_SECONDS);
        assert!(edit.split(at));
        edit
    }

    #[test]
    fn a_saved_draft_is_given_back_for_its_video_and_no_other() {
        let mut f = Fixture::new();
        let (a, b) = (f.video("a.mp4"), f.video("b.mp4"));
        let edit = cut(&a, 4.0);

        f.save(&edit);

        assert_eq!(f.draft(&a), Some(edit));
        assert_eq!(f.draft(&b), None);
    }

    #[test]
    fn a_draft_that_holds_a_picture_is_given_back() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        let ten = TEN_SECONDS.as_secs_f64();
        // A hold in the middle, one at the start and one at the very end.
        let mut held = Edit::of(&a, TEN_SECONDS);
        assert!(held.hold(4.0));
        assert!(held.hold(0.0));
        let length = held.length();
        assert!(held.hold(length));
        assert!(held.parts.last().unwrap().is_hold());
        // A hold before a part played backwards shows the end of its
        // footage.
        let mut backwards = cut(&a, 4.0);
        assert!(backwards.reverse(&[1], ten));
        assert!(backwards.hold(4.0));

        for edit in [held, backwards] {
            f.save(&edit);
            assert_eq!(f.draft(&a), Some(edit));
        }
    }

    #[test]
    fn a_later_draft_takes_the_place_of_the_earlier_one() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        f.save(&cut(&a, 4.0));

        f.save(&cut(&a, 6.0));

        assert_eq!(f.draft(&a), Some(cut(&a, 6.0)));
        assert_eq!(
            fs::read_dir(f.dir.path().join("drafts")).unwrap().count(),
            1
        );
    }

    #[test]
    fn a_video_that_was_changed_since_has_no_draft() {
        let mut f = Fixture::new();
        let (a, b) = (f.video("a.mp4"), f.video("b.mp4"));
        f.save(&cut(&a, 4.0));
        f.save(&cut(&b, 4.0));

        // Another size.
        fs::write(&a, b"a longer video").unwrap();
        // The same size at another time.
        let file = fs::File::options().write(true).open(&b).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();

        assert_eq!(f.draft(&a), None);
        assert_eq!(f.draft(&b), None);
    }

    #[test]
    fn a_draft_follows_its_video_to_another_name() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        f.save(&cut(&a, 4.0));
        let renamed = f.dir.path().join("the best fight.mp4");

        fs::rename(&a, &renamed).unwrap();

        // The draft is an edit of the video where it is now.
        assert_eq!(f.draft(&renamed), Some(cut(&renamed, 4.0)));
        assert_eq!(f.draft(&a), None);

        // And it stays one draft when saved under the new name.
        f.save(&cut(&renamed, 6.0));
        assert_eq!(f.draft(&renamed), Some(cut(&renamed, 6.0)));
        assert_eq!(
            fs::read_dir(f.dir.path().join("drafts")).unwrap().count(),
            1
        );
    }

    #[test]
    fn a_copy_of_a_video_does_not_take_the_draft_of_the_original() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        f.save(&cut(&a, 4.0));
        let copy = f.dir.path().join("a copy.mp4");
        fs::copy(&a, &copy).unwrap();
        let modified = fs::metadata(&a).unwrap().modified().unwrap();
        let file = fs::File::options().write(true).open(&copy).unwrap();
        file.set_modified(modified).unwrap();

        assert_eq!(f.draft(&copy), None);
        assert_eq!(f.draft(&a), Some(cut(&a, 4.0)));
    }

    #[test]
    fn the_newest_twenty_drafts_are_kept() {
        let mut f = Fixture::new();
        let videos: Vec<PathBuf> = (0..22).map(|n| f.video(&format!("{n}.mp4"))).collect();
        for video in &videos {
            f.save(&cut(video, 4.0));
        }
        // The oldest that is left is saved again, which makes it the newest.
        f.save(&cut(&videos[2], 6.0));
        f.save(&cut(&f.video("one more.mp4"), 4.0));

        let kept: Vec<usize> = (0..22).filter(|n| f.draft(&videos[*n]).is_some()).collect();

        // 0 and 1 went at the 21st and 22nd, 3 at the one more; 2 stayed.
        assert_eq!(kept, [vec![2], (4..22).collect()].concat());
        assert_eq!(
            fs::read_dir(f.dir.path().join("drafts")).unwrap().count(),
            KEPT
        );
    }

    #[test]
    fn a_deleted_draft_is_not_given_back() {
        let mut f = Fixture::new();
        let (a, b) = (f.video("a.mp4"), f.video("b.mp4"));
        f.save(&cut(&a, 4.0));
        f.save(&cut(&b, 4.0));

        f.drafts.delete(&a);

        assert_eq!(f.draft(&a), None);
        assert_eq!(f.draft(&b), Some(cut(&b, 4.0)));
    }

    #[test]
    fn a_draft_that_cannot_be_an_edit_of_the_video_is_not_given_back() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        f.save(&cut(&a, 4.0));

        // The video is said to be shorter than the draft's parts.
        assert_eq!(f.drafts.of(&a, Duration::from_secs(5)), None);
    }

    /// Rewrites the one draft file as `change` leaves it.
    fn rewrite(f: &Fixture, change: impl FnOnce(&mut Value)) {
        let folder = f.dir.path().join("drafts");
        let file = fs::read_dir(folder)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut stored: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        change(&mut stored);
        fs::write(&file, serde_json::to_vec(&stored).unwrap()).unwrap();
    }

    #[test]
    fn a_draft_from_a_newer_version_opens_without_what_this_one_does_not_know() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        f.save(&cut(&a, 4.0));

        rewrite(&f, |stored| {
            stored["edit"]["holograms"] = serde_json::json!([{ "kind": "hologram", "at": 2.0 }]);
            stored["edit"]["parts"][0]["glow"] = serde_json::json!(0.5);
            stored["written_by"] = serde_json::json!("9.0.0");
        });

        assert_eq!(f.draft(&a), Some(cut(&a, 4.0)));
    }

    #[test]
    fn a_file_that_is_no_draft_is_passed_over() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        f.save(&cut(&a, 4.0));
        fs::write(f.dir.path().join("drafts/broken.json"), b"{ not json").unwrap();

        assert_eq!(f.draft(&a), Some(cut(&a, 4.0)));
    }

    #[test]
    fn a_draft_whose_edit_cannot_be_read_is_not_given_back() {
        let mut f = Fixture::new();
        let a = f.video("a.mp4");
        f.save(&cut(&a, 4.0));

        rewrite(&f, |stored| stored["edit"] = serde_json::json!("nothing"));

        assert_eq!(f.draft(&a), None);
    }

    /// What an edit with items laid over it looks like to the reader: a
    /// list whose items say their kind.
    #[derive(Debug, PartialEq, Deserialize)]
    struct Dressed {
        items: Vec<Item>,
        tracks: Vec<Track>,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum Item {
        Text { words: String },
        Blur { strength: f64 },
    }

    #[derive(Debug, PartialEq, Deserialize)]
    struct Track {
        name: String,
        items: Vec<Item>,
    }

    #[test]
    fn an_item_of_a_kind_not_known_is_left_out_and_the_rest_is_read() {
        let stored = serde_json::json!({
            "items": [
                { "kind": "text", "words": "gg" },
                { "kind": "hologram", "depth": 3 },
                { "kind": "blur", "strength": 0.5 },
                { "kind": "smell", "of": "victory" },
            ],
            "tracks": [
                { "name": "Text", "items": [
                    { "kind": "hologram", "depth": 1 },
                    { "kind": "text", "words": "wp" },
                ] },
            ],
        });

        let read: Dressed = known(stored).unwrap();

        assert_eq!(
            read,
            Dressed {
                items: vec![
                    Item::Text { words: "gg".into() },
                    Item::Blur { strength: 0.5 },
                ],
                tracks: vec![Track {
                    name: "Text".into(),
                    items: vec![Item::Text { words: "wp".into() }],
                }],
            }
        );
    }

    #[test]
    fn what_cannot_be_read_outside_a_list_makes_the_whole_unreadable() {
        let stored = serde_json::json!({ "items": "none", "tracks": [] });

        assert_eq!(known::<Dressed>(stored), None);
    }

    // ---- Text (#65) ----

    #[test]
    fn a_text_in_a_font_this_version_does_not_have_is_left_out_and_the_rest_read() {
        let stored = serde_json::json!({
            "source": "video.mp4",
            "parts": [{"start": 0.0, "end": 10.0}],
            "texts": [
                {"words": "GG", "start": 1.0, "end": 2.0, "font": "Anton"},
                {"words": "WP", "start": 3.0, "end": 4.0, "font": "A font of next year"},
                {"words": "EZ", "start": 5.0, "end": 6.0},
            ],
        });

        let edit: Edit = known(stored).unwrap();

        let words: Vec<&str> = edit.texts.iter().map(|text| text.words.as_str()).collect();
        assert_eq!(words, ["GG", "EZ"]);
    }
}
