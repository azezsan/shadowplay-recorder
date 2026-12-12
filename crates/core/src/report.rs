//! The report: one zip a player saves and sends when asking for help. It
//! holds the newest log files, the settings file and a few facts about the
//! app and the system, and nothing else in the folders it reads.
//!
//! Private paths are replaced in every text before it is written: the
//! player's profile folder and the recordings folder. The recordings folder
//! is read from the settings file as it is at that moment.
//!
//! To add something to the report, add an entry in [`ReportSource::save`];
//! every entry goes through the same replacement.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::activity::date_and_time;
use crate::settings::Settings;

/// How many log files a report holds, newest first.
const NEWEST_LOGS: usize = 4;
/// The zip entry with the app's and the system's version.
pub const ABOUT_ENTRY: &str = "about.txt";
/// The zip entry with the settings file.
pub const SETTINGS_ENTRY: &str = "settings.json";
/// What stands in for the player's profile folder.
pub const PROFILE_PLACEHOLDER: &str = "<profile>";
/// What stands in for the recordings folder.
pub const RECORDINGS_PLACEHOLDER: &str = "<recordings folder>";

/// Where a report's contents come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportSource {
    /// The folder the activity's log files are in.
    pub log_folder: PathBuf,
    pub settings_file: PathBuf,
    pub app_version: String,
    /// The system's version, from `platform::system_version`.
    pub system_version: String,
    /// The player's profile folder, such as `C:\Users\name`.
    pub profile_folder: Option<PathBuf>,
}

impl ReportSource {
    /// Writes the report into `folder` and returns the zip's path. A file
    /// that is missing or unreadable is left out of the report.
    pub fn save(&self, folder: &Path, now: SystemTime) -> io::Result<PathBuf> {
        let private = self.private_paths();
        let mut entries = vec![(ABOUT_ENTRY.to_string(), self.about(now))];
        if let Ok(settings) = fs::read(&self.settings_file) {
            let settings = String::from_utf8_lossy(&settings).into_owned();
            entries.push((SETTINGS_ENTRY.to_string(), settings));
        }
        for log in newest_logs(&self.log_folder) {
            let (Some(name), Ok(text)) = (log.file_name(), fs::read(&log)) else {
                continue;
            };
            entries.push((
                name.to_string_lossy().into_owned(),
                String::from_utf8_lossy(&text).into_owned(),
            ));
        }

        let stamp = date_and_time(now).replace(':', "").replace(' ', "-");
        let path = folder.join(format!(
            "recorder-report-{}.zip",
            stamp.trim_end_matches('Z')
        ));
        let mut zip = ZipWriter::new(File::create(&path)?);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, text) in entries {
            zip.start_file(name, options)?;
            zip.write_all(without_private_paths(&text, &private).as_bytes())?;
        }
        zip.finish()?;
        Ok(path)
    }

    fn about(&self, now: SystemTime) -> String {
        format!(
            "App version: {}\nSystem: {}\nSaved: {}\n",
            self.app_version,
            self.system_version,
            date_and_time(now)
        )
    }

    /// The paths to replace and what replaces each. The recordings folder
    /// comes first: it is often inside the profile folder.
    fn private_paths(&self) -> Vec<(String, &'static str)> {
        let recordings = Settings::load(&self.settings_file).recordings_folder;
        let profile = self
            .profile_folder
            .as_ref()
            .map(|folder| folder.to_string_lossy().into_owned());
        [
            (recordings, RECORDINGS_PLACEHOLDER),
            (profile, PROFILE_PLACEHOLDER),
        ]
        .into_iter()
        .filter_map(|(path, placeholder)| {
            let path = path?.trim_end_matches(['\\', '/']).to_string();
            // A drive's root or `/` would match every path there is.
            (path.len() > 3).then_some((path, placeholder))
        })
        .collect()
    }
}

/// The newest `.log` files directly inside `folder`, newest first.
fn newest_logs(folder: &Path) -> Vec<PathBuf> {
    let mut logs: Vec<(SystemTime, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let is_log = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("log"));
            let metadata = entry.metadata().ok().filter(|m| m.is_file() && is_log)?;
            Some((metadata.modified().ok()?, path))
        })
        .collect();
    logs.sort_by(|a, b| b.cmp(a));
    logs.truncate(NEWEST_LOGS);
    logs.into_iter().map(|(_, path)| path).collect()
}

/// `text` with each private path replaced, however it was written: as it
/// is, with its backslashes doubled (JSON, and a path logged in quotes),
/// or with forward slashes; in any letter case, as Windows paths are.
fn without_private_paths(text: &str, private: &[(String, &'static str)]) -> String {
    let mut text = text.to_string();
    for (path, placeholder) in private {
        let spellings = [
            path.replace('\\', "\\\\"),
            path.replace('\\', "/"),
            path.clone(),
        ];
        for spelling in spellings {
            text = replace_ignoring_case(&text, &spelling, placeholder);
        }
    }
    text
}

fn replace_ignoring_case(text: &str, from: &str, to: &str) -> String {
    // ASCII lower-casing keeps every byte offset where it was.
    let (lower, from) = (text.to_ascii_lowercase(), from.to_ascii_lowercase());
    let mut replaced = String::with_capacity(text.len());
    let mut copied = 0;
    while let Some(found) = lower[copied..].find(&from) {
        replaced.push_str(&text[copied..copied + found]);
        replaced.push_str(to);
        copied += found + from.len();
    }
    replaced.push_str(&text[copied..]);
    replaced
}

/// The Windows version in words, such as
/// `Windows 11 Professional 24H2 (build 26100.2314)`, from the values
/// Windows keeps about itself. Windows 11 still calls itself 10 there, so
/// the build number decides.
pub fn windows_version(edition: &str, release: &str, build: &str, revision: Option<u32>) -> String {
    let name = match build.parse::<u32>() {
        Ok(build) if build >= 22_000 => "Windows 11",
        Ok(_) => "Windows 10",
        Err(_) => "Windows",
    };
    let words: Vec<&str> = [name, edition, release]
        .into_iter()
        .filter(|word| !word.is_empty())
        .collect();
    let revision = revision.map(|r| format!(".{r}")).unwrap_or_default();
    format!("{} (build {build}{revision})", words.join(" "))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Read;
    use std::time::{Duration, UNIX_EPOCH};

    use tempfile::TempDir;
    use zip::ZipArchive;

    use super::*;

    /// A profile folder with a log folder, a settings file and a Desktop,
    /// as the app finds them. The paths are Windows ones in the files'
    /// text only; the files themselves are in a temporary folder.
    struct Fixture {
        folder: TempDir,
    }

    const PROFILE: &str = r"C:\Users\azez";
    const RECORDINGS: &str = r"D:\Videos\Deadlock";

    impl Fixture {
        fn new() -> Self {
            let fixture = Self {
                folder: TempDir::new().unwrap(),
            };
            fs::create_dir_all(fixture.logs()).unwrap();
            fs::create_dir_all(fixture.desktop()).unwrap();
            fixture.settings(RECORDINGS);
            fixture
        }

        fn logs(&self) -> PathBuf {
            self.folder.path().join("logs")
        }

        fn desktop(&self) -> PathBuf {
            self.folder.path().join("Desktop")
        }

        fn settings_file(&self) -> PathBuf {
            self.folder.path().join("settings.json")
        }

        fn settings(&self, recordings_folder: &str) {
            let settings = serde_json::json!({ "recordingsFolder": recordings_folder });
            fs::write(self.settings_file(), settings.to_string()).unwrap();
        }

        fn log(&self, name: &str, text: &str) {
            fs::write(self.logs().join(name), text).unwrap();
        }

        fn source(&self) -> ReportSource {
            ReportSource {
                log_folder: self.logs(),
                settings_file: self.settings_file(),
                app_version: "1.2.3".into(),
                system_version: "Windows 11 Professional 24H2 (build 26100.2314)".into(),
                profile_folder: Some(PROFILE.into()),
            }
        }

        /// Saves a report and returns the zip's entries by name.
        fn saved(&self) -> BTreeMap<String, String> {
            // 2026-11-18 14:03:22 UTC.
            let now = UNIX_EPOCH + Duration::from_secs(1_795_010_602);
            let path = self.source().save(&self.desktop(), now).unwrap();
            let mut zip = ZipArchive::new(File::open(path).unwrap()).unwrap();
            (0..zip.len())
                .map(|index| {
                    let mut entry = zip.by_index(index).unwrap();
                    let mut text = String::new();
                    entry.read_to_string(&mut text).unwrap();
                    let name = entry.name().unwrap().into_owned();
                    (name, text)
                })
                .collect()
        }
    }

    #[test]
    fn a_report_is_a_zip_in_the_folder_it_was_saved_to_named_by_its_time() {
        let f = Fixture::new();
        let now = UNIX_EPOCH + Duration::from_secs(1_795_010_602);

        let path = f.source().save(&f.desktop(), now).unwrap();

        assert_eq!(
            path,
            f.desktop().join("recorder-report-2026-11-18-140322.zip")
        );
        assert!(path.is_file());
    }

    #[test]
    fn a_report_holds_the_logs_the_settings_and_the_versions() {
        let f = Fixture::new();
        f.log(
            "recorder.log",
            "2026-11-18 14:03:22Z info match 42 recorded\n",
        );
        f.log("recorder.old.log", "2026-11-17 10:00:00Z info started\n");

        let report = f.saved();

        assert_eq!(
            report.keys().collect::<Vec<_>>(),
            [
                "about.txt",
                "recorder.log",
                "recorder.old.log",
                "settings.json"
            ]
        );
        assert_eq!(
            report["recorder.log"],
            "2026-11-18 14:03:22Z info match 42 recorded\n"
        );
        assert_eq!(
            report["about.txt"],
            "App version: 1.2.3\n\
             System: Windows 11 Professional 24H2 (build 26100.2314)\n\
             Saved: 2026-11-18 14:03:22Z\n"
        );
        assert!(report["settings.json"].contains("recordingsFolder"));
    }

    #[test]
    fn the_profile_folder_is_replaced_however_it_is_written() {
        let f = Fixture::new();
        f.log(
            "recorder.log",
            "read C:\\Users\\azez\\AppData\\x.json\n\
             read \"C:\\\\Users\\\\azez\\\\AppData\\\\y.json\"\n\
             read C:/Users/azez/z.json\n\
             read c:\\users\\AZEZ\\w.json\n",
        );

        let report = f.saved();

        assert_eq!(
            report["recorder.log"],
            "read <profile>\\AppData\\x.json\n\
             read \"<profile>\\\\AppData\\\\y.json\"\n\
             read <profile>/z.json\n\
             read <profile>\\w.json\n"
        );
    }

    #[test]
    fn the_recordings_folder_is_replaced_in_the_logs_and_the_settings() {
        let f = Fixture::new();
        f.log("recorder.log", "renamed D:\\Videos\\Deadlock\\42.mp4\n");

        let report = f.saved();

        assert_eq!(
            report["recorder.log"],
            "renamed <recordings folder>\\42.mp4\n"
        );
        assert_eq!(
            report["settings.json"],
            r#"{"recordingsFolder":"<recordings folder>"}"#
        );
    }

    #[test]
    fn a_recordings_folder_inside_the_profile_is_replaced_whole() {
        let f = Fixture::new();
        f.settings(r"C:\Users\azez\Videos\Deadlock\");
        f.log(
            "recorder.log",
            "renamed C:\\Users\\azez\\Videos\\Deadlock\\42.mp4\n",
        );

        let report = f.saved();

        assert_eq!(
            report["recorder.log"],
            "renamed <recordings folder>\\42.mp4\n"
        );
        assert_eq!(
            report["settings.json"],
            r#"{"recordingsFolder":"<recordings folder>\\"}"#
        );
    }

    #[test]
    fn a_report_never_holds_a_video_or_anything_but_logs() {
        let f = Fixture::new();
        f.log("recorder.log", "started\n");
        f.log("42.mp4", "a video");
        f.log("notes.txt", "not a log");
        fs::create_dir_all(f.logs().join("old.log")).unwrap();
        fs::write(f.logs().join("old.log").join("clip.mkv"), "a video").unwrap();

        let report = f.saved();

        assert_eq!(
            report.keys().collect::<Vec<_>>(),
            ["about.txt", "recorder.log", "settings.json"]
        );
    }

    #[test]
    fn only_the_newest_log_files_are_kept() {
        let f = Fixture::new();
        for (age, name) in ["5.log", "4.log", "3.log", "2.log", "1.log"]
            .iter()
            .enumerate()
        {
            f.log(name, "line\n");
            let modified = SystemTime::now() - Duration::from_secs(60 * age as u64);
            let file = File::options()
                .write(true)
                .open(f.logs().join(name))
                .unwrap();
            file.set_modified(modified).unwrap();
        }

        let report = f.saved();

        assert_eq!(
            report.keys().collect::<Vec<_>>(),
            [
                "2.log",
                "3.log",
                "4.log",
                "5.log",
                "about.txt",
                "settings.json"
            ]
        );
    }

    #[test]
    fn a_report_is_saved_without_logs_or_settings() {
        let f = Fixture::new();
        fs::remove_file(f.settings_file()).unwrap();

        let report = f.saved();

        assert_eq!(report.keys().collect::<Vec<_>>(), ["about.txt"]);
    }

    #[test]
    fn the_windows_version_is_named_by_its_build() {
        assert_eq!(
            windows_version("Professional", "24H2", "26100", Some(2314)),
            "Windows 11 Professional 24H2 (build 26100.2314)"
        );
        assert_eq!(
            windows_version("Core", "22H2", "19045", None),
            "Windows 10 Core 22H2 (build 19045)"
        );
    }
}
