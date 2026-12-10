//! The activity's logger. Installed as the `log` crate's logger, so the
//! core and this crate only ever call `log::info!` and friends. Every entry
//! goes three ways: to the terminal the app was started from, to the log
//! file, and into the app's event channel for the window's activity list.

use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

use async_channel::Sender;
use recorder_core::activity::{Entry, LogFile, log_line};

use crate::app::AppEvent;

pub struct ActivityLog {
    file: Mutex<Option<LogFile>>,
    events: Sender<AppEvent>,
}

/// Installs the logger. Entries reach `events` from this point on.
pub fn install(events: Sender<AppEvent>) -> &'static ActivityLog {
    let activity: &'static ActivityLog = Box::leak(Box::new(ActivityLog {
        file: Mutex::new(None),
        events,
    }));
    if log::set_logger(activity).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    activity
}

impl ActivityLog {
    /// Starts writing to the log file in `folder`.
    pub fn write_to(&self, folder: &Path) {
        match LogFile::open(folder) {
            Ok(file) => *self.file.lock().unwrap() = Some(file),
            Err(e) => log::warn!("could not open the log file: {e}"),
        }
    }
}

impl log::Log for ActivityLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // Only this app's own messages, not its dependencies'.
        metadata.level() <= log::Level::Info && metadata.target().starts_with("recorder_")
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let entry = Entry {
            time: SystemTime::now(),
            level: record.level().into(),
            message: record.args().to_string(),
        };
        eprintln!(
            "{}",
            log_line(entry.time, entry.level.as_str(), &entry.message)
        );
        if let Some(file) = self.file.lock().unwrap().as_mut() {
            file.write(&entry);
        }
        let _ = self.events.send_blocking(AppEvent::Activity(entry));
    }

    fn flush(&self) {}
}
