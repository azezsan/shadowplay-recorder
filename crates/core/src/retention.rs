//! Deletes the oldest videos in the recordings folder under the retention
//! rule: the size cap keeps them under a total size, and fill the disk
//! keeps the free-space reserve free on the folder's disk.
//!
//! Which videos a rule counts and deletes is its [`Scope`]. Today's app
//! works on every video directly in the one folder ShadowPlay saves in. The
//! new app's recordings folder is the library's root: it holds one folder
//! per game and whatever else the user keeps there, so its rules work on
//! what the library's index says of each item ([`deletable`]) and on
//! nothing else. A lost index makes a rule delete less, never more
//! (`docs/adr/0005-file-system-is-the-librarys-truth.md`).
//!
//! A rule deletes for good: a file in the Recycle Bin still fills the
//! disk. Each deletion is logged, which writes it to the activity.
//!
//! In a cloud folder ([`Scope::Cloud`]) a rule never deletes, because a
//! file deleted there is deleted from the cloud. In OneDrive and Dropbox
//! it counts only the local copies and asks the provider to free the
//! oldest, which stay in the cloud. In Google Drive it does nothing.
//!
//! Beside the rules are what the settings page says about them
//! ([`Usage`], [`usage_text`], [`limit_text`]) and when the warning about
//! a nearly full disk is due ([`LowDisk`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::cloud::{Pc, Presence, Provider};
use crate::library::{self, Index, Item, Kind};
use crate::recorder::has_extension;

const VIDEO_EXTENSIONS: [&str; 5] = ["mp4", "mkv", "avi", "mov", "wmv"];
pub const GIB: u64 = 1024 * 1024 * 1024;
/// The automatic reserve is this many times the largest recording.
const AUTOMATIC_RESERVE_FACTOR: f64 = 1.5;
/// The automatic reserve while the folder holds no recording to learn from.
pub const STARTING_RESERVE: u64 = 30 * GIB;
/// The folder under the recordings folder that holds shared copies.
const SHARED_FOLDER: &str = "Shared";

pub fn gib_to_bytes(gib: f64) -> u64 {
    (gib.max(0.0) * GIB as f64) as u64
}

/// The videos of the recordings folder that a retention rule works on.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    /// Every video directly in the folder: the one folder ShadowPlay saves
    /// a game's recordings in.
    Folder,
    /// The library's items, as its index lists them: those of them a rule
    /// may delete ([`deletable`]), wherever under the recordings folder
    /// they are.
    Library(&'a [Item]),
    /// The library's items in the folder of a cloud provider: the local
    /// copies of those a rule may delete, which it frees instead. In a
    /// folder of a provider that frees nothing, none.
    Cloud {
        items: &'a [Item],
        provider: Provider,
        pc: &'a dyn Pc,
    },
}

impl Scope<'_> {
    /// True where a rule has nothing it may do.
    fn is_left_alone(&self) -> bool {
        matches!(self, Self::Cloud { provider, .. } if !provider.frees_space())
    }
}

/// True for an item a retention rule counts: one it may delete whose
/// content is on this PC. A file that is online only, or on its way there,
/// uses no space a rule could free.
fn counted(item: &Item) -> bool {
    deletable(item) && item.presence == Presence::Here
}

/// True for an item a retention rule may delete, and so counts: a
/// recording or a clip that the index says the app or its recorder made,
/// and that is not kept. An export, a shared copy, a screenshot and a file
/// from another program never are.
pub fn deletable(item: &Item) -> bool {
    let shared = item
        .group
        .as_deref()
        .is_some_and(|group| group.eq_ignore_ascii_case(SHARED_FOLDER));
    item.made_by_the_app
        && !item.kept
        && !shared
        && matches!(item.kind, Kind::Recording | Kind::Clip)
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

/// The videos in `scope` that a rule counts and may delete, oldest first.
/// Videos modified at or after `keep_since` belong to the recording in
/// progress and are left out.
fn videos(folder: &Path, scope: Scope, keep_since: Option<SystemTime>) -> Vec<Video> {
    let mut videos = match scope {
        Scope::Folder => videos_in(folder),
        Scope::Cloud { .. } if scope.is_left_alone() => Vec::new(),
        Scope::Library(items) | Scope::Cloud { items, .. } => items
            .iter()
            .filter(|item| counted(item))
            .map(|item| Video {
                modified: item.modified,
                size: item.size,
                path: item.path.clone(),
            })
            .collect(),
    };
    videos.retain(|v| keep_since.is_none_or(|since| v.modified < since));
    videos.sort_by(|a, b| (a.modified, &a.path).cmp(&(b.modified, &b.path)));
    videos
}

fn name(video: &Video) -> &std::ffi::OsStr {
    video.path.file_name().unwrap_or_default()
}

/// Deletes `video` for good, returning whether it went. In a cloud folder
/// its local copy is freed instead, and the file stays.
fn delete(video: &Video, scope: Scope, rule: &str) -> bool {
    if let Scope::Cloud { pc, .. } = scope {
        return match pc.free_up(&video.path) {
            Ok(()) => {
                log::info!(
                    "{rule}: freed the local copy of {:?} ({:.2} GB)",
                    name(video),
                    video.size as f64 / GIB as f64
                );
                true
            }
            Err(e) => {
                log::warn!(
                    "{rule}: could not free the local copy of {:?}: {e}",
                    name(video)
                );
                false
            }
        };
    }
    let gone = match scope {
        Scope::Folder => fs::remove_file(&video.path).map_err(|e| e.to_string()),
        // Only ever a plain file: never a folder or a link.
        Scope::Library(_) | Scope::Cloud { .. } => {
            let removed = library::delete_permanently(std::slice::from_ref(&video.path));
            match removed.failed.into_iter().next() {
                Some((_, why)) => Err(why),
                None if removed.gone.is_empty() => Err("it is in use".into()),
                None => Ok(()),
            }
        }
    };
    match gone {
        Ok(()) => {
            log::info!(
                "{rule}: deleted {:?} ({:.2} GB)",
                name(video),
                video.size as f64 / GIB as f64
            );
            true
        }
        // In use: a later run will catch it.
        Err(e) => {
            log::warn!("{rule}: could not delete {:?}: {e}", name(video));
            false
        }
    }
}

/// Deletes the oldest videos until those in `scope` fit in `cap_bytes`.
/// Videos modified at or after `keep_since` belong to the recording in
/// progress: they are never deleted or counted.
pub fn enforce_size_cap(
    folder: &Path,
    scope: Scope,
    cap_bytes: u64,
    keep_since: Option<SystemTime>,
) {
    let videos = videos(folder, scope, keep_since);
    let mut total: u64 = videos.iter().map(|v| v.size).sum();
    for video in videos {
        if total <= cap_bytes {
            break;
        }
        if delete(&video, scope, "size cap") {
            total -= video.size;
        }
    }
}

/// True for a recording named after its match, which is how today's app
/// leaves every match it recorded. Test recordings and other videos keep
/// ShadowPlay's own name.
fn is_match_recording(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

/// The automatic free-space reserve: enough for a recording as large as the
/// largest one there is, with a margin. In one folder that is the largest
/// match recording; in the library it is the largest recording or clip a
/// rule may delete, of any game.
pub fn automatic_reserve(folder: &Path, scope: Scope) -> u64 {
    let largest = match scope {
        Scope::Folder => videos(folder, scope, None)
            .iter()
            .filter(|v| is_match_recording(&v.path))
            .map(|v| v.size)
            .max(),
        // An online-only recording is as large as the next one will be.
        Scope::Library(items) | Scope::Cloud { items, .. } => items
            .iter()
            .filter(|item| deletable(item))
            .map(|item| item.size)
            .max(),
    };
    largest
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
    if free >= reserve || scope.is_left_alone() {
        return ReserveOutcome::Kept;
    }
    let needed = reserve - free;
    let videos = videos(folder, scope, keep_since);
    if videos.iter().map(|v| v.size).sum::<u64>() < needed {
        return ReserveOutcome::Short;
    }
    let mut freed = 0;
    for video in videos {
        if freed >= needed {
            break;
        }
        if delete(&video, scope, "free-space reserve") {
            freed += video.size;
        }
    }
    // A video that could not be deleted is retried at the next check.
    ReserveOutcome::Kept
}

/// Marks the match recordings today's app left in `folder`, the one folder
/// it recorded in, as recordings the app made, and returns how many there
/// were. They are the videos named only with a match id, directly in the
/// folder. Without this no rule of the library would ever delete them,
/// where today's rule deleted every video in that folder.
///
/// Call it once, when that folder becomes a game's folder of the library
/// (`Settings::take_library_root`).
pub fn adopt_todays_recordings(folder: &Path, index: &mut Index) -> usize {
    let recordings: Vec<_> = videos_in(folder)
        .into_iter()
        .filter(|video| is_match_recording(&video.path))
        .collect();
    for recording in &recordings {
        index.made(&recording.path, Kind::Recording);
    }
    recordings.len()
}

/// How much the library holds, for the settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    /// Every item of the library, in bytes.
    pub library: u64,
    /// The kept items among them.
    pub kept: u64,
    /// What a retention rule counts and may delete ([`deletable`]): in a
    /// cloud folder, only the local copies.
    pub counted: u64,
    /// The items whose content is only in the cloud. They are part of
    /// `library` and use no space on the disk.
    pub online_only: u64,
}

impl Usage {
    pub fn of(items: &[Item]) -> Self {
        let sum = |which: fn(&Item) -> bool| -> u64 {
            items
                .iter()
                .filter(|item| which(item))
                .map(|item| item.size)
                .sum()
        };
        Self {
            library: sum(|_| true),
            kept: sum(|item| item.kept),
            counted: sum(counted),
            online_only: sum(Item::is_online_only),
        }
    }
}

/// The library's size and how much of it is kept, in words.
pub fn usage_text(usage: &Usage) -> String {
    let size = library::size_text;
    let mut text = if usage.library == 0 {
        return "The library is empty.".into();
    } else if usage.kept == 0 {
        format!(
            "The library uses {}. Nothing in it is kept.",
            size(usage.library)
        )
    } else {
        format!(
            "The library uses {}. {} of that is kept.",
            size(usage.library),
            size(usage.kept)
        )
    };
    if usage.online_only > 0 {
        text.push_str(&format!(
            " {} of it is online only.",
            size(usage.online_only)
        ));
    }
    text
}

/// Where a retention rule's limit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit<'a> {
    /// The size cap, in bytes.
    SizeCap(u64),
    /// Fill the disk. `disk` is the disk's name with its free-space
    /// reserve in whole GB, once the disk has been read.
    FillDisk { disk: Option<(&'a str, u32)> },
}

/// What every limit's sentence calls the items a rule counts.
const WHAT: &str = "what the app recorded and you have not kept";

/// What a retention rule counts of the library and where its limit is, in
/// words: how the user knows when deletion will start.
pub fn limit_text(usage: &Usage, limit: Limit) -> String {
    limit_text_in(usage, limit, None)
}

/// [`limit_text`] for a recordings folder in `provider`'s folder, where a
/// rule frees local copies or does nothing.
pub fn limit_text_in(usage: &Usage, limit: Limit, provider: Option<Provider>) -> String {
    let counted = library::size_text(usage.counted);
    let Some(provider) = provider else {
        return plain_limit_text(&counted, usage, limit);
    };
    let cloud = provider.name();
    if let Some(why) = does_nothing_text(provider) {
        return why;
    }
    match limit {
        Limit::SizeCap(cap) => {
            let cap_text = library::size_text(cap);
            if usage.counted > cap {
                format!(
                    "The size cap counts {counted}: the local copies of {WHAT}. That is over \
                     {cap_text}, so the oldest are freed after the next game closes. They stay \
                     in {cloud}."
                )
            } else {
                format!(
                    "The size cap counts {counted}: the local copies of {WHAT}. Past {cap_text} \
                     it frees the oldest, which stay in {cloud}."
                )
            }
        }
        Limit::FillDisk { disk } => format!(
            "Fill the disk may free {counted}: the local copies of {WHAT}. It frees the oldest \
             {}. They stay in {cloud}.",
            when_text(disk)
        ),
    }
}

/// Why no retention rule runs in `provider`'s folder, for a provider that
/// frees nothing. `None` for one where a rule frees local copies.
pub fn does_nothing_text(provider: Provider) -> Option<String> {
    (!provider.frees_space()).then(|| {
        format!(
            "The retention rule does nothing in a {} folder, because deleting a file there \
             deletes it from the cloud.",
            provider.name()
        )
    })
}

/// When fill the disk acts, in words.
fn when_text(disk: Option<(&str, u32)>) -> String {
    match disk {
        Some((disk, reserve_gb)) => format!("when {disk} has under {reserve_gb} GB free"),
        None => "when the disk runs short of its free-space reserve".into(),
    }
}

fn plain_limit_text(counted: &str, usage: &Usage, limit: Limit) -> String {
    match limit {
        Limit::SizeCap(cap) => {
            let cap_text = library::size_text(cap);
            if usage.counted > cap {
                format!(
                    "The size cap counts {counted}: {WHAT}. That is over {cap_text}, so the \
                     oldest are deleted after the next game closes."
                )
            } else {
                format!(
                    "The size cap counts {counted}: {WHAT}. Past {cap_text} it deletes the oldest."
                )
            }
        }
        Limit::FillDisk { disk } => {
            let when = when_text(disk);
            format!("Fill the disk may delete {counted}: {WHAT}. It deletes the oldest {when}.")
        }
    }
}

/// Under this much free space on the recordings folder's disk the user is
/// warned.
pub const LOW_DISK: u64 = 10 * GIB;
/// The least time between two warnings about a nearly full disk.
pub const LOW_DISK_WARNING_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// When the warning about a nearly full disk is due.
#[derive(Debug, Default)]
pub struct LowDisk {
    /// When the last warning was given, on the engine's clock.
    warned: Option<Duration>,
}

impl LowDisk {
    /// True when a warning is to be given now: the disk has under
    /// [`LOW_DISK`] free and none was given in the last
    /// [`LOW_DISK_WARNING_EVERY`].
    pub fn due(&mut self, free: u64, now: Duration) -> bool {
        if free >= LOW_DISK {
            return false;
        }
        if self
            .warned
            .is_some_and(|at| now.saturating_sub(at) < LOW_DISK_WARNING_EVERY)
        {
            return false;
        }
        self.warned = Some(now);
        true
    }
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

    /// Writes a video in a folder under `root`, making the folder.
    fn video_in(root: &Path, folder: &str, name: &str, mib: u64, age_hours: u64) -> PathBuf {
        let folder = root.join(folder);
        fs::create_dir_all(&folder).unwrap();
        video(&folder, name, mib, age_hours)
    }

    /// The library under `root` as its index lists it.
    fn listed(root: &Path, index: &mut Index) -> Vec<Item> {
        index.list(root, library::scan(root).unwrap())
    }

    /// A library with two games' folders. Its recordings, all made by the
    /// app and oldest first: Deadlock's, Hollow Mole's, Deadlock's.
    fn library() -> (tempfile::TempDir, Index, [PathBuf; 3]) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let recordings = [
            video_in(root, "Deadlock", "Deadlock 2026-12-07 20-00-00.mp4", 2, 5),
            video_in(
                root,
                "Hollow Mole",
                "Hollow Mole 2026-12-08 19-03-00.mp4",
                4,
                4,
            ),
            video_in(
                root,
                "Deadlock",
                "Deadlock 2026-12-09 20-00-00 match 81038410.mp4",
                2,
                3,
            ),
        ];
        let mut index = Index::in_memory();
        for recording in &recordings {
            index.made(recording, Kind::Recording);
        }
        (dir, index, recordings)
    }

    #[test]
    fn the_size_cap_runs_over_every_games_folder() {
        let (dir, mut index, [oldest, mole, newest]) = library();
        let items = listed(dir.path(), &mut index);

        enforce_size_cap(dir.path(), Scope::Library(&items), 3 * MIB, None);

        assert!(!oldest.exists());
        assert!(!mole.exists(), "another game's, and the next oldest");
        assert!(newest.exists());
    }

    #[test]
    fn a_rule_deletes_and_counts_only_recordings_and_clips_the_app_made() {
        let (dir, mut index, [oldest, mole, newest]) = library();
        let root = dir.path();
        let clip = video_in(
            root,
            "Deadlock",
            "Deadlock 2026-12-06 20-00-00 clip.mp4",
            1,
            6,
        );
        index.made(&clip, Kind::Clip);
        // All older and larger than any recording. First what the app made
        // and no rule may delete: an export, a shared copy, a kept
        // recording.
        let export = video_in(
            root,
            "Deadlock",
            "Deadlock 2026-12-01 20-00-00 (edited).mp4",
            50,
            90,
        );
        index.made(&export, Kind::Export);
        let shared = video_in(
            root,
            "Shared",
            "Deadlock 2026-12-01 20-00-00 (0.05-0.20).mp4",
            50,
            90,
        );
        index.made(&shared, Kind::Recording);
        let kept = video_in(root, "Deadlock", "Deadlock 2026-12-02 20-00-00.mp4", 50, 90);
        index.made(&kept, Kind::Recording);
        index.keep(&kept, true).unwrap();
        // Then what the app did not make, whatever its name: the user's own
        // videos, a recording of today's app, another program's file named
        // like a recording, and the recording being written.
        let others = [
            video(root, "wedding.mp4", 50, 90),
            video_in(root, "Deadlock", "the pentakill.mp4", 50, 90),
            video_in(root, "Deadlock", "81038409.mp4", 50, 90),
            video_in(
                root,
                "Hollow Mole",
                "Hollow Mole 2026-11-01 19-03-00.mp4",
                50,
                90,
            ),
            video(root, "recording-1796756580.mp4", 50, 90),
        ];
        // A kept item the app did not make stays too.
        index.keep(&others[1], true).unwrap();
        let items = listed(root, &mut index);
        let scope = Scope::Library(&items);

        // 9 MiB count: nothing is over a cap of 9, however much is kept.
        enforce_size_cap(root, scope, 9 * MIB, None);
        assert!(clip.exists() && oldest.exists());
        // The largest a rule may delete is Hollow Mole's 4 MiB.
        assert_eq!(automatic_reserve(root, scope), 6 * MIB);
        assert_eq!(
            keep_reserve(root, scope, 0, 10 * MIB, None),
            ReserveOutcome::Short,
            "only 9 MiB could be freed"
        );
        assert!(clip.exists() && oldest.exists());

        enforce_size_cap(root, scope, 0, None);

        for gone in [clip, oldest, mole, newest] {
            assert!(!gone.exists(), "{gone:?}");
        }
        for stays in others.iter().chain([&export, &shared, &kept]) {
            assert!(stays.exists(), "{stays:?}");
        }
    }

    #[test]
    fn taking_the_kept_mark_off_lets_a_rule_delete_the_item_again() {
        let (dir, mut index, [oldest, _, _]) = library();
        index.keep(&oldest, true).unwrap();
        let items = listed(dir.path(), &mut index);
        enforce_size_cap(dir.path(), Scope::Library(&items), 0, None);
        assert!(oldest.exists());

        index.keep(&oldest, false).unwrap();
        let items = listed(dir.path(), &mut index);
        enforce_size_cap(dir.path(), Scope::Library(&items), 0, None);
        assert!(!oldest.exists());
    }

    #[test]
    fn a_lost_index_makes_a_rule_delete_nothing() {
        let (dir, _, recordings) = library();
        let items = listed(dir.path(), &mut Index::in_memory());

        enforce_size_cap(dir.path(), Scope::Library(&items), 0, None);
        assert_eq!(
            keep_reserve(dir.path(), Scope::Library(&items), 0, MIB, None),
            ReserveOutcome::Short
        );

        assert!(recordings.iter().all(|recording| recording.exists()));
        assert_eq!(
            automatic_reserve(dir.path(), Scope::Library(&items)),
            STARTING_RESERVE
        );
    }

    #[test]
    fn the_reserve_is_kept_by_deleting_the_oldest_recording_of_any_game() {
        let (dir, mut index, [oldest, mole, newest]) = library();
        let items = listed(dir.path(), &mut index);
        let since = SystemTime::now() - Duration::from_secs(3 * 3600 + 60);

        // The newest belongs to the recording in progress.
        assert_eq!(
            keep_reserve(dir.path(), Scope::Library(&items), 0, 5 * MIB, Some(since)),
            ReserveOutcome::Kept
        );

        assert!(!oldest.exists());
        assert!(!mole.exists());
        assert!(newest.exists());
    }

    #[test]
    fn the_size_cap_never_deletes_or_counts_the_recording_in_progress() {
        let (dir, mut index, [oldest, mole, newest]) = library();
        let items = listed(dir.path(), &mut index);
        let since = SystemTime::now() - Duration::from_secs(3 * 3600 + 60);

        // 6 MiB without the newest: a cap of 6 deletes nothing.
        enforce_size_cap(dir.path(), Scope::Library(&items), 6 * MIB, Some(since));
        assert!(oldest.exists());
        enforce_size_cap(dir.path(), Scope::Library(&items), 0, Some(since));

        assert!(!oldest.exists() && !mole.exists());
        assert!(newest.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_rule_never_deletes_through_a_link() {
        let (dir, mut index, [oldest, _, _]) = library();
        let items = listed(dir.path(), &mut index);
        // The item's file was replaced by a link to a file elsewhere.
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = video(elsewhere.path(), "theirs.mp4", 2, 3);
        fs::remove_file(&oldest).unwrap();
        std::os::unix::fs::symlink(&outside, &oldest).unwrap();

        enforce_size_cap(dir.path(), Scope::Library(&items), 0, None);

        assert!(outside.exists());
        assert!(oldest.symlink_metadata().is_ok(), "the link is left alone");
    }

    #[test]
    fn the_match_recordings_of_todays_app_are_adopted_and_nothing_else_in_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old = video_in(root, "Deadlock", "81038409.mp4", 2, 5);
        let new = video_in(root, "Deadlock", "81038410.mp4", 2, 4);
        let stays = [
            video_in(root, "Deadlock", "the pentakill.mp4", 2, 9),
            video_in(root, "Deadlock", "DefaultShadowPlay.mp4", 2, 9),
            video_in(root, "Deadlock/old", "81038000.mp4", 2, 9),
            video(root, "2023.mp4", 2, 9),
        ];
        let mut index = Index::in_memory();

        assert_eq!(
            adopt_todays_recordings(&root.join("Deadlock"), &mut index),
            2
        );
        let items = listed(root, &mut index);
        enforce_size_cap(root, Scope::Library(&items), 2 * MIB, None);

        assert!(!old.exists());
        assert!(new.exists());
        assert!(stays.iter().all(|file| file.exists()));
        assert_eq!(
            adopt_todays_recordings(&root.join("missing"), &mut index),
            0
        );
    }

    #[test]
    fn usage_is_the_librarys_size_what_is_kept_and_what_a_rule_counts() {
        let (dir, mut index, [oldest, _, _]) = library();
        let root = dir.path();
        index.keep(&oldest, true).unwrap();
        let own = video(root, "wedding.mp4", 10, 90);
        index.keep(&own, true).unwrap();
        video_in(root, "Deadlock", "the pentakill.mp4", 1, 90);
        let items = listed(root, &mut index);

        assert_eq!(
            Usage::of(&items),
            Usage {
                library: 19 * MIB,
                kept: 12 * MIB,
                counted: 6 * MIB,
                online_only: 0,
            }
        );
        assert_eq!(Usage::of(&[]), Usage::default());
    }

    #[test]
    fn the_usage_and_the_limit_are_said_in_words() {
        let usage = Usage {
            library: 212 * GIB,
            kept: 40 * GIB,
            counted: 150 * GIB,
            online_only: 0,
        };
        let nothing_kept = Usage { kept: 0, ..usage };

        assert_eq!(
            usage_text(&usage),
            "The library uses 212 GB. 40.0 GB of that is kept."
        );
        assert_eq!(
            usage_text(&nothing_kept),
            "The library uses 212 GB. Nothing in it is kept."
        );
        assert_eq!(usage_text(&Usage::default()), "The library is empty.");

        assert_eq!(
            limit_text(&usage, Limit::SizeCap(200 * GIB)),
            "The size cap counts 150 GB: what the app recorded and you have not kept. Past \
             200 GB it deletes the oldest."
        );
        assert_eq!(
            limit_text(&usage, Limit::SizeCap(100 * GIB)),
            "The size cap counts 150 GB: what the app recorded and you have not kept. That is \
             over 100 GB, so the oldest are deleted after the next game closes."
        );
        assert_eq!(
            limit_text(
                &usage,
                Limit::FillDisk {
                    disk: Some(("D:", 45))
                }
            ),
            "Fill the disk may delete 150 GB: what the app recorded and you have not kept. It \
             deletes the oldest when D: has under 45 GB free."
        );
        assert_eq!(
            limit_text(&usage, Limit::FillDisk { disk: None }),
            "Fill the disk may delete 150 GB: what the app recorded and you have not kept. It \
             deletes the oldest when the disk runs short of its free-space reserve."
        );
    }

    #[test]
    fn a_nearly_full_disk_is_warned_about_at_most_every_six_hours() {
        const HOUR: Duration = Duration::from_secs(3600);
        // (hours since start, free GB, warned)
        let table = [
            (0, 50, false),
            (1, 10, false),
            (2, 9, true),
            (3, 2, false),
            (7, 9, false),
            (8, 9, true),
            // Free again, then low again inside the six hours.
            (9, 80, false),
            (10, 1, false),
            (14, 1, true),
        ];
        let mut low = LowDisk::default();
        for (hours, free_gb, warned) in table {
            assert_eq!(
                low.due(free_gb * GIB, HOUR * hours),
                warned,
                "{free_gb} GB free after {hours} hours"
            );
        }
        // Just under the line counts as low.
        assert!(LowDisk::default().due(LOW_DISK - 1, Duration::ZERO));
    }

    #[test]
    fn deletes_the_oldest_videos_first_and_leaves_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let old = video(dir.path(), "old.mp4", 1, 3);
        let mid = video(dir.path(), "mid.mkv", 1, 2);
        let new = video(dir.path(), "new.mp4", 1, 1);
        fs::write(dir.path().join("notes.txt"), vec![b'y'; MIB as usize]).unwrap();

        enforce_size_cap(dir.path(), Scope::Folder, 2 * MIB, None);
        assert!(!old.exists());
        assert!(mid.exists());
        assert!(new.exists());
        assert!(dir.path().join("notes.txt").exists());
    }

    #[test]
    fn does_nothing_under_the_cap_or_without_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.mp4"), b"x").unwrap();
        enforce_size_cap(dir.path(), Scope::Folder, gib_to_bytes(1.0), None);
        assert!(dir.path().join("a.mp4").exists());
        enforce_size_cap(&dir.path().join("missing"), Scope::Folder, 0, None);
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

    // Cloud folders (#47).

    use crate::cloud::testing::FakePc;
    use crate::cloud::{self, Presence, Provider};
    use crate::test_log;

    /// The library of [`library`] in OneDrive's folder, every file here.
    fn onedrive_library() -> (tempfile::TempDir, Index, [PathBuf; 3], FakePc) {
        let (dir, index, recordings) = library();
        let pc = FakePc::with_onedrive(dir.path());
        (dir, index, recordings, pc)
    }

    /// The library under `root` as its index lists it and `pc` says where
    /// each file's content is.
    fn marked(root: &Path, index: &mut Index, pc: &FakePc) -> Vec<Item> {
        let mut items = listed(root, index);
        cloud::mark(pc, root, &mut items);
        items
    }

    fn in_cloud<'a>(items: &'a [Item], provider: Provider, pc: &'a FakePc) -> Scope<'a> {
        Scope::Cloud {
            items,
            provider,
            pc,
        }
    }

    #[test]
    fn in_onedrive_the_size_cap_frees_the_oldest_local_copies_and_deletes_nothing() {
        let (dir, mut index, [oldest, mole, newest], pc) = onedrive_library();
        let items = marked(dir.path(), &mut index, &pc);
        test_log::start();

        let scope = in_cloud(&items, Provider::OneDrive, &pc);
        enforce_size_cap(dir.path(), scope, 3 * MIB, None);

        assert_eq!(pc.freed(), [oldest.clone(), mole.clone()]);
        assert!(oldest.exists() && mole.exists() && newest.exists());
        assert_eq!(
            test_log::lines(log::Level::Info)[0],
            "size cap: freed the local copy of \"Deadlock 2026-12-07 20-00-00.mp4\" (0.00 GB)"
        );
    }

    #[test]
    fn dropbox_frees_local_copies_as_onedrive_does() {
        let (dir, mut index, [oldest, _, _], pc) = onedrive_library();
        let items = listed(dir.path(), &mut index);

        let scope = in_cloud(&items, Provider::Dropbox, &pc);
        enforce_size_cap(dir.path(), scope, 6 * MIB, None);

        assert_eq!(pc.freed(), [oldest.clone()]);
        assert!(oldest.exists());
    }

    #[test]
    fn a_rule_in_a_cloud_folder_counts_only_local_copies() {
        let (dir, mut index, [oldest, mole, newest], pc) = onedrive_library();
        pc.set_presence(&oldest, Presence::OnlineOnly);
        // Asked to be freed and not uploaded yet: it is on its way out.
        pc.set_presence(&mole, Presence::Leaving);
        let items = marked(dir.path(), &mut index, &pc);
        let scope = in_cloud(&items, Provider::OneDrive, &pc);

        // Only the newest, 2 MiB, is a local copy.
        enforce_size_cap(dir.path(), scope, 2 * MIB, None);
        assert_eq!(pc.freed(), [] as [PathBuf; 0]);
        assert_eq!(
            keep_reserve(dir.path(), scope, 0, 3 * MIB, None),
            ReserveOutcome::Short,
            "only 2 MiB could be freed"
        );
        assert_eq!(Usage::of(&items).counted, 2 * MIB);
        assert_eq!(Usage::of(&items).online_only, 2 * MIB);
        assert_eq!(Usage::of(&items).library, 8 * MIB);

        enforce_size_cap(dir.path(), scope, MIB, None);
        assert_eq!(pc.freed(), [newest]);
    }

    #[test]
    fn in_onedrive_the_reserve_is_kept_by_freeing_the_oldest_local_copies() {
        let (dir, mut index, [oldest, mole, _], pc) = onedrive_library();
        let items = marked(dir.path(), &mut index, &pc);
        let scope = in_cloud(&items, Provider::OneDrive, &pc);

        let outcome = keep_reserve(dir.path(), scope, 0, 3 * MIB, None);

        assert_eq!(outcome, ReserveOutcome::Kept);
        assert_eq!(pc.freed(), [oldest, mole]);
        // The files are as large as they were once they are online only,
        // and so is the next recording.
        let items = marked(dir.path(), &mut index, &pc);
        let scope = in_cloud(&items, Provider::OneDrive, &pc);
        assert_eq!(automatic_reserve(dir.path(), scope), 6 * MIB);
    }

    #[test]
    fn a_file_the_provider_will_not_free_is_passed_over() {
        let (dir, mut index, [oldest, mole, _], pc) = onedrive_library();
        pc.refuse(&oldest);
        let items = marked(dir.path(), &mut index, &pc);
        test_log::start();

        let scope = in_cloud(&items, Provider::OneDrive, &pc);
        enforce_size_cap(dir.path(), scope, 6 * MIB, None);

        assert_eq!(pc.freed(), [mole]);
        assert_eq!(test_log::lines(log::Level::Warn).len(), 1);
    }

    #[test]
    fn in_google_drive_a_rule_does_nothing() {
        let (dir, mut index, recordings, pc) = onedrive_library();
        let items = listed(dir.path(), &mut index);
        let scope = in_cloud(&items, Provider::GoogleDrive, &pc);

        enforce_size_cap(dir.path(), scope, 0, None);
        let outcome = keep_reserve(dir.path(), scope, 0, 3 * MIB, None);

        assert_eq!(outcome, ReserveOutcome::Kept, "nothing to warn about");
        assert_eq!(pc.freed(), [] as [PathBuf; 0]);
        assert!(recordings.iter().all(|recording| recording.exists()));
    }

    #[test]
    fn the_limit_in_a_cloud_folder_is_said_in_words() {
        let usage = Usage {
            library: 212 * GIB,
            kept: 0,
            counted: 150 * GIB,
            online_only: 50 * GIB,
        };
        let size_cap = Limit::SizeCap(200 * GIB);

        assert_eq!(
            usage_text(&usage),
            "The library uses 212 GB. Nothing in it is kept. 50.0 GB of it is online only."
        );
        assert_eq!(
            limit_text_in(&usage, size_cap, None),
            limit_text(&usage, size_cap)
        );
        assert_eq!(
            limit_text_in(&usage, size_cap, Some(Provider::OneDrive)),
            "The size cap counts 150 GB: the local copies of what the app recorded and you \
             have not kept. Past 200 GB it frees the oldest, which stay in OneDrive."
        );
        assert_eq!(
            limit_text_in(&usage, Limit::SizeCap(100 * GIB), Some(Provider::Dropbox)),
            "The size cap counts 150 GB: the local copies of what the app recorded and you \
             have not kept. That is over 100 GB, so the oldest are freed after the next game \
             closes. They stay in Dropbox."
        );
        assert_eq!(
            limit_text_in(
                &usage,
                Limit::FillDisk {
                    disk: Some(("D:", 45))
                },
                Some(Provider::OneDrive)
            ),
            "Fill the disk may free 150 GB: the local copies of what the app recorded and you \
             have not kept. It frees the oldest when D: has under 45 GB free. They stay in \
             OneDrive."
        );
        assert_eq!(
            limit_text_in(&usage, size_cap, Some(Provider::GoogleDrive)),
            "The retention rule does nothing in a Google Drive folder, because deleting a \
             file there deletes it from the cloud."
        );
    }
}
