use std::io;
use std::path::{Path, PathBuf};

use super::{BinError, DiskSpace, ElevationError, OpenWindow};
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

/// On macOS the bin is the user's Trash, so that the app can be tried
/// there. A file on another disk than the Trash is refused, as Windows's
/// bin refuses a file too big for it. Elsewhere there is no bin.
pub fn recycle(file: &Path) -> Result<(), BinError> {
    let failed = |e: io::Error| BinError::Failed(e.to_string());
    let trash = std::env::var_os("HOME")
        .filter(|_| cfg!(target_os = "macos"))
        .map(|home| PathBuf::from(home).join(".Trash"))
        .ok_or_else(|| BinError::Failed("this system has no Recycle Bin".into()))?;
    let name = file
        .file_name()
        .ok_or_else(|| BinError::Failed("the file has no name".into()))?;
    for number in 1..1000 {
        let mut name = name.to_os_string();
        if number > 1 {
            name.push(format!(" {number}"));
        }
        // A link fails where a file of that name is in the Trash already,
        // which a move would replace.
        match std::fs::hard_link(file, trash.join(name)) {
            Ok(()) => return std::fs::remove_file(file).map_err(failed),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => return Err(BinError::Refused),
            Err(e) => return Err(failed(e)),
        }
    }
    Err(BinError::Failed("the Trash is full of this name".into()))
}

pub fn is_in_use(_error: &io::Error) -> bool {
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

pub fn main_screen() -> Option<crate::quality::Screen> {
    None
}

pub fn graphics_drivers() -> String {
    String::new()
}

pub fn pc_started() -> u64 {
    0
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

pub fn onedrive_account_folders() -> Vec<PathBuf> {
    Vec::new()
}

pub fn fixed_drives() -> Vec<crate::cloud::Drive> {
    Vec::new()
}

pub fn cloud_presence(_file: &Path) -> crate::cloud::Presence {
    crate::cloud::Presence::Here
}

pub fn free_up_cloud_file(_file: &Path) -> io::Result<()> {
    Err(no_cloud_files())
}

pub fn keep_cloud_file_here(_file: &Path) -> io::Result<()> {
    Ok(())
}

fn no_cloud_files() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "freeing a cloud file's local copy is only available on Windows",
    )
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

// HDR recordings (#88).

pub fn main_screen_hdr() -> Option<super::HdrScreen> {
    None
}

pub fn controller_state(_slot: usize) -> Option<(u16, u8, u8)> {
    None
}

// Sharing: a file dragged into another app (#50).

pub fn drag_file_out(_file: &std::path::Path) -> std::io::Result<bool> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "a file can be dragged into another app only on Windows",
    ))
}

// Instant replay (#81).
pub fn memory() -> Option<crate::instant_replay::Memory> {
    None
}

// Look back (#89).
pub fn exclusive_full_screen() -> bool {
    false
}

pub fn window_in_front() -> Option<super::ScreenWindow> {
    None
}

pub fn bring_to_front(_window: super::ScreenWindow) -> bool {
    false
}

// Send to phone (#51).

pub fn network_adapters() -> Vec<crate::share::phone::Adapter> {
    // What agents run the app on: the address the system would send
    // from, found by aiming a socket at an address kept for examples.
    // Nothing is sent.
    let address = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|socket| {
        socket.connect("192.0.2.1:9")?;
        socket.local_addr()
    });
    match address {
        Ok(std::net::SocketAddr::V4(address)) => vec![crate::share::phone::Adapter {
            name: "default route".into(),
            description: String::new(),
            up: true,
            tunnel: false,
            gateway: true,
            addresses: vec![*address.ip()],
        }],
        _ => Vec::new(),
    }
}

pub fn hide_window_from_capture(_window: isize, _hidden: bool) -> bool {
    false
}

// Instant replay on disk (#82).
pub fn protect_for_account(_secret: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "a key can only be protected for an account on Windows",
    ))
}

pub fn unprotect_for_account(_wrapped: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "a key can only be protected for an account on Windows",
    ))
}

pub fn is_ssd(_root: &Path) -> Option<bool> {
    None
}

pub fn hide(_folder: &Path) -> io::Result<()> {
    Ok(())
}

pub fn lower_thread_priority() {}
