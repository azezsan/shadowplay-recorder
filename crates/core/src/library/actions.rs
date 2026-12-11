//! What a person does to library items: rename one, send some to the
//! Recycle Bin, delete some for good.
//!
//! The rules that keep a file from being lost are here and not in a page:
//!
//! - [`recycle`] only ever hands a file to the [`Bin`]. A file the bin will
//!   not take comes back in [`Removed::refused`] and is still on disk; the
//!   caller asks before it calls [`delete_permanently`].
//! - A file another program holds open is skipped and comes back in
//!   [`Removed::in_use`].
//! - Only a plain file is ever removed: never a folder, never a link.
//! - [`rename`] never replaces another file: a taken name gets " (2)".

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;

use super::Index;
use crate::platform;
pub use crate::platform::BinError;
use crate::recognise::clean_name;
use crate::recording_name;

/// The Recycle Bin. [`SystemBin`] is the computer's; tests use
/// [`testing::FakeBin`].
pub trait Bin: Send + Sync {
    /// Moves `file` to the bin. Whatever the answer, the file is either in
    /// the bin or still where it was: a bin never destroys one.
    fn take(&self, file: &Path) -> Result<(), BinError>;
}

/// The computer's own Recycle Bin.
pub struct SystemBin;

impl Bin for SystemBin {
    fn take(&self, file: &Path) -> Result<(), BinError> {
        platform::recycle(file)
    }
}

/// What became of the files given to [`recycle`] or [`delete_permanently`].
/// Every file is in exactly one list.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// No longer in the library.
    pub gone: Vec<PathBuf>,
    /// Held open by another program: skipped, still there.
    pub in_use: Vec<PathBuf>,
    /// The bin will not take it (too big for it, or a disk without one):
    /// still there. Deleting it for good is the user's decision.
    pub refused: Vec<PathBuf>,
    /// Still there, for the reason given.
    pub failed: Vec<(PathBuf, String)>,
}

/// Sends `files` to the bin. Nothing is ever deleted for good here.
pub fn recycle(bin: &dyn Bin, files: &[PathBuf]) -> Removed {
    remove(files, |file| bin.take(file))
}

/// Deletes `files` for good. Call it only after the user said so.
pub fn delete_permanently(files: &[PathBuf]) -> Removed {
    remove(files, |file| {
        fs::remove_file(file).map_err(|e| {
            if platform::is_in_use(&e) {
                BinError::InUse
            } else {
                BinError::Failed(e.to_string())
            }
        })
    })
}

fn remove(files: &[PathBuf], how: impl Fn(&Path) -> Result<(), BinError>) -> Removed {
    let mut removed = Removed::default();
    for file in files {
        match fs::symlink_metadata(file) {
            // Somebody else removed it first: what was asked for is so.
            Err(e) if e.kind() == io::ErrorKind::NotFound => removed.gone.push(file.clone()),
            Err(e) => removed.failed.push((file.clone(), e.to_string())),
            Ok(facts) if !facts.is_file() => removed
                .failed
                .push((file.clone(), "it is not a file".into())),
            Ok(_) => match how(file) {
                Ok(()) => removed.gone.push(file.clone()),
                Err(BinError::InUse) => removed.in_use.push(file.clone()),
                Err(BinError::Refused) => removed.refused.push(file.clone()),
                Err(BinError::Failed(why)) => removed.failed.push((file.clone(), why)),
            },
        }
    }
    removed
}

/// Why an item could not be renamed. Its file is as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameError {
    /// Another program holds the file open.
    InUse,
    Failed(String),
}

/// How long a rename keeps trying a file that is in use. Antivirus holds a
/// new file for a moment.
const RENAME_PATIENCE: Duration = Duration::from_secs(3);
const RENAME_RETRY_EVERY: Duration = Duration::from_millis(100);

/// Gives the item at `file` the title `title` and returns where the file
/// is now. Only the title part of the name changes: the date the app put in
/// the name, " (edited)" and the extension stay. A name another file has
/// gets " (2)", " (3)" and so on. What the index holds about the item moves
/// with it. A title with nothing in it, or the title the item has, changes
/// nothing.
pub fn rename(index: &mut Index, file: &Path, title: &str) -> Result<PathBuf, RenameError> {
    let title = clean_name(title);
    let (Some(folder), Some(name)) = (file.parent(), file.file_name()) else {
        return Err(RenameError::Failed("the file has no name".into()));
    };
    let name = name.to_string_lossy();
    let parts = Name::of(&name);
    if title.is_empty() || title == parts.title {
        return Ok(file.to_path_buf());
    }
    let plain = folder.join(parts.with(&title, 1));
    let target = if same_file(file, &plain) {
        // Only the case of letters changes, and the disk does not tell
        // capitals apart: the file already has the name, so there is none
        // to reserve.
        patiently(|| fs::rename(file, &plain)).map_err(rename_error)?;
        plain
    } else {
        let target = reserve(folder, &parts, &title).map_err(rename_error)?;
        // The move replaces the empty file that reserved the name, so no
        // other file can be under it.
        patiently(|| fs::rename(file, &target)).map_err(|e| {
            let _ = fs::remove_file(&target);
            rename_error(e)
        })?;
        target
    };
    index.moved(file, &target);
    Ok(target)
}

/// A file name as the app reads it:
/// `<title>[ <date>[ match <id>]][ (n)][ (edited)].<ext>`, see
/// `recording_name`.
struct Name<'a> {
    title: &'a str,
    /// The date the app put in the name and the match id after it, with
    /// the space before them.
    date: &'a str,
    /// " (edited)" or nothing.
    edited: &'a str,
    /// With its dot, or nothing.
    extension: &'a str,
}

impl<'a> Name<'a> {
    fn of(name: &'a str) -> Self {
        static DATED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(.+?)( \d{4}-\d{2}-\d{2} \d{2}-\d{2}-\d{2}(?: match \S+?)?)(?: \(\d+\))?( \(edited\))?$")
                .unwrap()
        });
        let (stem, extension) = match name.rfind('.') {
            Some(dot) if dot > 0 => name.split_at(dot),
            _ => (name, ""),
        };
        let part = |dated: &regex::Captures<'a>, group| dated.get(group).map_or("", |m| m.as_str());
        // Only a name `recording_name` reads as dated is taken apart, so
        // that the title here is the title a card shows.
        let recording = stem.strip_suffix(" (edited)").unwrap_or(stem);
        let dated = recording_name::read(recording).is_some_and(|name| name.started.is_some());
        match DATED.captures(stem).filter(|_| dated) {
            Some(dated) => Self {
                title: part(&dated, 1),
                date: part(&dated, 2),
                edited: part(&dated, 3),
                extension,
            },
            None => Self {
                title: stem,
                date: "",
                edited: "",
                extension,
            },
        }
    }

    /// The name with another title. `number` 1 is the plain name; from 2
    /// on it is the " (2)" of a taken name.
    fn with(&self, title: &str, number: u32) -> String {
        let Self {
            date,
            edited,
            extension,
            ..
        } = self;
        if number < 2 {
            format!("{title}{date}{edited}{extension}")
        } else {
            format!("{title}{date} ({number}){edited}{extension}")
        }
    }
}

/// True if both paths name one file, as two spellings of a name do on a
/// disk that does not tell capitals apart.
fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Makes an empty file under the first free name for `title` in `folder`
/// and returns it. Making it is what proves the name was free.
fn reserve(folder: &Path, parts: &Name, title: &str) -> io::Result<PathBuf> {
    for number in 1..1000 {
        let target = folder.join(parts.with(title, number));
        match fs::File::create_new(&target) {
            Ok(_) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("too many files have this name"))
}

/// Tries `work` again for a while when it fails because the file is in
/// use.
fn patiently(work: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let started = Instant::now();
    loop {
        match work() {
            Err(e) if platform::is_in_use(&e) && started.elapsed() < RENAME_PATIENCE => {
                std::thread::sleep(RENAME_RETRY_EVERY);
            }
            done => return done,
        }
    }
}

fn rename_error(e: io::Error) -> RenameError {
    if platform::is_in_use(&e) {
        RenameError::InUse
    } else {
        RenameError::Failed(e.to_string())
    }
}

pub mod testing {
    //! A Recycle Bin for tests.

    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A bin that is a folder: a file it takes is moved there under its
    /// own name. It can be told to refuse a file, or to find it in use, by
    /// the file's name.
    #[derive(Clone)]
    pub struct FakeBin {
        folder: PathBuf,
        refused: Arc<Mutex<HashSet<OsString>>>,
        in_use: Arc<Mutex<HashSet<OsString>>>,
    }

    impl FakeBin {
        pub fn new(folder: impl Into<PathBuf>) -> Self {
            Self {
                folder: folder.into(),
                refused: Arc::default(),
                in_use: Arc::default(),
            }
        }

        /// The bin will not take a file named `name`, as the real one will
        /// not take a file too big for it.
        pub fn refuse(&self, name: &str) {
            self.refused.lock().unwrap().insert(name.into());
        }

        /// Another program holds the file named `name`, or lets go of it.
        pub fn hold(&self, name: &str, held: bool) {
            let mut in_use = self.in_use.lock().unwrap();
            if held {
                in_use.insert(name.into());
            } else {
                in_use.remove(std::ffi::OsStr::new(name));
            }
        }

        /// The names of the files in the bin, in the order of the alphabet.
        pub fn holds(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.folder)
                .into_iter()
                .flatten()
                .flatten()
                .map(|file| file.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Bin for FakeBin {
        fn take(&self, file: &Path) -> Result<(), BinError> {
            let name = file.file_name().unwrap_or_default();
            if self.in_use.lock().unwrap().contains(name) {
                return Err(BinError::InUse);
            }
            if self.refused.lock().unwrap().contains(name) {
                return Err(BinError::Refused);
            }
            let failed = |e: io::Error| BinError::Failed(e.to_string());
            fs::create_dir_all(&self.folder).map_err(failed)?;
            fs::rename(file, self.folder.join(name)).map_err(failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::super::{Item, Kind, scan};
    use super::testing::FakeBin;
    use super::*;

    /// A recordings folder, an index and a bin, in a temp folder.
    struct Fixture {
        dir: TempDir,
        index: Index,
        bin: FakeBin,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            fs::create_dir(dir.path().join("videos")).unwrap();
            let bin = FakeBin::new(dir.path().join("bin"));
            Self {
                dir,
                index: Index::in_memory(),
                bin,
            }
        }

        fn root(&self) -> PathBuf {
            self.dir.path().join("videos")
        }

        fn put(&self, path: &str) -> PathBuf {
            let path = self.root().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, path.to_string_lossy().as_bytes()).unwrap();
            path
        }

        fn items(&mut self) -> Vec<Item> {
            let root = self.root();
            self.index.list(&root, scan(&root).unwrap())
        }

        /// The names of the files in the recordings folder's `folder`.
        fn names(&self, folder: &str) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.root().join(folder))
                .unwrap()
                .map(|file| file.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        fn rename(&mut self, file: &Path, title: &str) -> String {
            let renamed = rename(&mut self.index, file, title).unwrap();
            assert_eq!(renamed.parent(), file.parent());
            renamed.file_name().unwrap().to_string_lossy().into_owned()
        }
    }

    #[test]
    fn a_rename_changes_the_title_and_leaves_the_date_and_the_extension() {
        let mut f = Fixture::new();
        let recording = f.put("Deadlock/Deadlock 2026-12-10 21-03-11.mp4");
        let export = f.put("Deadlock/Deadlock 2026-12-10 21-03-11 (edited).mp4");
        let other = f.put("Deadlock/from obs.mkv");

        assert_eq!(
            f.rename(&recording, "the pentakill"),
            "the pentakill 2026-12-10 21-03-11.mp4"
        );
        assert_eq!(
            f.rename(&export, "the cut"),
            "the cut 2026-12-10 21-03-11 (edited).mp4"
        );
        assert_eq!(f.rename(&other, "scrim"), "scrim.mkv");
        // A match's recording keeps its match id.
        let of_match = f.put("Deadlock/Deadlock 2026-12-10 22-00-00 match 81038409.mp4");
        assert_eq!(
            f.rename(&of_match, "comeback"),
            "comeback 2026-12-10 22-00-00 match 81038409.mp4"
        );
        // A date that is no date is part of the title, as on the card.
        let odd = f.put("Deadlock/x 2026-99-99 21-03-11.mp4");
        assert_eq!(f.rename(&odd, "y"), "y.mp4");
        for file in ["comeback 2026-12-10 22-00-00 match 81038409.mp4", "y.mp4"] {
            fs::remove_file(f.root().join("Deadlock").join(file)).unwrap();
        }
        let titles: Vec<String> = f.items().into_iter().map(|item| item.title).collect();
        assert_eq!(titles.len(), 3);
        for title in ["the pentakill", "the cut", "scrim"] {
            assert!(titles.iter().any(|t| t == title), "{title} in {titles:?}");
        }
    }

    #[test]
    fn a_taken_name_gets_a_number_and_no_file_is_replaced() {
        let mut f = Fixture::new();
        let taken = f.put("Deadlock/best 2026-12-10 21-03-11.mp4");
        let first = f.put("Deadlock/Deadlock 2026-12-10 21-03-11.mp4");
        let second = f.put("Deadlock/Deadlock 2026-12-10 21-03-11 (2).mp4");
        let before = fs::read(&taken).unwrap();

        assert_eq!(f.rename(&first, "best"), "best 2026-12-10 21-03-11 (2).mp4");
        assert_eq!(
            f.rename(&second, "best"),
            "best 2026-12-10 21-03-11 (3).mp4"
        );

        assert_eq!(fs::read(&taken).unwrap(), before);
        assert_eq!(f.names("Deadlock").len(), 3);
        // All three still read as "best".
        assert!(f.items().iter().all(|item| item.title == "best"));
    }

    #[test]
    fn a_title_is_made_safe_as_a_file_name() {
        let mut f = Fixture::new();
        let file = f.put("a.mp4");

        assert_eq!(f.rename(&file, " what? a <clip>... "), "what a clip.mp4");
    }

    #[test]
    fn an_empty_title_or_the_same_title_changes_nothing() {
        let mut f = Fixture::new();
        let file = f.put("Deadlock 2026-12-10 21-03-11 (2).mp4");

        assert_eq!(rename(&mut f.index, &file, "  "), Ok(file.clone()));
        assert_eq!(rename(&mut f.index, &file, "Deadlock"), Ok(file.clone()));
        assert_eq!(f.names(""), ["Deadlock 2026-12-10 21-03-11 (2).mp4"]);
    }

    #[test]
    fn a_title_that_differs_only_in_its_capitals_is_taken_as_it_is() {
        let mut f = Fixture::new();
        let file = f.put("deadlock.mp4");

        assert_eq!(f.rename(&file, "Deadlock"), "Deadlock.mp4");
        assert_eq!(f.names(""), ["Deadlock.mp4"]);
    }

    #[test]
    fn what_the_index_knows_follows_a_renamed_file() {
        let mut f = Fixture::new();
        let file = f.put("Deadlock/Deadlock 2026-12-10 21-03-11.mp4");
        f.index.made(&file, Kind::Clip);
        f.index.keep(&file, true).unwrap();
        let marks = [Duration::from_secs(12), Duration::from_secs(80)];
        f.index.mark(&file, &marks);

        let renamed = rename(&mut f.index, &file, "ace").unwrap();

        let items = f.items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path, renamed);
        assert!(items[0].kept);
        assert_eq!(items[0].kind, Kind::Clip);
        assert_eq!(f.index.marks(&renamed), marks);
        assert_eq!(f.index.marks(&file), []);
    }

    #[test]
    fn a_rename_that_fails_leaves_the_folder_as_it_was() {
        let mut f = Fixture::new();
        let file = f.put("Deadlock/a.mp4");
        fs::remove_file(&file).unwrap();

        let failed = rename(&mut f.index, &file, "b");

        assert!(matches!(failed, Err(RenameError::Failed(_))), "{failed:?}");
        // The name that was reserved for it is given back.
        assert_eq!(f.names("Deadlock"), [] as [&str; 0]);
    }

    #[test]
    fn recycled_files_go_to_the_bin() {
        let f = Fixture::new();
        let a = f.put("Deadlock/a.mp4");
        let b = f.put("Deadlock/b.mp4");
        f.put("Deadlock/c.mp4");

        let removed = recycle(&f.bin, &[a.clone(), b.clone()]);

        assert_eq!(removed.gone, [a, b]);
        assert_eq!(f.names("Deadlock"), ["c.mp4"]);
        assert_eq!(f.bin.holds(), ["a.mp4", "b.mp4"]);
    }

    #[test]
    fn a_file_the_bin_will_not_take_is_left_where_it_is() {
        let f = Fixture::new();
        let huge = f.put("Deadlock/huge.mp4");
        let small = f.put("Deadlock/small.mp4");
        f.bin.refuse("huge.mp4");

        let removed = recycle(&f.bin, &[huge.clone(), small.clone()]);

        assert_eq!(removed.refused, [huge]);
        assert_eq!(removed.gone, [small]);
        assert_eq!(f.names("Deadlock"), ["huge.mp4"]);
        assert_eq!(f.bin.holds(), ["small.mp4"]);
    }

    #[test]
    fn a_file_in_use_is_skipped() {
        let f = Fixture::new();
        let playing = f.put("Deadlock/playing.mp4");
        let idle = f.put("Deadlock/idle.mp4");
        f.bin.hold("playing.mp4", true);

        let removed = recycle(&f.bin, &[playing.clone(), idle.clone()]);

        assert_eq!(removed.in_use, [playing]);
        assert_eq!(removed.gone, [idle]);
        assert_eq!(f.names("Deadlock"), ["playing.mp4"]);
    }

    #[test]
    fn a_file_that_is_already_gone_counts_as_gone() {
        let f = Fixture::new();
        let file = f.put("a.mp4");
        fs::remove_file(&file).unwrap();

        let files = [file];
        assert_eq!(recycle(&f.bin, &files).gone, files);
        assert_eq!(delete_permanently(&files).gone, files);
    }

    #[test]
    fn deleting_permanently_removes_the_files_and_puts_nothing_in_the_bin() {
        let f = Fixture::new();
        let a = f.put("Deadlock/a.mp4");
        f.put("Deadlock/b.mp4");

        let removed = delete_permanently(std::slice::from_ref(&a));

        assert_eq!(removed.gone, [a]);
        assert_eq!(f.names("Deadlock"), ["b.mp4"]);
        assert_eq!(f.bin.holds(), [] as [&str; 0]);
    }

    #[test]
    fn a_folder_is_never_removed() {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4");
        let folder = f.root().join("Deadlock");

        let recycled = recycle(&f.bin, std::slice::from_ref(&folder));
        let deleted = delete_permanently(std::slice::from_ref(&folder));

        assert_eq!(recycled.failed.len(), 1);
        assert_eq!(deleted.failed.len(), 1);
        assert_eq!(f.names("Deadlock"), ["a.mp4"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_removed() {
        let f = Fixture::new();
        let real = f.put("real.mp4");
        let link = f.root().join("link.mp4");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let deleted = delete_permanently(&[link]);

        assert_eq!(deleted.failed.len(), 1);
        assert_eq!(f.names(""), ["link.mp4", "real.mp4"]);
    }
}
