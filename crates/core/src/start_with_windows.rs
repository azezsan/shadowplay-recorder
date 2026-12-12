//! "Start with Windows": whether the app is launched when the player logs
//! in. Windows holds this, not the settings file, so what the window shows
//! is always the real state, and it applies the moment it is flipped.
//!
//! The entry is a command under the current user's `Run` registry key, as
//! the Tauri app's autostart plugin writes it. It launches the app with
//! [`LAUNCHED_AT_LOGIN_FLAG`], which starts it in the tray with no window.

use std::path::{Path, PathBuf};

use crate::platform;
use crate::tray::LAUNCHED_AT_LOGIN_FLAG;

/// Reads and flips "Start with Windows". The errors are sentences for the
/// user.
pub trait StartWithWindows {
    fn is_enabled(&self) -> Result<bool, String>;

    /// Registers or removes the launch at login, and returns the state
    /// Windows reports afterwards.
    fn set_enabled(&self, enabled: bool) -> Result<bool, String>;
}

/// The app's own entry in the list of programs Windows starts at login.
pub struct LoginEntry {
    name: String,
    /// `None` when the running app could not tell where it is.
    exe: Option<PathBuf>,
}

impl LoginEntry {
    /// `name` is the entry's name in the registry and in Task Manager's
    /// startup list; `exe` is the app to launch.
    pub fn new(name: impl Into<String>, exe: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            exe: Some(exe.into()),
        }
    }

    /// The entry that launches the app that is running now.
    pub fn for_running_app(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            exe: std::env::current_exe()
                .inspect_err(|e| log::warn!("could not find the app's own exe: {e}"))
                .ok(),
        }
    }
}

impl StartWithWindows for LoginEntry {
    fn is_enabled(&self) -> Result<bool, String> {
        platform::login_command(&self.name)
            .map(|command| command.is_some())
            .map_err(|e| format!("Could not read the startup entry: {e}"))
    }

    fn set_enabled(&self, enabled: bool) -> Result<bool, String> {
        let exe = self.exe.as_deref().ok_or("Could not find the app.")?;
        let command = enabled.then(|| login_command(exe));
        platform::set_login_command(&self.name, command.as_deref())
            .map_err(|e| format!("Could not change the startup entry: {e}"))?;
        log::info!(
            "start with Windows {}",
            if enabled { "turned on" } else { "turned off" }
        );
        self.is_enabled()
    }
}

/// The command Windows runs at login. The exe is quoted, so a path with a
/// space in it is not cut at the space.
fn login_command(exe: &Path) -> String {
    format!("\"{}\" {LAUNCHED_AT_LOGIN_FLAG}", exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::starts_hidden;

    #[test]
    fn the_login_command_starts_the_app_hidden_from_a_path_with_spaces() {
        let command = login_command(Path::new(r"C:\Program Files\Recorder\recorder.exe"));
        assert_eq!(
            command,
            r#""C:\Program Files\Recorder\recorder.exe" --launched-at-login"#
        );
        // What Windows passes on after the quoted exe is the flag alone.
        let arguments = command.rsplit("\" ").next().unwrap().split(' ');
        assert!(starts_hidden(arguments, false, false));
    }
}
