//! The library's index: one SQLite file in the app's data folder.
//!
//! It caches what is slow to read from a file and holds what only the app
//! knows about one. The folder wins every disagreement: a file that is gone
//! is forgotten, and a file whose size or time changed is read again.
//! Deleting the index file loses the cache and the app's own knowledge, and
//! no video.
//!
//! # The table
//!
//! One row per file the index has something to say about, keyed by the
//! file's full path. A file with no row is listed all the same.
//!
//! | Column     | Holds                                                      |
//! | ---------- | ---------------------------------------------------------- |
//! | `path`     | The file's full path.                                      |
//! | `size`     | The file's size in bytes when the row was last written.    |
//! | `modified` | Its modified time then, in milliseconds since 1970.        |
//! | `read`     | 1 once the three columns below were read from that file.   |
//! | `length`   | A video's length in milliseconds.                          |
//! | `width`    | The picture's width in pixels.                             |
//! | `height`   | The picture's height in pixels.                            |
//! | `made_as`  | What the app made the file as: a [`Kind`]'s word, or NULL. |
//! | `kept`     | 1 while the item is kept, see [`Index::keep`].             |
//! | `match_id` | The match the file is a recording of, or NULL.             |
//! | `marks`    | The moments marked in a recording, see [`Index::mark`].    |
//!
//! `size` and `modified` say which file the cached columns describe. When
//! the file on disk differs, `read`, `length`, `width` and `height` are
//! cleared and the rest of the row stays.
//!
//! `match_id` comes from the file's name when the name carries one
//! ([`match_id_in_name`]), and the name wins. It is kept here so that it
//! outlives a new name, and for a recording whose name never got one.
//!
//! A second table, `links`, holds the temporary links (`index/links.rs`).
//!
//! # Adding a column
//!
//! Append one `ALTER TABLE items ADD COLUMN …` to [`MIGRATIONS`]; never
//! edit an entry that has shipped. The index file's `user_version` counts the
//! entries applied, so each runs once on every computer. Then decide which
//! of the two kinds the column is: a cached fact goes next to `length`
//! (cleared in `forget_facts`, written in [`Index::remember`]); something
//! only the app knows goes next to `made_as` and is left alone by both.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OptionalExtension, params};

use super::{Facts, File, Item, Kind, kind_by_name, match_id_in_name, millis, title};

// #58: the temporary links.
mod links;

/// Each entry changes the index once, in order. See the module's doc
/// comment before adding one.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE items (
        path TEXT PRIMARY KEY,
        size INTEGER NOT NULL,
        modified INTEGER NOT NULL,
        read INTEGER NOT NULL DEFAULT 0,
        length INTEGER,
        width INTEGER,
        height INTEGER,
        made_as TEXT
    )",
    // #42: the kept mark.
    "ALTER TABLE items ADD COLUMN kept INTEGER NOT NULL DEFAULT 0",
    // #44: the match id.
    "ALTER TABLE items ADD COLUMN match_id TEXT",
    // #58: the temporary links, a table of their own.
    links::TABLE,
    // The marked moments: a JSON list of seconds, earliest first.
    "ALTER TABLE items ADD COLUMN marks TEXT",
];

pub struct Index {
    db: Connection,
}

/// How a row names its file: the path spelt one way, so that a path put
/// together with `/` and the same path as a scan gives it (with `\\` on
/// Windows) are one row.
fn row_path(path: &Path) -> String {
    let spelt: PathBuf = path.components().collect();
    spelt.to_string_lossy().into_owned()
}

/// What a row holds beside its path.
struct Row {
    size: i64,
    modified: i64,
    facts: Option<Facts>,
    made_as: Option<Kind>,
    kept: bool,
    // Match id search (#44).
    match_id: Option<String>,
}

impl Index {
    /// Opens the index at `file`, making it if it is not there. A file that
    /// cannot be used (damaged, or written by a newer version of the app)
    /// is replaced by an empty index, and if that fails too the index is
    /// kept in memory for this run: the library works either way.
    pub fn open(file: &Path) -> Self {
        if let Some(folder) = file.parent() {
            let _ = fs::create_dir_all(folder);
        }
        let opened = Self::open_at(file).or_else(|e| {
            log::warn!("starting the library's index again: {e}");
            let _ = fs::remove_file(file);
            Self::open_at(file)
        });
        opened.unwrap_or_else(|e| {
            log::warn!("the library's index is kept in memory only: {e}");
            Self::in_memory()
        })
    }

    /// An index that is gone when it is dropped.
    pub fn in_memory() -> Self {
        let db = Connection::open_in_memory().expect("SQLite can open an index in memory");
        Self::migrated(db).expect("the migrations run on an empty index")
    }

    fn open_at(file: &Path) -> rusqlite::Result<Self> {
        Self::migrated(Connection::open(file)?)
    }

    fn migrated(mut db: Connection) -> rusqlite::Result<Self> {
        let applied: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let applied = applied as usize;
        if applied > MIGRATIONS.len() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let changes = db.transaction()?;
        for migration in &MIGRATIONS[applied..] {
            changes.execute_batch(migration)?;
        }
        changes.pragma_update(None, "user_version", MIGRATIONS.len() as i64)?;
        changes.commit()?;
        Ok(Self { db })
    }

    /// The library's items for the files [`super::scan`] found under
    /// `root`, newest first. Brings the index in step with the folder on
    /// the way: rows of files that are gone from under `root` are deleted,
    /// and what was cached for a file that has changed is cleared.
    pub fn list(&mut self, root: &Path, files: Vec<File>) -> Vec<Item> {
        let mut rows = self.reconcile(root, &files).unwrap_or_else(|e| {
            log::warn!("the library's index could not be read: {e}");
            HashMap::new()
        });
        let mut items: Vec<Item> = files
            .into_iter()
            .map(|file| {
                let mut row = rows.remove(&row_path(&file.path));
                let made_as = row.as_ref().and_then(|row| row.made_as);
                let match_id = row.as_mut().and_then(|row| row.match_id.take());
                Item {
                    kind: match made_as {
                        Some(kind) if !file.picture => kind,
                        _ => kind_by_name(&file),
                    },
                    title: title(&file.path),
                    made_by_the_app: made_as.is_some(),
                    kept: row.as_ref().is_some_and(|row| row.kept),
                    facts: row.and_then(|row| row.facts),
                    path: file.path,
                    group: file.group,
                    modified: file.modified,
                    size: file.size,
                    match_id,
                    presence: crate::cloud::Presence::Here,
                }
            })
            .collect();
        items.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
        items
    }

    /// The rows of `files` by path, as they are after the folder has won.
    fn reconcile(&mut self, root: &Path, files: &[File]) -> rusqlite::Result<HashMap<String, Row>> {
        let changes = self.db.transaction()?;
        let mut rows = HashMap::new();
        {
            let mut all = changes.prepare(
                "SELECT path, size, modified, read, length, width, height, made_as, kept,
                    match_id
                 FROM items",
            )?;
            let mut all = all.query([])?;
            while let Some(row) = all.next()? {
                let read: bool = row.get(3)?;
                let length: Option<i64> = row.get(4)?;
                let size: Option<(u32, u32)> = row
                    .get::<_, Option<u32>>(5)?
                    .zip(row.get::<_, Option<u32>>(6)?);
                let made_as: Option<String> = row.get(7)?;
                rows.insert(
                    row.get::<_, String>(0)?,
                    Row {
                        size: row.get(1)?,
                        modified: row.get(2)?,
                        facts: read.then_some(Facts {
                            length: length.map(|length| Duration::from_millis(length as u64)),
                            picture: size,
                        }),
                        made_as: made_as.as_deref().and_then(Kind::from_word),
                        kept: row.get(8)?,
                        match_id: row.get(9)?,
                    },
                );
            }
        }
        let mut listed = HashMap::new();
        for file in files {
            let path = row_path(&file.path);
            let (size, modified) = (file.size as i64, millis(file.modified));
            // #44: a match id in the file's name is kept, and wins.
            let named = match_id_in_name(&file.path);
            let known = rows.get(&path).map(|row| row.match_id.as_ref());
            if named.is_some() && known != Some(named.as_ref()) {
                changes.execute(
                    "INSERT INTO items (path, size, modified, match_id) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (path) DO UPDATE SET match_id = ?4",
                    params![path, size, modified, named],
                )?;
                let row = rows.entry(path.clone()).or_insert(Row {
                    size,
                    modified,
                    facts: None,
                    made_as: None,
                    kept: false,
                    match_id: None,
                });
                row.match_id = named;
            }
            let Some((path, mut row)) = rows.remove_entry(&path) else {
                continue;
            };
            if (row.size, row.modified) != (size, modified) {
                changes.execute(
                    "UPDATE items SET size = ?2, modified = ?3, read = 0,
                        length = NULL, width = NULL, height = NULL
                     WHERE path = ?1",
                    params![path, size, modified],
                )?;
                row.facts = None;
            }
            listed.insert(path, row);
        }
        // What is left had no file when the folder was scanned. Rows
        // outside `root` belong to another recordings folder and are not
        // this scan's to judge. A file that is there now arrived, or got
        // its name, after the scan began: its row was written since and
        // stays, or a clip just made, a rename or a kept mark would be
        // lost.
        let gone = |path: &&String| {
            let path = Path::new(path);
            path.starts_with(root) && !path.exists()
        };
        for path in rows.keys().filter(gone) {
            changes.execute("DELETE FROM items WHERE path = ?1", [path])?;
        }
        changes.commit()?;
        Ok(listed)
    }

    /// Keeps what was read from `item`'s file, for the file as it was when
    /// the item was listed.
    pub fn remember(&mut self, item: &Item, facts: Facts) {
        let stored = self.db.execute(
            "INSERT INTO items (path, size, modified, read, length, width, height)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6)
             ON CONFLICT (path) DO UPDATE SET size = ?2, modified = ?3, read = 1,
                length = ?4, width = ?5, height = ?6",
            params![
                row_path(&item.path),
                item.size as i64,
                millis(item.modified),
                facts.length.map(|length| length.as_millis() as i64),
                facts.picture.map(|(width, _)| width),
                facts.picture.map(|(_, height)| height),
            ],
        );
        if let Err(e) = stored {
            log::warn!("the library's index could not be written: {e}");
        }
    }

    /// Marks `file` as made by the app, as a recording, a clip or an
    /// export. Call it once the file is whole and has its final name: a
    /// row whose file a scan cannot find is deleted.
    pub fn made(&mut self, file: &Path, kind: Kind) {
        let (size, modified) = on_disk(file);
        let stored = self.db.execute(
            "INSERT INTO items (path, size, modified, made_as) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (path) DO UPDATE SET made_as = ?4",
            params![row_path(file), size, modified, kind.word()],
        );
        if let Err(e) = stored {
            log::warn!("the library's index could not be written: {e}");
        }
    }

    /// Marks `file` as kept, or takes the mark off. A kept item is never
    /// deleted or counted by a retention rule. Fails when the mark could
    /// not be written, and for a file that is not there.
    pub fn keep(&mut self, file: &Path, kept: bool) -> Result<(), String> {
        let facts = fs::metadata(file).map_err(|e| e.to_string())?;
        let modified = facts.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let stored = self.db.execute(
            "INSERT INTO items (path, size, modified, kept) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (path) DO UPDATE SET kept = ?4",
            params![row_path(file), facts.len() as i64, millis(modified), kept],
        );
        stored.map(drop).map_err(|e| e.to_string())
    }

    /// The file at `from` is now at `to`: everything the index holds about
    /// it goes with it. Whatever was known about a file at `to` before is
    /// dropped, since that file is no longer there.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        let moved = self.db.execute(
            "UPDATE OR REPLACE items SET path = ?2 WHERE path = ?1",
            params![row_path(from), row_path(to)],
        );
        if let Err(e) = moved {
            log::warn!("the library's index could not be written: {e}");
        }
        // The temporary link (#58).
        self.links_moved(from, to);
    }

    /// What the app made `file` as, if it made it.
    pub fn made_as(&self, file: &Path) -> Option<Kind> {
        let word: Option<String> = self
            .db
            .query_row(
                "SELECT made_as FROM items WHERE path = ?1",
                [row_path(file)],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten();
        word.as_deref().and_then(Kind::from_word)
    }

    // #44: the match id.

    /// Notes that `file` is a recording of the match `match_id`. Call it
    /// as [`Self::made`] is called: once the file has its final name.
    pub fn of_match(&mut self, file: &Path, match_id: &str) {
        let (size, modified) = on_disk(file);
        let stored = self.db.execute(
            "INSERT INTO items (path, size, modified, match_id) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (path) DO UPDATE SET match_id = ?4",
            params![row_path(file), size, modified, match_id],
        );
        if let Err(e) = stored {
            log::warn!("the library's index could not be written: {e}");
        }
    }

    /// The match the index holds for `file`, if any.
    pub fn match_id(&self, file: &Path) -> Option<String> {
        let held = self.db.query_row(
            "SELECT match_id FROM items WHERE path = ?1",
            [row_path(file)],
            |row| row.get(0),
        );
        held.optional().ok().flatten().flatten()
    }

    // The marked moments.

    /// Adds `marks`, each how far into the video a moment the player
    /// marked is, to those of `file`. Call it as [`Self::made`] is
    /// called: once the file has its final name. Like everything the
    /// index holds about a file, they go with it when it is renamed and
    /// are forgotten once it is gone.
    pub fn mark(&mut self, file: &Path, marks: &[Duration]) {
        if marks.is_empty() {
            return;
        }
        let mut all = self.marks(file);
        all.extend_from_slice(marks);
        all.sort();
        let seconds: Vec<f64> = all.iter().map(Duration::as_secs_f64).collect();
        let (size, modified) = on_disk(file);
        let stored = serde_json::to_string(&seconds)
            .map_err(|e| e.to_string())
            .and_then(|marks| {
                self.db
                    .execute(
                        "INSERT INTO items (path, size, modified, marks) VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT (path) DO UPDATE SET marks = ?4",
                        params![row_path(file), size, modified, marks],
                    )
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = stored {
            log::warn!("the library's index could not be written: {e}");
        }
    }

    /// The marked moments of `file`, earliest first.
    pub fn marks(&self, file: &Path) -> Vec<Duration> {
        let held: Option<String> = self
            .db
            .query_row(
                "SELECT marks FROM items WHERE path = ?1",
                [row_path(file)],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten();
        let seconds: Vec<f64> = held
            .and_then(|held| serde_json::from_str(&held).ok())
            .unwrap_or_default();
        seconds
            .into_iter()
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .map(Duration::from_secs_f64)
            .collect()
    }
}

/// The size and modified time of `file` as a row holds them; zeros for a
/// file that cannot be read, which the next scan corrects.
fn on_disk(file: &Path) -> (i64, i64) {
    fs::metadata(file)
        .map(|facts| {
            let modified = facts.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            (facts.len() as i64, millis(modified))
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {

    use tempfile::TempDir;

    use super::super::scan;
    use super::*;

    /// A recordings folder and an index file in a data folder beside it.
    struct Fixture {
        dir: TempDir,
        index: Index,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            fs::create_dir(dir.path().join("videos")).unwrap();
            let index = Index::open(&dir.path().join("data/library.db"));
            Self { dir, index }
        }

        fn root(&self) -> PathBuf {
            self.dir.path().join("videos")
        }

        fn index_file(&self) -> PathBuf {
            self.dir.path().join("data/library.db")
        }

        /// Writes `bytes` to `path` under the recordings folder.
        fn put(&self, path: &str, bytes: &[u8]) -> PathBuf {
            let path = self.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        /// Scans the folder and lists it, as a refresh does.
        fn list(&mut self) -> Vec<Item> {
            let root = self.root();
            self.index.list(&root, scan(&root).unwrap())
        }

        /// The one listed item whose file is named `name`.
        fn item(&mut self, name: &str) -> Item {
            let items = self.list();
            let named = |item: &&Item| item.path.file_name().unwrap() == name;
            items
                .iter()
                .find(named)
                .unwrap_or_else(|| panic!("{name} is not listed"))
                .clone()
        }

        /// Closes the index and opens its file again, as the next launch.
        fn reopen(&mut self) {
            self.index = Index::in_memory();
            self.index = Index::open(&self.index_file());
        }
    }

    const TEN_SECONDS: Facts = Facts {
        length: Some(Duration::from_secs(10)),
        picture: Some((2560, 1440)),
    };

    fn names(items: &[Item]) -> Vec<String> {
        let name = |item: &Item| {
            item.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        items.iter().map(name).collect()
    }

    #[test]
    fn files_are_listed_newest_first_without_the_index_knowing_them() {
        let mut f = Fixture::new();
        let old = f.put("Deadlock/old.mp4", b"1");
        f.put("Deadlock/new.mp4", b"22");
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        // Windows changes a file's times only through a handle that may write.
        let old = fs::OpenOptions::new().write(true).open(old).unwrap();
        old.set_modified(long_ago).unwrap();

        let items = f.list();

        assert_eq!(names(&items), ["new.mp4", "old.mp4"]);
        assert_eq!(items[0].size, 2);
        assert_eq!(items[0].group.as_deref(), Some("Deadlock"));
        assert_eq!(items[0].facts, None);
        assert_eq!(items[1].modified, long_ago);
    }

    #[test]
    fn each_item_is_a_recording_a_clip_a_screenshot_or_an_export() {
        let mut f = Fixture::new();
        f.put("Deadlock/Deadlock 2026-12-10 21-03-11.mp4", b"1");
        f.put("Deadlock/Deadlock 2026-12-10 21-03-11 (edited).mp4", b"1");
        f.put("Deadlock/Deadlock 2026-12-10 21-04-00.png", b"1");
        let clip = f.put("Deadlock/Deadlock 2026-12-10 21-05-00.mp4", b"1");
        f.index.made(&clip, Kind::Clip);

        let kind = |f: &mut Fixture, name: &str| f.item(name).kind;

        assert_eq!(
            kind(&mut f, "Deadlock 2026-12-10 21-03-11.mp4"),
            Kind::Recording
        );
        assert_eq!(
            kind(&mut f, "Deadlock 2026-12-10 21-03-11 (edited).mp4"),
            Kind::Export
        );
        assert_eq!(
            kind(&mut f, "Deadlock 2026-12-10 21-04-00.png"),
            Kind::Screenshot
        );
        assert_eq!(kind(&mut f, "Deadlock 2026-12-10 21-05-00.mp4"), Kind::Clip);
    }

    #[test]
    fn only_a_file_the_app_marked_counts_as_made_by_the_app() {
        let mut f = Fixture::new();
        let ours = f.put("Deadlock/ours.mp4", b"1");
        f.put("Deadlock/from-obs.mp4", b"1");
        f.index.made(&ours, Kind::Recording);

        assert!(f.item("ours.mp4").made_by_the_app);
        assert!(!f.item("from-obs.mp4").made_by_the_app);
        assert_eq!(f.index.made_as(&ours), Some(Kind::Recording));
    }

    #[test]
    fn what_was_read_from_a_file_is_kept_for_the_next_launch() {
        let mut f = Fixture::new();
        f.put("a.mp4", b"1");
        let item = f.item("a.mp4");
        assert_eq!(item.length(), None);

        f.index.remember(&item, TEN_SECONDS);
        f.reopen();

        assert_eq!(f.item("a.mp4").facts, Some(TEN_SECONDS));
    }

    #[test]
    fn a_video_whose_length_cannot_be_read_is_not_read_again() {
        let mut f = Fixture::new();
        f.put("broken.mp4", b"1");
        let item = f.item("broken.mp4");

        f.index.remember(&item, Facts::default());

        assert_eq!(f.item("broken.mp4").facts, Some(Facts::default()));
    }

    #[test]
    fn a_changed_file_is_read_again_and_stays_made_by_the_app() {
        let mut f = Fixture::new();
        let path = f.put("a.mp4", b"1");
        f.index.made(&path, Kind::Clip);
        let item = f.item("a.mp4");
        f.index.remember(&item, TEN_SECONDS);

        f.put("a.mp4", b"a longer file");

        let changed = f.item("a.mp4");
        assert_eq!(changed.facts, None);
        assert_eq!(changed.kind, Kind::Clip);
        assert_ne!(changed.key(), item.key());
    }

    #[test]
    fn a_file_that_is_gone_is_forgotten() {
        let mut f = Fixture::new();
        let path = f.put("a.mp4", b"1");
        f.index.made(&path, Kind::Clip);
        f.list();

        fs::remove_file(&path).unwrap();
        assert_eq!(f.list(), []);
        // Another file under the old name is not the clip the app made.
        f.put("a.mp4", b"1");

        assert_eq!(f.item("a.mp4").kind, Kind::Recording);
    }

    #[test]
    fn a_row_written_after_the_scan_began_is_not_deleted_by_it() {
        let mut f = Fixture::new();
        let old = f.put("a.mp4", b"1");
        let root = f.root();
        // The scan sees the folder before the clip is made and before the
        // recording is renamed; the index hears of both before the scan
        // is listed.
        let scanned = scan(&root).unwrap();
        let clip = f.put("clip.mp4", b"2");
        f.index.made(&clip, Kind::Clip);
        f.index.keep(&old, true).unwrap();
        let renamed = root.join("ace.mp4");
        fs::rename(&old, &renamed).unwrap();
        f.index.moved(&old, &renamed);

        f.index.list(&root, scanned);

        assert_eq!(f.index.made_as(&clip), Some(Kind::Clip));
        assert_eq!(f.item("clip.mp4").kind, Kind::Clip);
        assert!(f.item("ace.mp4").kept);
    }

    #[test]
    fn another_recordings_folder_s_rows_are_left_alone() {
        let mut f = Fixture::new();
        let path = f.put("a.mp4", b"1");
        f.index.made(&path, Kind::Clip);
        let elsewhere = f.dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();

        // The recordings folder is changed and later changed back.
        assert_eq!(f.index.list(&elsewhere, scan(&elsewhere).unwrap()), []);

        assert_eq!(f.item("a.mp4").kind, Kind::Clip);
    }

    #[test]
    fn deleting_the_index_loses_nothing_but_what_it_held() {
        let mut f = Fixture::new();
        f.put("Deadlock/a.mp4", b"1");
        f.put("Deadlock/b.png", b"1");
        let item = f.item("a.mp4");
        f.index.remember(&item, TEN_SECONDS);
        let before = names(&f.list());

        f.index = Index::in_memory();
        fs::remove_file(f.index_file()).unwrap();
        f.reopen();

        assert_eq!(names(&f.list()), before);
        assert_eq!(f.item("a.mp4").facts, None);
    }

    #[test]
    fn a_damaged_index_is_started_again() {
        let mut f = Fixture::new();
        f.put("a.mp4", b"1");
        f.index = Index::in_memory();
        fs::write(f.index_file(), b"this is not an index, not even nearly").unwrap();

        f.reopen();
        let item = f.item("a.mp4");
        f.index.remember(&item, TEN_SECONDS);
        f.reopen();

        assert_eq!(f.item("a.mp4").facts, Some(TEN_SECONDS));
    }

    #[test]
    fn an_index_with_no_folder_to_live_in_still_lists() {
        let mut f = Fixture::new();
        f.put("a.mp4", b"1");
        // A file where the data folder should be.
        let blocked = f.dir.path().join("blocked");
        fs::write(&blocked, b"").unwrap();

        f.index = Index::open(&blocked.join("library.db"));

        assert_eq!(names(&f.list()), ["a.mp4"]);
    }

    #[test]
    fn an_item_is_kept_until_it_is_let_go_and_across_launches() {
        let mut f = Fixture::new();
        let path = f.put("a.mp4", b"1");
        assert!(!f.item("a.mp4").kept);

        f.index.keep(&path, true).unwrap();
        f.reopen();

        assert!(f.item("a.mp4").kept);
        // Keeping another program's file does not make it the app's.
        assert!(!f.item("a.mp4").made_by_the_app);

        f.index.keep(&path, false).unwrap();

        assert!(!f.item("a.mp4").kept);
    }

    #[test]
    fn a_kept_item_stays_kept_when_its_file_changes() {
        let mut f = Fixture::new();
        let path = f.put("a.mp4", b"1");
        f.index.keep(&path, true).unwrap();

        f.put("a.mp4", b"a longer file");

        assert!(f.item("a.mp4").kept);
    }

    #[test]
    fn marks_are_kept_by_file_until_the_file_is_gone() {
        let mut f = Fixture::new();
        let (first, second) = (f.put("1.mp4", b"1"), f.put("2.mp4", b"2"));
        let secs = Duration::from_secs_f64;

        f.index.mark(&first, &[secs(80.0), secs(12.5)]);
        f.index.mark(&second, &[secs(3.0)]);
        f.index.mark(&first, &[secs(40.0)]);
        f.index.mark(&second, &[]);

        assert_eq!(f.index.marks(&first), [secs(12.5), secs(40.0), secs(80.0)]);
        assert_eq!(f.index.marks(&second), [secs(3.0)]);
        assert_eq!(f.index.marks(&f.root().join("3.mp4")), []);

        // They outlive a change to the file and the next launch.
        f.put("1.mp4", b"a longer file");
        f.list();
        f.reopen();
        assert_eq!(f.index.marks(&first).len(), 3);

        // A file that is deleted takes its marks with it.
        fs::remove_file(&first).unwrap();
        f.list();
        f.put("1.mp4", b"1");
        assert_eq!(f.index.marks(&first), []);
    }

    #[test]
    fn a_file_that_is_gone_cannot_be_kept() {
        let mut f = Fixture::new();
        let path = f.put("a.mp4", b"1");
        fs::remove_file(&path).unwrap();

        assert!(f.index.keep(&path, true).is_err());
    }

    // #44: the match id.

    #[test]
    fn a_match_id_is_read_from_the_name_new_or_old() {
        let mut f = Fixture::new();
        f.put(
            "Deadlock/Deadlock 2026-12-08 19-03-00 match 81038409.mp4",
            b"1",
        );
        f.put("Deadlock/81038410.mp4", b"1");
        f.put("Deadlock/81038411 (2).mp4", b"1");
        f.put(
            "Deadlock/Deadlock 2026-12-08 19-03-00 match 81038412 (edited).mp4",
            b"1",
        );
        f.put("Hades II/Hades II 2026-12-08 19-03-00.mp4", b"1");
        f.put("Deadlock/the pentakill.mp4", b"1");

        let id = |f: &mut Fixture, name: &str| f.item(name).match_id;

        assert_eq!(
            id(&mut f, "Deadlock 2026-12-08 19-03-00 match 81038409.mp4").as_deref(),
            Some("81038409")
        );
        assert_eq!(id(&mut f, "81038410.mp4").as_deref(), Some("81038410"));
        assert_eq!(id(&mut f, "81038411 (2).mp4").as_deref(), Some("81038411"));
        assert_eq!(
            id(
                &mut f,
                "Deadlock 2026-12-08 19-03-00 match 81038412 (edited).mp4"
            )
            .as_deref(),
            Some("81038412")
        );
        assert_eq!(id(&mut f, "Hades II 2026-12-08 19-03-00.mp4"), None);
        assert_eq!(id(&mut f, "the pentakill.mp4"), None);
    }

    #[test]
    fn a_match_id_read_from_a_name_is_kept_for_the_next_launch() {
        let mut f = Fixture::new();
        let path = f.put("Deadlock/81038409.mp4", b"1");
        assert_eq!(f.index.match_id(&path), None);

        f.list();
        f.reopen();

        assert_eq!(f.index.match_id(&path).as_deref(), Some("81038409"));
    }

    #[test]
    fn a_match_id_the_app_noted_shows_on_a_file_whose_name_has_none() {
        let mut f = Fixture::new();
        // A recording that could not be moved to its game's folder.
        let path = f.put("recording-1796756580.mp4", b"1");
        f.index.made(&path, Kind::Recording);

        f.index.of_match(&path, "81038409");

        let item = f.item("recording-1796756580.mp4");
        assert_eq!(item.match_id.as_deref(), Some("81038409"));
        assert!(item.made_by_the_app);
        // The file changing does not take it away.
        f.put("recording-1796756580.mp4", b"a longer file");
        let item = f.item("recording-1796756580.mp4");
        assert_eq!(item.match_id.as_deref(), Some("81038409"));
    }

    #[test]
    fn a_renamed_match_recording_keeps_its_match_id() {
        let mut f = Fixture::new();
        let path = f.put("Deadlock/81038409.mp4", b"1");
        f.list();

        let renamed = super::super::rename(&mut f.index, &path, "the pentakill").unwrap();

        assert_ne!(renamed, path);
        let name = renamed.file_name().unwrap().to_string_lossy().into_owned();
        let item = f.item(&name);
        assert_eq!(item.title, "the pentakill");
        assert_eq!(item.match_id.as_deref(), Some("81038409"));
    }

    #[test]
    fn the_name_s_match_id_wins_over_the_index_s() {
        let mut f = Fixture::new();
        let path = f.put("Deadlock/81038409.mp4", b"1");
        f.index.of_match(&path, "7");

        assert_eq!(f.item("81038409.mp4").match_id.as_deref(), Some("81038409"));
        assert_eq!(f.index.match_id(&path).as_deref(), Some("81038409"));
    }
}
