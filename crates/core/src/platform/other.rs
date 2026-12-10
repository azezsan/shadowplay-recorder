use std::io;
use std::path::{Path, PathBuf};

use super::{DiskSpace, ElevationError, OpenWindow};
use crate::recognise::{AppFiles, FrontApp};
use crate::sound::SoundDevice;

pub fn is_process_running(_name: &str) -> bool {
    false
}

pub fn front_app() -> Option<FrontApp> {
    None
}

pub fn front_window_class() -> Option<(u32, String)> {
    None
}

pub fn process_can_be_opened(_pid: u32) -> bool {
    false
}

pub fn open_windows() -> Vec<OpenWindow> {
    Vec::new()
}

pub fn app_files(_path: &str) -> AppFiles {
    AppFiles::default()
}

pub fn windows_folder() -> Option<String> {
    None
}

pub fn system_version() -> String {
    format!("{} (not Windows)", std::env::consts::OS)
}

pub fn steam_root() -> Option<PathBuf> {
    None
}

pub fn run_elevated(_program: &Path, _arguments: &str) -> Result<u32, ElevationError> {
    Err(ElevationError::Failed(
        "administrator prompts are only available on Windows".into(),
    ))
}

pub fn focus_process(_name: &str) -> bool {
    false
}

pub fn is_foreground(_name: &str) -> bool {
    false
}

pub fn disk_space(_path: &Path) -> Option<DiskSpace> {
    None
}

pub fn is_hidden(_file: &std::fs::Metadata) -> bool {
    false
}

pub fn keep_awake(_awake: bool) {}

pub fn wakes_from_sleep() -> u32 {
    0
}

pub fn game_bar_records_in_background() -> bool {
    false
}

pub fn shadowplay_instant_replay_is_on() -> bool {
    false
}

pub fn hide_console(_process: &mut std::process::Command) {}

pub fn login_command(_name: &str) -> io::Result<Option<String>> {
    Err(not_windows())
}

pub fn set_login_command(_name: &str, _command: Option<&str>) -> io::Result<()> {
    Err(not_windows())
}

fn not_windows() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "starting at login is only available on Windows",
    )
}

pub fn microphones() -> Vec<SoundDevice> {
    Vec::new()
}

pub fn apps_playing_sound() -> Vec<String> {
    Vec::new()
}

pub fn apps_with_a_window() -> Vec<String> {
    Vec::new()
}

pub fn local_now() -> super::LocalTime {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (year, month, day) = crate::activity::civil_date(seconds / 86_400);
    let of_day = seconds % 86_400;
    let part = |value: u64| u32::try_from(value).unwrap_or(0);
    super::LocalTime {
        year: part(year),
        month: part(month),
        day: part(day),
        hour: part(of_day / 3600),
        minute: part(of_day / 60 % 60),
        second: part(of_day % 60),
    }
}

pub fn key_is_down(_virtual_key: u16) -> bool {
    false
}

pub fn register_hotkey(_id: i32, _key: crate::hotkeys::Key) -> bool {
    false
}

pub fn unregister_hotkey(_id: i32) {}

pub fn pressed_hotkeys() -> Vec<i32> {
    Vec::new()
}

// Sharing (#49).

pub fn copy_file_to_clipboard(file: &std::path::Path) -> std::io::Result<()> {
    if !cfg!(target_os = "macos") {
        return Err(std::io::Error::other(
            "files can be put on the clipboard only on Windows and macOS",
        ));
    }
    // What agents run the app on. The file's path is an argument, never
    // part of the script.
    let done = std::process::Command::new("osascript")
        .args(["-e", "on run argv"])
        .args(["-e", "set the clipboard to (POSIX file (item 1 of argv))"])
        .args(["-e", "end run"])
        .arg(file)
        .stdin(std::process::Stdio::null())
        .output()?;
    if done.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(
            String::from_utf8_lossy(&done.stderr).trim().to_string(),
        ))
    }
}
