//! Instant replay kept on disk: the rules around the ring file of
//! `replay_ring`. All pure but [`ThisPc`], which asks the real PC.
//!
//! Rules it holds:
//! - Instant replay is kept in memory or on disk ([`KeptIn`]); on disk
//!   unless changed.
//! - On disk it is one ring file of [`ring_size`]: the most the encoder
//!   can produce in the kept time, a quarter more, and 64 MB. The disk
//!   must have that and [`ROOM_BESIDE_THE_RING`] free.
//! - The ring is never in the recordings folder and never in a cloud
//!   folder. It lives in the app's local data folder or, on any other
//!   built-in disk, in a hidden folder of the account's own
//!   ([`ring_folders`]). Of the places that will do, one on an SSD is
//!   taken first ([`choose`]).
//! - While a game is in front the app notes which and when in a small
//!   journal ([`Journal`]). A ring left by a crash becomes a clip only if
//!   a game was in front within the ring's kept length before the ring
//!   was last written ([`recovers`]).
//! - A ring nobody uses any more is removed with its key
//!   ([`remove_ring`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::cloud;
use crate::instant_replay::worst_case;
use crate::platform;
use crate::replay_ring::key_file;

const MIB: u64 = 1024 * 1024;
/// Room in the ring on top of the worst case and its quarter.
const RING_ON_TOP: u64 = 64 * MIB;
/// What the ring's disk must have free besides the ring.
pub const ROOM_BESIDE_THE_RING: u64 = 1024 * MIB;
/// A ring file's extension.
pub const RING_EXTENSION: &str = "ring";
/// The folder rings are kept in, inside the app's local data folder.
pub const RING_FOLDER: &str = "replay";
/// The hidden folder rings are kept in on a disk without the app's data
/// folder, at the disk's root. Each account has its own folder in it.
pub const RING_FOLDER_ELSEWHERE: &str = ".recorder-app-replay";
/// How often the journal is written while a game is in front, in seconds.
pub const JOURNAL_EVERY: u64 = 5;

/// Where instant replay is kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptIn {
    /// In a ring file, encrypted.
    #[default]
    Disk,
    Memory,
}

impl KeptIn {
    pub const ALL: [KeptIn; 2] = [KeptIn::Disk, KeptIn::Memory];

    pub fn label(self) -> &'static str {
        match self {
            KeptIn::Disk => "On disk",
            KeptIn::Memory => "In memory",
        }
    }
}

/// The size of the ring file that keeps `seconds` at up to `kbps`, in
/// bytes.
pub fn ring_size(kbps: u32, seconds: u32) -> u64 {
    let worst = worst_case(kbps, seconds);
    worst + worst / 4 + RING_ON_TOP
}

/// A folder a ring could be kept in, and what the PC says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub folder: PathBuf,
    /// Free bytes on its disk; `None` when they cannot be read, which is
    /// taken as room: making the ring file shows whether there is.
    pub free: Option<u64>,
    /// Whether its disk is an SSD; `None` when the disk does not say.
    pub ssd: Option<bool>,
    /// It is in a folder a cloud provider syncs.
    pub in_cloud: bool,
    /// It is in the recordings folder.
    pub in_recordings: bool,
}

/// The place for a ring of `size` bytes among `places`, which are in the
/// order they are liked: the first on an SSD that will do, or else the
/// first that will do. `None` when none will.
pub fn choose(places: &[Place], size: u64) -> Option<&Place> {
    let will_do = |place: &&Place| {
        !place.in_cloud
            && !place.in_recordings
            && place
                .free
                .is_none_or(|free| free >= size + ROOM_BESIDE_THE_RING)
    };
    places
        .iter()
        .filter(will_do)
        .find(|place| place.ssd == Some(true))
        .or_else(|| places.iter().find(will_do))
}

/// The folders a ring may be kept in, liked first: the app's local data
/// folder, then a hidden folder of `account`'s own at the root of each
/// other built-in disk.
pub fn ring_folders(local_data: &Path, drives: &[PathBuf], account: &str) -> Vec<PathBuf> {
    let on_the_same_disk = |root: &PathBuf| lowered(local_data).starts_with(&lowered(root));
    let account = match account.trim() {
        "" => "account",
        account => account,
    };
    std::iter::once(local_data.join(RING_FOLDER))
        .chain(
            drives
                .iter()
                .filter(|root| !on_the_same_disk(root))
                .map(|root| root.join(RING_FOLDER_ELSEWHERE).join(account)),
        )
        .collect()
}

/// A path's parts for comparing: Windows's file names ignore case.
fn lowered(path: &Path) -> Vec<String> {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// Whether `folder` is `root` or inside it.
pub fn is_inside(folder: &Path, root: &Path) -> bool {
    !root.as_os_str().is_empty() && lowered(folder).starts_with(&lowered(root))
}

/// A name for a new ring file in `folder` that no file has.
pub fn new_ring(folder: &Path, now: u64) -> PathBuf {
    (0..)
        .map(|n| folder.join(format!("replay-{now}-{n}.{RING_EXTENSION}")))
        .find(|file| !file.exists() && !key_file(file).exists())
        .expect("some name is free")
}

/// The ring files in `folders`, oldest name first.
pub fn rings_in(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut rings: Vec<PathBuf> = folders
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|file| file.extension().is_some_and(|ext| ext == RING_EXTENSION))
        .collect();
    rings.sort();
    rings
}

/// Removes a ring and its key. A file that is not there is no failure.
pub fn remove_ring(ring: &Path) {
    for file in [ring.to_path_buf(), key_file(ring)] {
        if let Err(e) = fs::remove_file(&file)
            && e.kind() != io::ErrorKind::NotFound
        {
            // Only the name: the path holds the account's name.
            log::warn!(
                "could not remove {}: {e}",
                file.file_name().unwrap_or_default().to_string_lossy()
            );
        }
    }
}

/// Removes the keys in `folders` whose ring is gone.
pub fn remove_stray_keys(folders: &[PathBuf]) {
    folders
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|file| file.extension().is_some_and(|ext| ext == "key"))
        .filter(|key| !key.with_extension(RING_EXTENSION).exists())
        .for_each(|key| {
            let _ = fs::remove_file(key);
        });
}

/// Which game was in front, and when: what the app notes beside its rings
/// so that a ring left by a crash can be judged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub game: String,
    /// When it was last seen in front, in seconds since 1970.
    pub at: u64,
}

impl Journal {
    /// What the file at `path` holds. `None` when it is missing or cannot
    /// be read.
    pub fn read(path: &Path) -> Option<Self> {
        serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(path, serde_json::to_string(self).map_err(io::Error::other)?)
    }
}

/// The game whose folder a clip recovered from a ring goes to, if the
/// ring is to be recovered at all: a game was in front within `seconds`
/// before the ring was last written, at `stopped_at` (seconds since 1970).
pub fn recovers(journal: Option<&Journal>, stopped_at: u64, seconds: u32) -> Option<&str> {
    let journal = journal?;
    // A game seen in front after the ring stopped was in front when it
    // did, as far as anyone can tell: the journal is written every few
    // seconds, the ring more often.
    let within = stopped_at.saturating_sub(journal.at) <= u64::from(seconds);
    (within && !journal.game.is_empty()).then_some(journal.game.as_str())
}

/// What the app asks the PC about places for a ring.
pub trait RingPc: Send {
    /// The places a ring could be kept, liked first, with `recordings`
    /// the recordings folder.
    fn places(&self, recordings: &Path) -> Vec<Place>;
    /// Makes `folder` ready to hold a ring: it exists and, outside the
    /// app's own data folder, is hidden.
    fn prepare(&self, folder: &Path) -> io::Result<()>;
    /// The folders rings may have been left in.
    fn folders(&self) -> Vec<PathBuf>;
}

/// The real PC.
pub struct ThisPc {
    /// The app's local data folder.
    pub local_data: PathBuf,
    pub cloud: Arc<dyn cloud::Pc>,
}

impl ThisPc {
    fn account(&self) -> String {
        self.cloud.variable("USERNAME").unwrap_or_default()
    }

    fn drives(&self) -> Vec<PathBuf> {
        self.cloud
            .fixed_drives()
            .into_iter()
            // Google Drive shows as a built-in disk.
            .filter(|drive| !drive.label.trim().eq_ignore_ascii_case("Google Drive"))
            .map(|drive| drive.root)
            .collect()
    }
}

impl RingPc for ThisPc {
    fn places(&self, recordings: &Path) -> Vec<Place> {
        let synced = cloud::find(self.cloud.as_ref());
        let drives = self.drives();
        ring_folders(&self.local_data, &drives, &self.account())
            .into_iter()
            .map(|folder| {
                let root = drives.iter().find(|root| is_inside(&folder, root));
                // The folder may not exist yet; its disk does.
                let asked = root.map_or(self.local_data.as_path(), PathBuf::as_path);
                Place {
                    free: platform::disk_space(asked).map(|space| space.free),
                    ssd: root.and_then(|root| platform::is_ssd(root)),
                    in_cloud: cloud::provider_of(&synced, &folder).is_some(),
                    in_recordings: is_inside(&folder, recordings),
                    folder,
                }
            })
            .collect()
    }

    fn prepare(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        if !is_inside(folder, &self.local_data) {
            // `<disk>\.recorder-app-replay`, which holds the account's.
            if let Some(shared) = folder.parent() {
                platform::hide(shared)?;
            }
        }
        Ok(())
    }

    fn folders(&self) -> Vec<PathBuf> {
        ring_folders(&self.local_data, &self.drives(), &self.account())
    }
}

pub mod testing {
    //! A PC for tests: one folder for rings, which always will do, or
    //! none.

    use super::*;

    #[derive(Debug, Clone, Default)]
    pub struct FakeRingPc {
        /// The folder rings go to. `None`: no place will do.
        pub folder: Option<PathBuf>,
    }

    impl RingPc for FakeRingPc {
        fn places(&self, recordings: &Path) -> Vec<Place> {
            self.folder
                .iter()
                .map(|folder| Place {
                    folder: folder.clone(),
                    free: None,
                    ssd: Some(true),
                    in_cloud: false,
                    in_recordings: is_inside(folder, recordings),
                })
                .collect()
        }

        fn prepare(&self, folder: &Path) -> io::Result<()> {
            fs::create_dir_all(folder)
        }

        fn folders(&self) -> Vec<PathBuf> {
            self.folder.iter().cloned().collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;

    fn place(folder: &str) -> Place {
        Place {
            folder: folder.into(),
            free: Some(100 * GIB),
            ssd: Some(true),
            in_cloud: false,
            in_recordings: false,
        }
    }

    #[test]
    fn instant_replay_is_kept_on_disk_until_changed() {
        assert_eq!(KeptIn::default(), KeptIn::Disk);
        assert_eq!(
            serde_json::to_string(&KeptIn::Memory).unwrap(),
            "\"memory\""
        );
    }

    #[test]
    fn the_ring_is_the_worst_case_a_quarter_more_and_64_mb() {
        // 5 minutes at 50 000 kbps and 192 for sound: 1 882.2 million
        // bytes, a quarter more is 2 352.75 million, and 64 MiB.
        assert_eq!(ring_size(50_000, 300), 2_352_750_000 + 64 * MIB);
        // 15 s at 6 000 kbps: 11.61 million bytes.
        assert_eq!(ring_size(6_000, 15), 14_512_500 + 64 * MIB);
    }

    #[test]
    fn the_first_place_on_an_ssd_is_taken() {
        let places = [
            Place {
                ssd: Some(false),
                ..place("C:/data/replay")
            },
            place("D:/.recorder-app-replay/ann"),
            place("E:/.recorder-app-replay/ann"),
        ];

        let chosen = choose(&places, GIB).unwrap();

        assert_eq!(chosen.folder, Path::new("D:/.recorder-app-replay/ann"));
    }

    #[test]
    fn without_an_ssd_the_first_place_that_will_do_is_taken() {
        let places = [
            Place {
                ssd: Some(false),
                ..place("C:/data/replay")
            },
            Place {
                ssd: None,
                ..place("D:/.recorder-app-replay/ann")
            },
        ];

        assert_eq!(
            choose(&places, GIB).unwrap().folder,
            Path::new("C:/data/replay")
        );
    }

    #[test]
    fn a_place_needs_the_ring_and_a_gigabyte_free() {
        let tight = Place {
            free: Some(3 * GIB - 1),
            ..place("C:/data/replay")
        };
        let enough = Place {
            free: Some(3 * GIB),
            ssd: Some(false),
            ..place("D:/.recorder-app-replay/ann")
        };

        let both = [tight.clone(), enough.clone()];

        assert_eq!(choose(&both, 2 * GIB), Some(&enough));
        assert_eq!(choose(&[tight], 2 * GIB), None);
    }

    #[test]
    fn a_ring_is_never_in_a_cloud_folder_or_the_recordings_folder() {
        let in_cloud = Place {
            in_cloud: true,
            ..place("C:/Users/ann/OneDrive/data/replay")
        };
        let in_recordings = Place {
            in_recordings: true,
            ..place("D:/Videos/.recorder-app-replay/ann")
        };

        assert_eq!(choose(&[in_cloud, in_recordings], GIB), None);
    }

    #[test]
    fn a_disk_that_does_not_say_how_much_is_free_is_tried() {
        let unknown = Place {
            free: None,
            ..place("C:/data/replay")
        };

        assert!(choose(&[unknown], 500 * GIB).is_some());
    }

    #[test]
    fn rings_go_to_the_local_data_folder_or_a_hidden_folder_of_the_account_s() {
        let drives = ["C:/".into(), "D:/".into(), "E:/".into()];

        let folders = ring_folders(
            Path::new("c:/Users/ann/AppData/Local/recorder-app"),
            &drives,
            "ann",
        );

        assert_eq!(
            folders,
            [
                PathBuf::from("c:/Users/ann/AppData/Local/recorder-app/replay"),
                PathBuf::from("D:/.recorder-app-replay/ann"),
                PathBuf::from("E:/.recorder-app-replay/ann"),
            ]
        );
    }

    #[test]
    fn a_ring_left_by_a_crash_is_recovered_if_a_game_was_in_front_within_its_length() {
        let journal = Journal {
            game: "Deadlock".into(),
            at: 1_000,
        };

        // The ring stopped 300 s after the game was last in front, and
        // keeps 300 s: some of the game is still in it.
        assert_eq!(recovers(Some(&journal), 1_300, 300), Some("Deadlock"));
        assert_eq!(recovers(Some(&journal), 1_301, 300), None);
        // The journal is written a little after the ring.
        assert_eq!(recovers(Some(&journal), 998, 300), Some("Deadlock"));
        assert_eq!(recovers(None, 1_000, 300), None);
    }

    #[test]
    fn the_journal_is_read_back_as_it_was_written() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("data").join("journal.json");
        let journal = Journal {
            game: "Hollow Mole".into(),
            at: 1_800_000_000,
        };

        journal.write(&path).unwrap();

        assert_eq!(Journal::read(&path), Some(journal));
        assert_eq!(Journal::read(&folder.path().join("none.json")), None);
    }

    #[test]
    fn rings_are_found_by_their_extension_and_removed_with_their_keys() {
        let folder = tempfile::tempdir().unwrap();
        let ring = new_ring(folder.path(), 1_800_000_000);
        fs::write(&ring, b"ring").unwrap();
        fs::write(key_file(&ring), b"key").unwrap();
        fs::write(folder.path().join("notes.txt"), b"other").unwrap();
        let folders = [folder.path().to_path_buf(), folder.path().join("missing")];

        assert_eq!(rings_in(&folders), std::slice::from_ref(&ring));
        // The next ring gets another name.
        assert_ne!(new_ring(folder.path(), 1_800_000_000), ring);

        remove_ring(&ring);

        assert_eq!(rings_in(&folders), [] as [PathBuf; 0]);
        assert!(!key_file(&ring).exists());
        assert!(folder.path().join("notes.txt").exists());
    }

    #[test]
    fn a_key_whose_ring_is_gone_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let ring = folder.path().join("replay-1-0.ring");
        fs::write(&ring, b"ring").unwrap();
        fs::write(key_file(&ring), b"key").unwrap();
        fs::write(folder.path().join("replay-0-0.key"), b"key").unwrap();

        remove_stray_keys(&[folder.path().to_path_buf()]);

        assert!(key_file(&ring).exists());
        assert!(!folder.path().join("replay-0-0.key").exists());
    }
}
