//! Cloud folders: a recordings folder inside OneDrive, Dropbox or Google
//! Drive, which that provider's sync program uploads. The app never
//! uploads anything itself.
//!
//! - [`find`] looks for each provider's folder on this PC, so that the
//!   settings page can offer it ([`Found::suggestion`]).
//!   [`provider_of`] says which provider a recordings folder is in. It is
//!   asked again every time a retention rule runs, so a provider signed
//!   into later is known before anything could be deleted from the cloud.
//! - A file in OneDrive or Dropbox can be **online only**: its name, size
//!   and time are on the disk and its content is not ([`Presence`]).
//!   [`mark`] reads that for a library's items. Opening such a file makes
//!   the provider download all of it, so nothing opens one without meaning
//!   to: [`download`] is the one way.
//! - [`Pc::free_up`] asks the provider to free a file's local copy, which
//!   it does once the file is uploaded. That is what a retention rule does
//!   in such a folder in place of deleting (`retention::Scope::Cloud`), and
//!   what "Free up space" does after each save. Google Drive has no such
//!   call that the app relies on, so nothing is freed there and no rule
//!   runs there: deleting there deletes from the cloud.
//! - [`not_running`] is the warning for a provider whose sync program is
//!   not running.
//!
//! What the PC reports is behind [`Pc`]. [`SystemPc`] is the real one, over
//! `platform`; [`testing::FakePc`] stands in everywhere else. What is
//! relied on from Windows and the providers is in
//! `docs/apis/cloud-folders.md`.

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crate::library::Item;
use crate::platform;

/// The folder a provider's button suggests, inside the provider's folder:
/// the app's name.
pub const APP_FOLDER: &str = "ShadowPlay Recorder";

/// A cloud storage program whose folder the app knows how to find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    OneDrive,
    Dropbox,
    GoogleDrive,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::OneDrive, Self::Dropbox, Self::GoogleDrive];

    pub fn name(self) -> &'static str {
        match self {
            Self::OneDrive => "OneDrive",
            Self::Dropbox => "Dropbox",
            Self::GoogleDrive => "Google Drive",
        }
    }

    /// True if the provider frees a file's local copy when asked, keeping
    /// it in the cloud. Where it does not, the app never removes anything.
    pub fn frees_space(self) -> bool {
        matches!(self, Self::OneDrive | Self::Dropbox)
    }

    /// The executable name of the provider's sync program.
    pub fn process(self) -> &'static str {
        match self {
            Self::OneDrive => "OneDrive.exe",
            Self::Dropbox => "Dropbox.exe",
            Self::GoogleDrive => "GoogleDriveFS.exe",
        }
    }
}

/// Where a file's content is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Presence {
    /// On this PC, as every file outside a cloud folder is.
    #[default]
    Here,
    /// On this PC, and the provider was asked to free it: it goes online
    /// only once it is uploaded.
    Leaving,
    /// Only in the cloud. Reading it downloads it.
    OnlineOnly,
}

/// A disk that is built in, as Windows lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// Such as `G:\`.
    pub root: PathBuf,
    /// The name the disk was given.
    pub label: String,
}

/// What the app asks the PC about cloud folders.
pub trait Pc: Send + Sync {
    /// An environment variable's value.
    fn variable(&self, name: &str) -> Option<String>;
    /// The folders of the accounts OneDrive is signed into, from the
    /// registry.
    fn onedrive_account_folders(&self) -> Vec<PathBuf>;
    fn fixed_drives(&self) -> Vec<Drive>;
    /// True if a process with this executable name exists.
    fn is_process_running(&self, process: &str) -> bool;
    /// Where `file`'s content is. Asked only of files in a provider's
    /// folder. It must not open the file.
    fn presence(&self, file: &Path) -> Presence;
    /// Asks the provider to free `file`'s local copy once it is uploaded.
    /// The file stays in the folder and in the cloud.
    fn free_up(&self, file: &Path) -> io::Result<()>;
    /// Brings `file`'s content back to this PC, and returns when it is all
    /// here. Slow: call it off the main thread.
    fn download(&self, file: &Path) -> io::Result<()>;
}

impl fmt::Debug for dyn Pc + '_ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pc")
    }
}

/// A PC shared between threads is asked as the PC itself is.
impl<T: Pc + ?Sized> Pc for std::sync::Arc<T> {
    fn variable(&self, name: &str) -> Option<String> {
        (**self).variable(name)
    }

    fn onedrive_account_folders(&self) -> Vec<PathBuf> {
        (**self).onedrive_account_folders()
    }

    fn fixed_drives(&self) -> Vec<Drive> {
        (**self).fixed_drives()
    }

    fn is_process_running(&self, process: &str) -> bool {
        (**self).is_process_running(process)
    }

    fn presence(&self, file: &Path) -> Presence {
        (**self).presence(file)
    }

    fn free_up(&self, file: &Path) -> io::Result<()> {
        (**self).free_up(file)
    }

    fn download(&self, file: &Path) -> io::Result<()> {
        (**self).download(file)
    }
}

/// The real PC.
pub struct SystemPc;

impl Pc for SystemPc {
    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn onedrive_account_folders(&self) -> Vec<PathBuf> {
        platform::onedrive_account_folders()
    }

    fn fixed_drives(&self) -> Vec<Drive> {
        platform::fixed_drives()
    }

    fn is_process_running(&self, process: &str) -> bool {
        platform::is_process_running(process)
    }

    fn presence(&self, file: &Path) -> Presence {
        platform::cloud_presence(file)
    }

    fn free_up(&self, file: &Path) -> io::Result<()> {
        platform::free_up_cloud_file(file)
    }

    fn download(&self, file: &Path) -> io::Result<()> {
        platform::keep_cloud_file_here(file)?;
        read_through(file)
    }
}

/// Reads all of `file` and keeps none of it. Reading an online-only file
/// is what makes its provider download it, and the read waits for that.
fn read_through(file: &Path) -> io::Result<()> {
    let mut file = fs::File::open(file)?;
    let mut buffer = vec![0u8; 1024 * 1024];
    while file.read(&mut buffer)? > 0 {}
    Ok(())
}

/// A provider found on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub provider: Provider,
    /// Every folder the provider syncs, the main one first. OneDrive has
    /// one per account. Never empty.
    pub folders: Vec<PathBuf>,
}

impl Found {
    /// The recordings folder the provider's button sets:
    /// `<provider>\<app name>`.
    pub fn suggestion(&self) -> PathBuf {
        self.folders[0].join(APP_FOLDER)
    }
}

/// The providers whose folder is on this PC, in the order of
/// [`Provider::ALL`]. Only folders that exist count.
pub fn find(pc: &dyn Pc) -> Vec<Found> {
    Provider::ALL
        .into_iter()
        .filter_map(|provider| {
            let mut folders: Vec<PathBuf> = Vec::new();
            let candidates = match provider {
                Provider::OneDrive => onedrive_folders(pc),
                Provider::Dropbox => dropbox_folders(pc),
                Provider::GoogleDrive => google_drive_folders(pc),
            };
            for folder in candidates {
                if folder.is_dir() && !folders.iter().any(|known| same(known, &folder)) {
                    folders.push(folder);
                }
            }
            (!folders.is_empty()).then_some(Found { provider, folders })
        })
        .collect()
}

fn variable_folder(pc: &dyn Pc, name: &str) -> Option<PathBuf> {
    pc.variable(name)
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
}

fn onedrive_folders(pc: &dyn Pc) -> Vec<PathBuf> {
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .into_iter()
        .filter_map(|name| variable_folder(pc, name))
        .chain(pc.onedrive_account_folders())
        .collect()
}

/// Dropbox writes where its folders are in `info.json`, under the local or
/// the roaming app data folder: one entry per account, each with a `path`.
fn dropbox_folders(pc: &dyn Pc) -> Vec<PathBuf> {
    ["LOCALAPPDATA", "APPDATA"]
        .into_iter()
        .filter_map(|name| variable_folder(pc, name))
        .filter_map(|data| fs::read_to_string(data.join("Dropbox").join("info.json")).ok())
        .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .flat_map(|info| {
            // The personal account first, whatever order the file has.
            ["personal", "business"]
                .into_iter()
                .filter_map(|account| {
                    let path = info.get(account)?.get("path")?.as_str()?;
                    Some(PathBuf::from(path))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Google Drive shows as a built-in disk named "Google Drive" that holds
/// `My Drive`, or keeps `My Drive` in the user's profile.
fn google_drive_folders(pc: &dyn Pc) -> Vec<PathBuf> {
    const MY_DRIVE: &str = "My Drive";
    pc.fixed_drives()
        .into_iter()
        .filter(|drive| drive.label.trim().eq_ignore_ascii_case("Google Drive"))
        .map(|drive| drive.root.join(MY_DRIVE))
        .chain(variable_folder(pc, "USERPROFILE").map(|profile| profile.join(MY_DRIVE)))
        .collect()
}

/// A path's parts for comparing: Windows's file names ignore case.
fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter(|part| !matches!(part, Component::CurDir))
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

fn same(a: &Path, b: &Path) -> bool {
    parts(a) == parts(b)
}

/// The provider whose folder `folder` is, or is inside, among `found`.
pub fn provider_of(found: &[Found], folder: &Path) -> Option<Provider> {
    let folder = parts(folder);
    found
        .iter()
        .find(|found| {
            found
                .folders
                .iter()
                .any(|synced| folder.starts_with(&parts(synced)))
        })
        .map(|found| found.provider)
}

/// The provider `folder` is in, looked for on the PC now.
pub fn provider_at(pc: &dyn Pc, folder: &Path) -> Option<Provider> {
    provider_of(&find(pc), folder)
}

/// The warning for a provider whose sync program is not running, or `None`
/// while it runs.
pub fn not_running(pc: &dyn Pc, provider: Provider) -> Option<String> {
    (!pc.is_process_running(provider.process())).then(|| {
        format!(
            "{} is not running, so recordings will not upload.",
            provider.name()
        )
    })
}

/// Reads where each item's content is, when `root` is in the folder of a
/// provider that frees space, and returns the provider `root` is in. No
/// file is opened. Outside such a folder every item stays
/// [`Presence::Here`].
pub fn mark(pc: &dyn Pc, root: &Path, items: &mut [Item]) -> Option<Provider> {
    let provider = provider_at(pc, root)?;
    if provider.frees_space() {
        for item in items {
            item.presence = pc.presence(&item.path);
        }
    }
    Some(provider)
}

/// Brings an online-only file back to this PC before it is played or
/// edited. Slow: call it off the main thread.
pub fn download(pc: &dyn Pc, file: &Path) -> Result<(), String> {
    pc.download(file).map_err(|e| e.to_string())
}

pub mod testing {
    //! A PC for tests.

    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Default)]
    struct State {
        variables: HashMap<String, String>,
        accounts: Vec<PathBuf>,
        drives: Vec<Drive>,
        running: HashSet<String>,
        presence: HashMap<PathBuf, Presence>,
        uploads_later: bool,
        refused: HashSet<PathBuf>,
        freed: Vec<PathBuf>,
        downloaded: Vec<PathBuf>,
    }

    /// A PC that reports what a test tells it to. Nothing is found on it
    /// until then. A file it is asked to free goes online only at once, as
    /// one that was already uploaded does, unless [`FakePc::upload_later`]
    /// was called. Its clones are the same PC.
    #[derive(Clone, Default)]
    pub struct FakePc {
        state: Arc<Mutex<State>>,
    }

    impl FakePc {
        pub fn new() -> Self {
            Self::default()
        }

        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap()
        }

        pub fn set_variable(&self, name: &str, value: impl AsRef<Path>) {
            let value = value.as_ref().to_string_lossy().into_owned();
            self.state().variables.insert(name.into(), value);
        }

        /// OneDrive's registry names `folder` as an account's.
        pub fn add_onedrive_account(&self, folder: impl Into<PathBuf>) {
            self.state().accounts.push(folder.into());
        }

        pub fn add_drive(&self, root: impl Into<PathBuf>, label: &str) {
            self.state().drives.push(Drive {
                root: root.into(),
                label: label.into(),
            });
        }

        /// A PC with OneDrive's folder at `folder` and OneDrive running.
        pub fn with_onedrive(folder: impl AsRef<Path>) -> Self {
            let pc = Self::new();
            pc.set_variable("OneDrive", folder);
            pc.run(Provider::OneDrive, true);
            pc
        }

        /// A PC with Google Drive's `My Drive` on the disk at `root`, and
        /// Google Drive running. The folder must exist to be found.
        pub fn with_google_drive(root: impl Into<PathBuf>) -> Self {
            let pc = Self::new();
            pc.add_drive(root, "Google Drive");
            pc.run(Provider::GoogleDrive, true);
            pc
        }

        /// The provider's sync program runs, or does not.
        pub fn run(&self, provider: Provider, running: bool) {
            let process = provider.process().to_string();
            if running {
                self.state().running.insert(process);
            } else {
                self.state().running.remove(&process);
            }
        }

        pub fn set_presence(&self, file: impl Into<PathBuf>, presence: Presence) {
            self.state().presence.insert(file.into(), presence);
        }

        /// From now on a file asked to be freed is not uploaded yet: it
        /// stays [`Presence::Leaving`].
        pub fn upload_later(&self) {
            self.state().uploads_later = true;
        }

        /// The provider refuses to free or download `file`.
        pub fn refuse(&self, file: impl Into<PathBuf>) {
            self.state().refused.insert(file.into());
        }

        /// The files asked to be freed, in order.
        pub fn freed(&self) -> Vec<PathBuf> {
            self.state().freed.clone()
        }

        /// The files downloaded, in order.
        pub fn downloaded(&self) -> Vec<PathBuf> {
            self.state().downloaded.clone()
        }
    }

    impl Pc for FakePc {
        fn variable(&self, name: &str) -> Option<String> {
            self.state().variables.get(name).cloned()
        }

        fn onedrive_account_folders(&self) -> Vec<PathBuf> {
            self.state().accounts.clone()
        }

        fn fixed_drives(&self) -> Vec<Drive> {
            self.state().drives.clone()
        }

        fn is_process_running(&self, process: &str) -> bool {
            self.state().running.contains(process)
        }

        fn presence(&self, file: &Path) -> Presence {
            self.state().presence.get(file).copied().unwrap_or_default()
        }

        fn free_up(&self, file: &Path) -> io::Result<()> {
            let mut state = self.state();
            if state.refused.contains(file) {
                return Err(io::Error::other("the provider said no"));
            }
            let now = match state.uploads_later {
                true => Presence::Leaving,
                false => Presence::OnlineOnly,
            };
            state.presence.insert(file.to_path_buf(), now);
            state.freed.push(file.to_path_buf());
            Ok(())
        }

        fn download(&self, file: &Path) -> io::Result<()> {
            let mut state = self.state();
            if state.refused.contains(file) {
                return Err(io::Error::other("the provider said no"));
            }
            state.presence.insert(file.to_path_buf(), Presence::Here);
            state.downloaded.push(file.to_path_buf());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::testing::FakePc;
    use super::*;

    /// Makes a folder under `root` and returns it.
    fn folder(root: &TempDir, path: &str) -> PathBuf {
        let folder = root.path().join(path);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn providers(found: &[Found]) -> Vec<Provider> {
        found.iter().map(|found| found.provider).collect()
    }

    #[test]
    fn a_pc_with_no_provider_has_none_found() {
        assert_eq!(find(&FakePc::new()), []);
    }

    #[test]
    fn onedrive_is_found_by_its_variables_and_its_registry_accounts() {
        let pc_folder = TempDir::new().unwrap();
        let personal = folder(&pc_folder, "OneDrive");
        let work = folder(&pc_folder, "OneDrive - Contoso");
        let pc = FakePc::new();
        pc.set_variable("OneDrive", &personal);
        pc.set_variable("OneDriveConsumer", &personal);
        pc.add_onedrive_account(&work);
        // An account that was signed out of leaves its folder's name behind.
        pc.set_variable("OneDriveCommercial", pc_folder.path().join("gone"));

        let found = find(&pc);

        assert_eq!(
            found,
            [Found {
                provider: Provider::OneDrive,
                folders: vec![personal.clone(), work],
            }]
        );
        assert_eq!(found[0].suggestion(), personal.join("ShadowPlay Recorder"));
    }

    #[test]
    fn dropbox_is_found_by_its_info_file_in_either_app_data_folder() {
        for variable in ["LOCALAPPDATA", "APPDATA"] {
            let pc_folder = TempDir::new().unwrap();
            let dropbox = folder(&pc_folder, "Dropbox");
            let data = folder(&pc_folder, "AppData");
            fs::create_dir_all(data.join("Dropbox")).unwrap();
            let info = serde_json::json!({
                "personal": { "path": dropbox, "host": 1, "is_team": false }
            });
            fs::write(data.join("Dropbox/info.json"), info.to_string()).unwrap();
            let pc = FakePc::new();
            pc.set_variable(variable, &data);

            let found = find(&pc);

            assert_eq!(providers(&found), [Provider::Dropbox], "{variable}");
            assert_eq!(found[0].folders, [dropbox]);
        }
    }

    #[test]
    fn a_dropbox_info_file_that_cannot_be_read_finds_nothing() {
        let pc_folder = TempDir::new().unwrap();
        let data = folder(&pc_folder, "AppData/Dropbox");
        fs::write(data.join("info.json"), "not json").unwrap();
        let pc = FakePc::new();
        pc.set_variable("LOCALAPPDATA", pc_folder.path().join("AppData"));

        assert_eq!(find(&pc), []);
    }

    #[test]
    fn google_drive_is_found_as_a_disk_of_that_name_or_in_the_profile() {
        let pc_folder = TempDir::new().unwrap();
        let on_disk = folder(&pc_folder, "G/My Drive");
        let pc = FakePc::new();
        pc.add_drive(pc_folder.path().join("C"), "Windows");
        pc.add_drive(pc_folder.path().join("G"), "Google Drive");
        assert_eq!(find(&pc)[0].folders, [on_disk]);
        assert_eq!(providers(&find(&pc)), [Provider::GoogleDrive]);

        let in_profile = folder(&pc_folder, "Users/me/My Drive");
        let pc = FakePc::new();
        pc.set_variable("USERPROFILE", pc_folder.path().join("Users/me"));
        assert_eq!(find(&pc)[0].folders, [in_profile]);
    }

    #[test]
    fn every_provider_found_is_listed_once() {
        let pc_folder = TempDir::new().unwrap();
        let pc = FakePc::with_onedrive(folder(&pc_folder, "OneDrive"));
        folder(&pc_folder, "G/My Drive");
        pc.add_drive(pc_folder.path().join("G"), "Google Drive");

        assert_eq!(
            providers(&find(&pc)),
            [Provider::OneDrive, Provider::GoogleDrive]
        );
    }

    #[test]
    fn a_folder_s_provider_is_the_one_it_is_inside() {
        let pc_folder = TempDir::new().unwrap();
        let onedrive = folder(&pc_folder, "OneDrive");
        let pc = FakePc::with_onedrive(&onedrive);

        let at = |folder: PathBuf| provider_at(&pc, &folder);
        assert_eq!(at(onedrive.clone()), Some(Provider::OneDrive));
        assert_eq!(
            at(onedrive.join("ShadowPlay Recorder")),
            Some(Provider::OneDrive)
        );
        // Windows's names ignore case.
        let shouted = pc_folder.path().join("ONEDRIVE").join("Videos");
        assert_eq!(at(shouted), Some(Provider::OneDrive));
        assert_eq!(at(pc_folder.path().join("OneDrive2")), None);
        assert_eq!(at(pc_folder.path().join("Videos")), None);
    }

    #[test]
    fn a_provider_signed_into_later_is_found_the_next_time_it_is_asked() {
        let pc_folder = TempDir::new().unwrap();
        let onedrive = folder(&pc_folder, "OneDrive");
        let pc = FakePc::new();
        assert_eq!(provider_at(&pc, &onedrive), None);

        pc.set_variable("OneDrive", &onedrive);

        assert_eq!(provider_at(&pc, &onedrive), Some(Provider::OneDrive));
    }

    #[test]
    fn a_provider_that_is_not_running_is_warned_about() {
        let pc = FakePc::new();
        assert_eq!(
            not_running(&pc, Provider::Dropbox).as_deref(),
            Some("Dropbox is not running, so recordings will not upload.")
        );

        pc.run(Provider::Dropbox, true);

        assert_eq!(not_running(&pc, Provider::Dropbox), None);
    }

    #[test]
    fn only_onedrive_and_dropbox_free_space() {
        let frees: Vec<_> = Provider::ALL
            .into_iter()
            .filter(|provider| provider.frees_space())
            .collect();
        assert_eq!(frees, [Provider::OneDrive, Provider::Dropbox]);
    }
}
