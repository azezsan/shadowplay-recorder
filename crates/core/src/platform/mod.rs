//! The only code that calls the operating system directly: finding the game
//! process, describing the app in front, moving the game's window to the
//! foreground, locating Steam, naming the Windows version, reading a disk's
//! free space, a file's hidden mark, the Recycle Bin, keeping the PC awake,
//! counting its wakes from sleep, the signs of other recorders, running a
//! command with
//! administrator rights, the command Windows runs at login, listing the
//! windows that are open, the time of day where the PC is, the keys that
//! are down with the hotkeys Windows reports, the controller buttons that
//! are down, and what Windows knows about
//! sound: its recording devices, the apps playing sound and the apps with
//! a window, and what it knows about cloud folders: OneDrive's accounts,
//! the built-in disks' names, and whether a file's content is on the PC.
//! Also a file put on the clipboard, and a file dragged out of the window
//! into another app.
//! For Send to phone: the PC's network adapters, and leaving a window out
//! of screen captures.
//!
//! `windows` is the real implementation. `other` answers "not available" so
//! the workspace builds and tests on macOS and Linux.

use std::io;
use std::path::{Path, PathBuf};

use crate::game::GameIdentity;
use crate::recognise::{AppFiles, FrontApp};
use crate::session::GameWindow;
use crate::sound::SoundDevice;

#[cfg(windows)]
#[path = "windows.rs"]
mod imp;

#[cfg(not(windows))]
#[path = "other.rs"]
mod imp;

// The clipboard, for copying a picture with its file (#41).
#[cfg(windows)]
mod windows_clipboard;

/// True if a process with this executable name exists (case-insensitive).
pub fn is_process_running(name: &str) -> bool {
    imp::is_process_running(name)
}

/// The app whose window is in front. `None` when no window is, or its
/// process cannot be told.
pub fn front_app() -> Option<FrontApp> {
    imp::front_app()
}

/// The process id and the window class of the window in front. OBS names
/// a window by its class, among other things.
pub fn front_window_class() -> Option<(u32, String)> {
    imp::front_window_class()
}

/// True if this process may open the process `pid` the way OBS's game
/// capture has to before it can attach. False for a game run as
/// administrator or guarded by anti-cheat, and for a process that is gone.
pub fn process_can_be_opened(pid: u32) -> bool {
    imp::process_can_be_opened(pid)
}

/// What the files of the exe at `path` say about it: its product name, the
/// names beside it, and whether Windows lists it as a game. See
/// `docs/apis/windows-games.md`.
pub fn app_files(path: &str) -> AppFiles {
    imp::app_files(path)
}

/// Where Windows is installed, such as `C:\Windows`.
pub fn windows_folder() -> Option<String> {
    imp::windows_folder()
}

/// The Windows version in words, such as
/// `Windows 11 Professional 24H2 (build 26100.2314)`, for the report.
pub fn system_version() -> String {
    imp::system_version()
}

/// Where Steam is installed.
pub fn steam_root() -> Option<PathBuf> {
    imp::steam_root()
}

/// Keeps a console program started by the app from opening a console
/// window of its own.
pub fn hide_console(process: &mut std::process::Command) {
    imp::hide_console(process);
}

/// A window that is open, of the kind Alt+Tab shows: visible, with a title
/// and no owner, so not a dialog, a menu or a tool window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenWindow {
    /// Windows's own number for the window, which tells two windows of one
    /// app apart.
    pub id: u64,
    pub pid: u32,
    /// The exe's file name, such as `notepad.exe`.
    pub exe: String,
    pub title: String,
    /// The window's class, which OBS needs to name a window.
    pub class: String,
    pub minimised: bool,
    /// It is the window in front, or a dialog of its is.
    pub in_front: bool,
}

/// Every window that is open, from the front one back.
pub fn open_windows() -> Vec<OpenWindow> {
    imp::open_windows()
}

/// The size and free space of a disk, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSpace {
    /// Free space this user may write to.
    pub free: u64,
    pub total: u64,
}

/// The disk holding `path`, which must exist.
pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    imp::disk_space(path)
}

/// True if the system marks the file as hidden. A name that starts with a
/// dot is hidden everywhere and is not this function's business.
pub fn is_hidden(file: &std::fs::Metadata) -> bool {
    imp::is_hidden(file)
}

/// Why the Recycle Bin did not take a file. In every case the file is
/// still where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinError {
    /// Another program holds the file open.
    InUse,
    /// The bin will not take this file: it is too big for the bin, or its
    /// disk has none. Only deleting it for good would remove it.
    Refused,
    Failed(String),
}

/// Moves `file` to the Recycle Bin. It never deletes a file for good: a
/// file the bin will not take is [`BinError::Refused`] and left alone. May
/// take a moment, so call it off the main thread.
pub fn recycle(file: &Path) -> Result<(), BinError> {
    imp::recycle(file)
}

/// True if a file operation failed because another program holds the file
/// open.
pub fn is_in_use(error: &io::Error) -> bool {
    imp::is_in_use(error)
}

/// Keeps the PC from going to sleep or turning its screen off, or lets it
/// again. Windows holds this for the calling thread, so both calls must
/// come from the same one.
pub fn keep_awake(awake: bool) {
    imp::keep_awake(awake);
}

/// How many times the PC woke from sleep since this was first asked. The
/// first call starts the counting, so call it once early.
pub fn wakes_from_sleep() -> u32 {
    imp::wakes_from_sleep()
}

/// Whether Game Bar is set to record in the background while a game is
/// played. See `docs/apis/other-recorders.md`.
pub fn game_bar_records_in_background() -> bool {
    imp::game_bar_records_in_background()
}

/// Whether ShadowPlay's Instant Replay is switched on. See
/// `docs/apis/other-recorders.md`.
pub fn shadowplay_instant_replay_is_on() -> bool {
    imp::shadowplay_instant_replay_is_on()
}

/// The main screen: its size in real pixels and its refresh rate. `None`
/// when Windows does not say.
pub fn main_screen() -> Option<crate::quality::Screen> {
    imp::main_screen()
}

/// The graphics drivers installed and their versions, as one text. It
/// changes when a driver is updated. Empty when it cannot be read.
pub fn graphics_drivers() -> String {
    imp::graphics_drivers()
}

/// When the PC was started, in seconds since 1970. Two readings can differ
/// by a second or two.
pub fn pc_started() -> u64 {
    imp::pc_started()
}

/// The command Windows runs under `name` when this user logs in. `None` when
/// there is none, or Task Manager's startup list has it switched off.
pub fn login_command(name: &str) -> io::Result<Option<String>> {
    imp::login_command(name)
}

/// Sets the command Windows runs under `name` when this user logs in, or
/// removes it. Setting it also switches it back on in Task Manager's list.
pub fn set_login_command(name: &str, command: Option<&str>) -> io::Result<()> {
    imp::set_login_command(name, command)
}

/// Why a program could not be run with administrator rights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElevationError {
    /// The user said no to the Windows consent prompt.
    Declined,
    Failed(String),
}

/// Runs a program with administrator rights, showing the Windows consent
/// prompt, and waits for it. Returns its exit code.
pub fn run_elevated(program: &Path, arguments: &str) -> Result<u32, ElevationError> {
    imp::run_elevated(program, arguments)
}

/// The main window of the game being followed, found by executable name.
/// Before any game is followed there is no window.
#[derive(Default)]
pub struct ProcessWindow {
    process: String,
}

impl GameWindow for ProcessWindow {
    fn follow(&mut self, game: &GameIdentity) {
        self.process = game.process.to_string();
    }

    fn focus(&mut self) -> bool {
        let focused = imp::focus_process(&self.process);
        if !focused {
            log::warn!("could not bring {} to the foreground", self.process);
        }
        focused
    }

    fn is_foreground(&self) -> bool {
        imp::is_foreground(&self.process)
    }
}

/// The recording devices that are plugged in and switched on. Empty when
/// Windows cannot be asked.
pub fn microphones() -> Vec<SoundDevice> {
    imp::microphones()
}

/// The executable names, in lower case, of the apps with a sound session
/// on the default output device: those playing sound now or holding the
/// device open to. Windows's own sounds belong to no app and are not here.
pub fn apps_playing_sound() -> Vec<String> {
    imp::apps_playing_sound()
}

/// The executable names, in lower case, of the apps with a visible
/// top-level window. An app closed to the tray has none.
pub fn apps_with_a_window() -> Vec<String> {
    imp::apps_with_a_window()
}

/// A date and time of day as the PC's clock shows it, in its own time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl LocalTime {
    /// As a file name can hold it: `2026-12-10 14.03.22`.
    pub fn for_file_name(&self) -> String {
        let Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        } = self;
        format!("{year:04}-{month:02}-{day:02} {hour:02}.{minute:02}.{second:02}")
    }
}

/// What the PC's clock shows now. Off Windows it is the time in UTC.
pub fn local_now() -> LocalTime {
    imp::local_now()
}

/// The real keyboard and mouse, for hearing the hotkeys. Windows reports a
/// registered hotkey to the thread that registered it, so one thread must
/// make every call. Off Windows no key is ever down.
#[derive(Default)]
pub struct Keys;

impl crate::hotkeys::Keyboard for Keys {
    fn is_down(&self, virtual_key: u16) -> bool {
        imp::key_is_down(virtual_key)
    }

    fn register(&mut self, id: i32, key: crate::hotkeys::Key) -> bool {
        imp::register_hotkey(id, key)
    }

    fn unregister(&mut self, id: i32) {
        imp::unregister_hotkey(id);
    }

    fn pressed(&mut self) -> Vec<i32> {
        imp::pressed_hotkeys()
    }
}

// Cloud folders (#47). See `docs/apis/cloud-folders.md`.

/// The folders of the accounts OneDrive is signed into, as its registry
/// key lists them. Empty off Windows.
pub fn onedrive_account_folders() -> Vec<PathBuf> {
    imp::onedrive_account_folders()
}

/// The built-in disks with the names they were given. Empty off Windows.
pub fn fixed_drives() -> Vec<crate::cloud::Drive> {
    imp::fixed_drives()
}

/// Where the content of a file in a cloud folder is, from its attributes.
/// The file is not opened. Off Windows every file is here.
pub fn cloud_presence(file: &Path) -> crate::cloud::Presence {
    imp::cloud_presence(file)
}

/// Asks the cloud provider to free `file`'s local copy once it is
/// uploaded, as Explorer's "Free up space" does.
pub fn free_up_cloud_file(file: &Path) -> io::Result<()> {
    imp::free_up_cloud_file(file)
}

/// Takes back [`free_up_cloud_file`], so that a file about to be
/// downloaded is not freed again at once.
pub fn keep_cloud_file_here(file: &Path) -> io::Result<()> {
    imp::keep_cloud_file_here(file)
}

// Sharing (#49).

/// Puts `file` on the clipboard as a file, as copying it in Explorer
/// does, so that it can be pasted into a chat or a folder. An error means
/// the clipboard did not take it. Off Windows and macOS there is no
/// clipboard to put a file on.
pub fn copy_file_to_clipboard(file: &Path) -> io::Result<()> {
    imp::copy_file_to_clipboard(file)
}

// Instant replay (#81).
/// The PC's memory, all of it and what is free now. `None` where it cannot
/// be read, which is everywhere but Windows.
pub fn memory() -> Option<crate::instant_replay::Memory> {
    imp::memory()
}

// HDR recordings (#88).

/// A screen in Windows HDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HdrScreen {
    /// How bright Windows draws normal white on it, in nits: the "SDR
    /// content brightness" slider.
    pub sdr_white_nits: u32,
}

/// What Windows takes for normal white on an HDR screen when it does not
/// say, in nits: the slider's lowest.
pub const SDR_WHITE_NITS: u32 = 80;

/// The main screen's HDR, or `None` when it is not in Windows HDR ("Use
/// HDR" is off, or the screen cannot show it) or Windows does not say.
pub fn main_screen_hdr() -> Option<HdrScreen> {
    imp::main_screen_hdr()
}

/// Whether what Windows says about a screen's colours means it is in HDR.
/// `active_mode` is the newer answer (Windows 11 24H2): 0 normal, 1 wide
/// colours, 2 HDR. `flags` is the older one, whose second bit says advanced
/// colour is on and whose fourth that it is forced off. The older one is on
/// for wide colours too, so the newer one is believed when there is one.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn colours_mean_hdr(active_mode: Option<u32>, flags: u32) -> bool {
    const ENABLED: u32 = 1 << 1;
    const FORCED_OFF: u32 = 1 << 3;
    match active_mode {
        Some(mode) => mode == 2,
        None => flags & ENABLED != 0 && flags & FORCED_OFF == 0,
    }
}

/// Windows's number for normal white on an HDR screen, in nits: it counts
/// in thousandths of 80 nits.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn sdr_white_nits(level: u32) -> u32 {
    match level {
        0 => SDR_WHITE_NITS,
        level => (u64::from(level) * 80 / 1000).clamp(80, 480) as u32,
    }
}

#[cfg(test)]
mod hdr_tests {
    use super::*;

    #[test]
    fn a_screen_is_in_hdr_when_windows_says_its_colour_mode_is_hdr() {
        // (the newer answer, the older flags, in HDR)
        let table = [
            (Some(2), 0b0011, true),
            // Wide colours on a normal screen switch the older flag on too.
            (Some(1), 0b0011, false),
            (Some(0), 0b0001, false),
            // An older Windows: supported and on.
            (None, 0b0011, true),
            // Supported and off, as most HDR screens are left.
            (None, 0b0001, false),
            (None, 0b0000, false),
            // On and forced off.
            (None, 0b1011, false),
        ];
        for (active_mode, flags, in_hdr) in table {
            assert_eq!(
                colours_mean_hdr(active_mode, flags),
                in_hdr,
                "{active_mode:?} {flags:#06b}"
            );
        }
    }

    #[test]
    fn normal_white_is_counted_in_thousandths_of_80_nits() {
        assert_eq!(sdr_white_nits(1000), 80);
        assert_eq!(sdr_white_nits(2500), 200);
        assert_eq!(sdr_white_nits(6000), 480);
        // Not said, and out of the slider's range.
        assert_eq!(sdr_white_nits(0), 80);
        assert_eq!(sdr_white_nits(500), 80);
        assert_eq!(sdr_white_nits(90_000), 480);
    }
}

// Send to phone (#51).

/// The PC's network adapters with their IPv4 addresses, for finding the
/// address a phone on the home network can reach
/// (`share::phone::home_address`).
pub fn network_adapters() -> Vec<crate::share::phone::Adapter> {
    imp::network_adapters()
}

/// Leaves the window with this handle (an `HWND`) out of screen captures
/// and recordings, or puts it back: it shows as nothing there. False
/// when it could not be done, as on every system but Windows.
pub fn hide_window_from_capture(window: isize, hidden: bool) -> bool {
    imp::hide_window_from_capture(window, hidden)
}

/// The real controllers, for hearing the controller combinations: the four
/// places XInput has. Off Windows there is never a controller.
#[derive(Default)]
pub struct Controllers;

impl crate::controller::Pads for Controllers {
    fn buttons(&mut self, slot: usize) -> Option<crate::controller::Buttons> {
        let (buttons, left_trigger, right_trigger) = imp::controller_state(slot)?;
        Some(crate::controller::Buttons::from_xinput(
            buttons,
            left_trigger,
            right_trigger,
        ))
    }
}

// Look back (#89).

/// A window on the screen, as Windows names it (its `HWND`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenWindow(pub isize);

/// Whether the app in front fills the screen in exclusive full screen,
/// where no other window can show over it. Windows says so itself
/// (`SHQueryUserNotificationState`). Never off Windows.
pub fn exclusive_full_screen() -> bool {
    imp::exclusive_full_screen()
}

/// The window that has the keyboard now. `None` when none has, and off
/// Windows.
pub fn window_in_front() -> Option<ScreenWindow> {
    imp::window_in_front()
}

/// Hands the keyboard and mouse to `window` and brings it to the front.
/// Returns whether it is in front afterwards.
pub fn bring_to_front(window: ScreenWindow) -> bool {
    imp::bring_to_front(window)
}

// Sharing: a file dragged into another app (#50).

/// Starts the system's drag of `file`, with the mouse button that is
/// down, and returns when the user has let go: `true` if another app took
/// the file, `false` if the drag was given up. The app it is dropped on
/// gets a copy; the file stays. See `docs/apis/drag-out.md`.
///
/// Call it on the thread that owns the window, while the button is still
/// down. It does not return until the drag is over. Off Windows there is
/// no such drag.
pub fn drag_file_out(file: &Path) -> io::Result<bool> {
    imp::drag_file_out(file)
}

// The picture viewer (#41).

/// Puts a picture on the clipboard together with its file (#41), so that
/// it can be pasted where pictures go and where files go. `bgra` is the
/// picture as `width * height` pixels, rows from the top, and `png` the
/// same picture as a PNG file's bytes. GPUI's clipboard carries no file on
/// Windows, which is why this is here. Off Windows it answers
/// `Unsupported`, and the caller uses the window's own clipboard.
pub fn copy_picture(
    file: &Path,
    width: u32,
    height: u32,
    bgra: &[u8],
    png: &[u8],
) -> io::Result<()> {
    #[cfg(windows)]
    return windows_clipboard::copy_picture(file, width, height, bgra, png);
    #[cfg(not(windows))]
    {
        let _ = (file, width, height, bgra, png);
        Err(io::ErrorKind::Unsupported.into())
    }
}

// Export options (#63).

#[cfg(windows)]
mod windows_media_foundation;

/// Starts Windows's Media Foundation once more, never to be shut down by
/// the app. Run before each of FFmpeg's Media Foundation encoders opens
/// (`recorder_media::encoders::before_media_foundation`), it keeps Media
/// Foundation from shutting down while another encoder opens or runs: that
/// shutdown deadlocks. Off Windows nothing happens.
pub fn hold_media_foundation() {
    #[cfg(windows)]
    windows_media_foundation::hold();
}

#[cfg(windows)]
mod windows_priority;

/// Work that gives way to everything else on the PC, a game above all: it
/// runs below normal priority from [`BelowNormal::begin`] until this is
/// dropped. Begin and drop it on the thread that does the work.
///
/// Windows starts every new thread at normal priority, so after the work
/// has started threads of its own (FFmpeg's decoders and encoders do),
/// call [`BelowNormal::lower_new_threads`]. Off Windows nothing changes.
pub struct BelowNormal {
    #[cfg(windows)]
    lowered: windows_priority::Lowered,
}

impl BelowNormal {
    pub fn begin() -> Self {
        Self {
            #[cfg(windows)]
            lowered: windows_priority::Lowered::begin(),
        }
    }

    /// Lowers every thread of the app that started since the work began,
    /// or since this was last called. Call it right after the work opened
    /// what starts threads: a thread another part of the app started in
    /// the same moment is lowered with them.
    pub fn lower_new_threads(&mut self) {
        #[cfg(windows)]
        self.lowered.lower_new_threads();
    }
}

/// Whether the calling thread runs below normal priority. Always `false`
/// off Windows.
pub fn is_below_normal() -> bool {
    #[cfg(windows)]
    return windows_priority::is_below_normal();
    #[cfg(not(windows))]
    false
}

// Instant replay on disk (#82).

/// Wraps `secret` so that only the Windows account this runs as can
/// unwrap it, on this PC (Windows's data protection). Everywhere but
/// Windows it refuses: there is nothing that would protect it.
pub fn protect_for_account(secret: &[u8]) -> io::Result<Vec<u8>> {
    imp::protect_for_account(secret)
}

/// What [`protect_for_account`] wrapped, for the account that wrapped it.
pub fn unprotect_for_account(wrapped: &[u8]) -> io::Result<Vec<u8>> {
    imp::unprotect_for_account(wrapped)
}

/// Whether the disk whose root is `root` (`C:\\`) is an SSD. `None` when
/// the disk does not say.
pub fn is_ssd(root: &Path) -> Option<bool> {
    imp::is_ssd(root)
}

/// Marks `folder` hidden, so that Explorer does not show it.
pub fn hide(folder: &Path) -> io::Result<()> {
    imp::hide(folder)
}

/// Lowers the priority of the thread this is called on, for work that
/// must not take time from a game.
pub fn lower_thread_priority() {
    imp::lower_thread_priority();
}
