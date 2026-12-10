//! The activity: what an entry is, how many are kept for the window, and
//! how entries are written to the log file: one line per entry, starting
//! with a readable UTC date and time.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The log file being written, inside the log folder.
pub const LOG_FILE: &str = "recorder.log";
/// The one earlier log file that is kept.
pub const OLD_LOG_FILE: &str = "recorder.old.log";
/// A log file larger than this is set aside when the app next starts.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// How many entries the window's activity list holds.
pub const KEPT_IN_MEMORY: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

impl Level {
    /// The level as written to the log file.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
        }
    }
}

impl From<log::Level> for Level {
    fn from(level: log::Level) -> Self {
        match level {
            log::Level::Error => Level::Error,
            log::Level::Warn => Level::Warning,
            _ => Level::Info,
        }
    }
}

/// One thing the app did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub time: SystemTime,
    pub level: Level,
    pub message: String,
}

/// The newest entries, oldest first, at most [`KEPT_IN_MEMORY`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Recent(VecDeque<Entry>);

impl Recent {
    pub fn add(&mut self, entry: Entry) {
        if self.0.len() == KEPT_IN_MEMORY {
            self.0.pop_front();
        }
        self.0.push_back(entry);
    }

    /// Oldest first.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &Entry> + ExactSizeIterator {
        self.0.iter()
    }
}

/// The log file the activity is appended to. One earlier file is kept.
pub struct LogFile(File);

impl LogFile {
    /// Opens `folder/recorder.log` to append to, creating the folder. A
    /// file that has grown past its size first becomes the earlier file,
    /// replacing the one before it.
    pub fn open(folder: &Path) -> io::Result<Self> {
        let path = folder.join(LOG_FILE);
        if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
            let _ = fs::rename(&path, folder.join(OLD_LOG_FILE));
        }
        fs::create_dir_all(folder)?;
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self(file))
    }

    /// Appends one entry as one line.
    pub fn write(&mut self, entry: &Entry) {
        let line = log_line(entry.time, entry.level.as_str(), &entry.message);
        let _ = writeln!(self.0, "{line}");
    }
}

/// One log-file line, without the newline, such as
/// `2026-11-18 14:03:22Z warning could not reach the overlay`.
pub fn log_line(time: SystemTime, level: &str, message: &str) -> String {
    format!("{} {level} {message}", date_and_time(time))
}

/// A UTC date and time such as `2026-11-18 14:03:22Z`.
pub fn date_and_time(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, of_day) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = civil_date(days);
    let (hour, minute, second) = (of_day / 3600, of_day / 60 % 60, of_day % 60);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}Z")
}

/// The year, month and day of a count of days since 1970-01-01, by Howard
/// Hinnant's `civil_from_days`.
pub(crate) fn civil_date(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_line_starts_with_the_utc_date_and_time() {
        // 2026-11-18 14:03:22 UTC, computed independently.
        let time = UNIX_EPOCH + Duration::from_secs(1_795_010_602);
        assert_eq!(
            log_line(time, "warning", "could not reach the overlay"),
            "2026-11-18 14:03:22Z warning could not reach the overlay"
        );
    }

    #[test]
    fn a_leap_day_is_dated_correctly() {
        // 2024-02-29 23:59:59 UTC.
        let time = UNIX_EPOCH + Duration::from_secs(1_709_251_199);
        assert_eq!(
            log_line(time, "info", "match 42 recorded"),
            "2024-02-29 23:59:59Z info match 42 recorded"
        );
    }

    fn entry(message: &str) -> Entry {
        Entry {
            // 2026-11-18 14:03:22 UTC.
            time: UNIX_EPOCH + Duration::from_secs(1_795_010_602),
            level: Level::Warning,
            message: message.into(),
        }
    }

    #[test]
    fn the_log_file_gains_one_line_per_entry_and_keeps_what_it_had() {
        let folder = tempfile::tempdir().unwrap();
        let logs = folder.path().join("logs");

        LogFile::open(&logs).unwrap().write(&entry("first"));
        let mut log = LogFile::open(&logs).unwrap();
        log.write(&entry("second"));

        assert_eq!(
            fs::read_to_string(logs.join(LOG_FILE)).unwrap(),
            "2026-11-18 14:03:22Z warning first
2026-11-18 14:03:22Z warning second
"
        );
    }

    #[test]
    fn a_log_file_past_its_size_becomes_the_one_earlier_file() {
        let folder = tempfile::tempdir().unwrap();
        let large = "x".repeat(1024 * 1024 + 1);
        fs::write(folder.path().join(LOG_FILE), &large).unwrap();
        fs::write(folder.path().join(OLD_LOG_FILE), "older still").unwrap();

        LogFile::open(folder.path()).unwrap().write(&entry("fresh"));

        assert_eq!(
            fs::read_to_string(folder.path().join(OLD_LOG_FILE)).unwrap(),
            large
        );
        assert_eq!(
            fs::read_to_string(folder.path().join(LOG_FILE)).unwrap(),
            "2026-11-18 14:03:22Z warning fresh
"
        );
    }

    #[test]
    fn only_the_newest_entries_are_kept_for_the_window() {
        let mut recent = Recent::default();
        for number in 0..=KEPT_IN_MEMORY {
            recent.add(entry(&number.to_string()));
        }

        assert_eq!(recent.entries().len(), KEPT_IN_MEMORY);
        assert_eq!(recent.entries().next().unwrap().message, "1");
        assert_eq!(recent.entries().next_back().unwrap().message, "200");
    }
}
