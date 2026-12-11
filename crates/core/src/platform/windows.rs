use std::cell::Cell;
use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig,
};
use windows::Win32::Foundation::{
    CloseHandle, E_ABORT, ERROR_CANCELLED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
    ERROR_SUCCESS, HWND, LPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAGS_AND_ATTRIBUTES, FindClose, FindFirstFileW, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetFileAttributesW, GetFileVersionInfoSizeW, GetFileVersionInfoW, GetLogicalDrives,
    GetVolumeInformationW, SetFileAttributesW, VerQueryValueW, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    PowerRegisterSuspendResumeNotification, SetThreadExecutionState,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, GetExitCodeProcess, INFINITE, OpenProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SEE_MASK_NOCLOSEPROCESS, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, ShellExecuteExW,
    TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GA_ROOTOWNER, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_HIDE, SW_RESTORE, SetForegroundWindow,
    ShowWindow, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HRESULT, PCWSTR, PWSTR, Ref, implement, w};

use super::{BinError, DiskSpace, ElevationError, OpenWindow};
use crate::recognise::{AppFiles, FrontApp};

#[path = "windows_sound.rs"]
mod sound;
pub use sound::{apps_playing_sound, apps_with_a_window, microphones};

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

/// The text in `buffer` up to its first NUL.
fn text(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

/// Ids of every process with this executable name.
fn process_ids(name: &str) -> Vec<u32> {
    processes()
        .into_iter()
        .filter(|(_, exe)| exe.eq_ignore_ascii_case(name))
        .map(|(id, _)| id)
        .collect()
}

/// Every process: its id and executable name.
fn processes() -> Vec<(u32, String)> {
    let mut found = Vec::new();
    // SAFETY: the snapshot handle is valid until closed, and `entry` has its
    // size set as the API requires.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            found.push((entry.th32ProcessID, text(&entry.szExeFile)));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

/// The full path of a process's exe. `None` for a process this one may not
/// open, which is usual for a game under anti-cheat.
fn process_path(id: u32) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: `buffer` is writable for `len` characters, and the handle is
    // closed before returning.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result.ok()?;
    }
    Some(String::from_utf16_lossy(buffer.get(..len as usize)?))
}

pub fn front_app() -> Option<FrontApp> {
    let mut pid = 0u32;
    let mut title = [0u16; 512];
    // SAFETY: plain queries on the foreground window; `pid` and `title` are
    // writable, and a window that has gone yields zeroes.
    let title_len = unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || GetWindowThreadProcessId(window, Some(&mut pid)) == 0 {
            return None;
        }
        GetWindowTextW(window, &mut title)
    };
    if pid == 0 {
        return None;
    }
    let path = process_path(pid);
    let exe = match &path {
        Some(path) => path.rsplit('\\').next()?.to_string(),
        None => processes().into_iter().find(|(id, _)| *id == pid)?.1,
    };
    let title = String::from_utf16_lossy(title.get(..usize::try_from(title_len).ok()?)?);
    Some(FrontApp {
        pid,
        exe,
        path,
        window_title: (!title.trim().is_empty()).then_some(title),
    })
}

pub fn front_window_class() -> Option<(u32, String)> {
    let mut pid = 0u32;
    let mut class = [0u16; 256];
    // SAFETY: plain queries on the foreground window; `pid` and `class` are
    // writable, and a window that has gone yields zeroes.
    let len = unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || GetWindowThreadProcessId(window, Some(&mut pid)) == 0 {
            return None;
        }
        GetClassNameW(window, &mut class)
    };
    let class = String::from_utf16_lossy(class.get(..usize::try_from(len).ok()?)?);
    (pid != 0 && !class.is_empty()).then_some((pid, class))
}

pub fn process_can_be_opened(pid: u32) -> bool {
    // The rights OBS's game capture asks for (`open_target_process` in its
    // `game-capture.c`): more than `process_path` needs, so a game run as
    // administrator has a path and still cannot be opened.
    // SAFETY: the handle is closed before returning.
    unsafe {
        match OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) {
            Ok(process) => {
                let _ = CloseHandle(process);
                true
            }
            Err(_) => false,
        }
    }
}

/// Notes every top-level window.
unsafe extern "system" fn note_window(window: HWND, param: LPARAM) -> BOOL {
    // SAFETY: `param` is the list passed to `EnumWindows` in `open_windows`,
    // which outlives the enumeration.
    let windows = unsafe { &mut *(param.0 as *mut Vec<HWND>) };
    windows.push(window);
    BOOL::from(true)
}

pub fn open_windows() -> Vec<OpenWindow> {
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: the callback only uses `windows` during this call.
    let listed = unsafe { EnumWindows(Some(note_window), LPARAM(&raw mut windows as isize)) };
    if listed.is_err() {
        return Vec::new();
    }
    // The window in front, or the one a dialog in front belongs to.
    // SAFETY: plain queries; no window in front yields a null handle.
    let front = unsafe {
        let front = GetForegroundWindow();
        match front.is_invalid() {
            true => front,
            false => GetAncestor(front, GA_ROOTOWNER),
        }
    };
    // Only looked up for a process whose path cannot be read.
    let mut names: Option<Vec<(u32, String)>> = None;
    let mut open = Vec::new();
    for window in windows {
        let mut pid = 0u32;
        let mut title = [0u16; 512];
        let mut class = [0u16; 256];
        let mut cloaked = 0u32;
        // SAFETY: plain queries on a window the enumeration gave; every
        // buffer is writable for the size passed, and a window that has
        // gone since yields zeroes.
        let (title_len, class_len, minimised) = unsafe {
            let shown = IsWindowVisible(window).as_bool()
                && GetWindow(window, GW_OWNER).is_err()
                && GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
                && GetWindowThreadProcessId(window, Some(&mut pid)) != 0;
            if !shown {
                continue;
            }
            // A cloaked window is one Windows keeps hidden: a suspended
            // Store app, or a window on another virtual desktop.
            let _ = DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
            (
                GetWindowTextW(window, &mut title),
                GetClassNameW(window, &mut class),
                IsIconic(window).as_bool(),
            )
        };
        let text = |buffer: &[u16], len: i32| {
            String::from_utf16_lossy(&buffer[..usize::try_from(len).unwrap_or(0).min(buffer.len())])
        };
        let (title, class) = (text(&title, title_len), text(&class, class_len));
        if cloaked != 0 || pid == 0 || title.trim().is_empty() || class.is_empty() {
            continue;
        }
        let exe = match process_path(pid) {
            Some(path) => path.rsplit('\\').next().map(str::to_string),
            None => names
                .get_or_insert_with(processes)
                .iter()
                .find(|(id, _)| *id == pid)
                .map(|(_, exe)| exe.clone()),
        };
        let Some(exe) = exe else {
            continue;
        };
        open.push(OpenWindow {
            id: window.0 as usize as u64,
            pid,
            exe,
            title,
            class,
            minimised,
            in_front: window == front,
        });
    }
    open
}

pub fn app_files(path: &str) -> AppFiles {
    let beside = Path::new(path)
        .parent()
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    AppFiles {
        product_name: product_name(path),
        beside,
        windows_lists_it: windows_lists_game(path),
    }
}

/// One value from an exe's version details, as a pointer into `data` and a
/// length in the value's own units.
fn version_value(data: &[u8], key: PCWSTR) -> Option<(*const u16, usize)> {
    let mut value: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: `data` is a version block filled by `GetFileVersionInfoW`,
    // `key` is NUL-terminated, and both outputs are writable.
    let found = unsafe { VerQueryValueW(data.as_ptr().cast(), key, &mut value, &mut len) };
    (found.as_bool() && !value.is_null() && len > 0).then_some((value.cast::<u16>(), len as usize))
}

/// The product name in the exe's version details, in the first language
/// the exe lists.
fn product_name(path: &str) -> Option<String> {
    let file = wide(path);
    let file = PCWSTR(file.as_ptr());
    // SAFETY: `file` is NUL-terminated and outlives the calls, and `data`
    // is as long as the size asked for.
    let data = unsafe {
        let size = GetFileVersionInfoSizeW(file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(file, None, size, data.as_mut_ptr().cast()).ok()?;
        data
    };
    // The list of languages is pairs of 16-bit numbers: language, code page.
    let (languages, bytes) = version_value(&data, w!("\\VarFileInfo\\Translation"))?;
    if bytes < 4 {
        return None;
    }
    // SAFETY: the value is at least four bytes long, inside `data`, which a
    // byte buffer does not promise to align for u16.
    let (language, code_page) = unsafe {
        (
            languages.read_unaligned(),
            languages.add(1).read_unaligned(),
        )
    };
    let key = wide(format!(
        "\\StringFileInfo\\{language:04x}{code_page:04x}\\ProductName"
    ));
    let (name, chars) = version_value(&data, PCWSTR(key.as_ptr()))?;
    // SAFETY: a string value is `chars` 16-bit characters inside `data`.
    let name: Vec<u16> = unsafe { (0..chars).map(|i| name.add(i).read_unaligned()).collect() };
    let name = text(&name);
    (!name.trim().is_empty()).then_some(name)
}

/// True if Windows's own list of games has the exe at `path`: a key under
/// `GameConfigStore\Children` whose `MatchedExeFullPath` is it.
fn windows_lists_game(path: &str) -> bool {
    let mut children = HKEY::default();
    // SAFETY: `children` is writable, and is closed below once opened.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("System\\GameConfigStore\\Children"),
            None,
            KEY_READ,
            &mut children,
        )
    };
    if opened.is_err() {
        return false;
    }
    let mut listed = false;
    for index in 0.. {
        let mut child = [0u16; 256];
        let mut child_len = child.len() as u32;
        let mut exe = [0u16; 1024];
        let mut exe_bytes = size_of_val(&exe) as u32;
        // SAFETY: `child` is writable for `child_len` characters and comes
        // back NUL-terminated; `exe` is writable for `exe_bytes` bytes.
        let read = unsafe {
            let next = RegEnumKeyExW(
                children,
                index,
                Some(PWSTR(child.as_mut_ptr())),
                &mut child_len,
                None,
                None,
                None,
                None,
            );
            if next.is_err() {
                break;
            }
            RegGetValueW(
                children,
                PCWSTR(child.as_ptr()),
                w!("MatchedExeFullPath"),
                RRF_RT_REG_SZ,
                None,
                Some(exe.as_mut_ptr().cast::<c_void>()),
                Some(&mut exe_bytes),
            )
        };
        if read.is_ok() && text(&exe).eq_ignore_ascii_case(path) {
            listed = true;
            break;
        }
    }
    // SAFETY: `children` was opened above.
    let _ = unsafe { RegCloseKey(children) };
    listed
}

pub fn windows_folder() -> Option<String> {
    std::env::var("SystemRoot").ok().filter(|f| !f.is_empty())
}

pub fn is_process_running(name: &str) -> bool {
    !process_ids(name).is_empty()
}

pub fn steam_root() -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: `buffer` is writable for `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Valve\\Steam"),
            w!("SteamPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0)?;
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
    path.is_dir().then_some(path)
}

/// Where Windows keeps its own edition, release and build.
const WINDOWS_VERSION_KEY: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");

fn windows_version_text(name: PCWSTR) -> String {
    let mut buffer = [0u16; 256];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: `buffer` is writable for `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            WINDOWS_VERSION_KEY,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut bytes),
        )
    };
    if status.is_err() {
        return String::new();
    }
    text(&buffer)
}

pub fn system_version() -> String {
    let mut revision = 0u32;
    let mut bytes = size_of_val(&revision) as u32;
    // SAFETY: `revision` is writable for `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            WINDOWS_VERSION_KEY,
            w!("UBR"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut revision).cast::<c_void>()),
            Some(&mut bytes),
        )
    };
    crate::report::windows_version(
        &windows_version_text(w!("EditionID")),
        &windows_version_text(w!("DisplayVersion")),
        &windows_version_text(w!("CurrentBuild")),
        status.is_ok().then_some(revision),
    )
}

pub fn is_hidden(file: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    file.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    let path = wide(path);
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: `path` is NUL-terminated and outlives the call, and both
    // outputs are writable u64s.
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(path.as_ptr()),
            Some(&mut free),
            Some(&mut total),
            None,
        )
    }
    .ok()?;
    Some(DiskSpace { free, total })
}

/// How the shell is told to delete for [`recycle`]. Every flag is here on
/// purpose:
///
/// - `FOF_ALLOWUNDO` and `FOFX_RECYCLEONDELETE` ask for the Recycle Bin.
/// - `FOF_SILENT` and `FOF_NOERRORUI` keep the shell's progress and error
///   windows away; `FOFX_EARLYFAILURE` makes an error stop the operation.
/// - `FOF_NOCONFIRMATION` answers the shell's everyday "move this to the
///   Recycle Bin?" question, which the app does not ask either.
/// - `FOF_WANTNUKEWARNING` takes that answer back for the one question
///   that matters: a file about to be destroyed because the bin will not
///   take it. [`BinWatch`] refuses such a file before the shell gets that
///   far; should the shell ever get there all the same, it asks the user
///   itself and does not destroy the file in silence.
const RECYCLE_FLAGS: FILEOPERATION_FLAGS = FILEOPERATION_FLAGS(
    FOF_ALLOWUNDO.0
        | FOFX_RECYCLEONDELETE.0
        | FOF_SILENT.0
        | FOF_NOERRORUI.0
        | FOFX_EARLYFAILURE.0
        | FOF_NOCONFIRMATION.0
        | FOF_WANTNUKEWARNING.0,
);

/// What the shell said while it deleted one file.
#[derive(Default)]
struct BinAnswer {
    /// The shell was about to delete the file for good, and was stopped.
    refused: Cell<bool>,
    /// The shell's own result for the delete, once it has run.
    result: Cell<Option<HRESULT>>,
}

/// Watches the shell delete one file, and stops it when the file would not
/// go to the Recycle Bin.
#[implement(IFileOperationProgressSink)]
struct BinWatch(Rc<BinAnswer>);

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for BinWatch_Impl {
    fn PreDeleteItem(&self, dwflags: u32, _item: Ref<IShellItem>) -> windows::core::Result<()> {
        // The shell says here, before it touches the file, whether the
        // file is going to the bin. Without the flag it is about to be
        // destroyed: an error from this call cancels the delete.
        if dwflags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.0.refused.set(true);
            return Err(E_ABORT.into());
        }
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _dwflags: u32,
        _item: Ref<IShellItem>,
        hrdelete: HRESULT,
        in_bin: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.0.result.set(Some(hrdelete));
        if hrdelete.is_ok() && in_bin.is_null() {
            // The shell names the file's place in the bin here, and names
            // none for a file it destroyed. Nothing can undo that now; the
            // flags and the check above exist so this is never reached.
            log::error!("the shell deleted a file for good that was meant for the Recycle Bin");
        }
        Ok(())
    }

    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

pub fn is_in_use(error: &io::Error) -> bool {
    let code = error.raw_os_error().map(|code| code as u32);
    code == Some(ERROR_SHARING_VIOLATION.0) || code == Some(ERROR_LOCK_VIOLATION.0)
}

pub fn recycle(file: &Path) -> Result<(), BinError> {
    // A file another program holds open cannot be opened with no sharing.
    // Asked first, so that the shell is never started on such a file.
    let alone = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(file);
    match alone {
        Ok(opened) => drop(opened),
        Err(e) if is_in_use(&e) => return Err(BinError::InUse),
        Err(e) => return Err(BinError::Failed(e.to_string())),
    }
    // The shell's file operation needs a thread set up for it alone
    // (a single-threaded apartment), which no thread of the app is.
    let file = file.to_path_buf();
    let done = std::thread::spawn(move || {
        let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if let Err(e) = ready.ok() {
            return Err(BinError::Failed(e.message()));
        }
        let recycled = recycle_on_this_thread(&file);
        unsafe { CoUninitialize() };
        recycled
    });
    done.join()
        .unwrap_or_else(|_| Err(BinError::Failed("the Recycle Bin call crashed".into())))
}

fn recycle_on_this_thread(file: &Path) -> Result<(), BinError> {
    let failed = |e: windows::core::Error| BinError::Failed(e.message());
    let answer = Rc::new(BinAnswer::default());
    let watch: IFileOperationProgressSink = BinWatch(answer.clone()).into();
    let path = wide(file);
    let performed = unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(failed)?;
        operation.SetOperationFlags(RECYCLE_FLAGS).map_err(failed)?;
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).map_err(failed)?;
        operation.DeleteItem(&item, &watch).map_err(failed)?;
        operation.PerformOperations()
    };
    if answer.refused.get() {
        return Err(BinError::Refused);
    }
    // The file being gone is the proof, whatever the shell returned.
    if std::fs::symlink_metadata(file).is_err() {
        return Ok(());
    }
    let result = performed
        .err()
        .map(|e| e.code())
        .or(answer.result.get().filter(|result| result.is_err()));
    let in_use = [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION]
        .iter()
        .any(|held| result == Some(held.to_hresult()));
    Err(match result {
        Some(_) if in_use => BinError::InUse,
        Some(result) => BinError::Failed(result.message()),
        None => BinError::Failed("the Recycle Bin did not take the file".into()),
    })
}

pub fn keep_awake(awake: bool) {
    let state = match awake {
        true => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
        false => ES_CONTINUOUS,
    };
    // SAFETY: takes flags only. The state lasts until this thread changes
    // it or ends.
    if unsafe { SetThreadExecutionState(state) }.0 == 0 {
        log::warn!("Windows refused to change whether the PC is kept awake");
    }
}

pub fn run_elevated(program: &Path, arguments: &str) -> Result<u32, ElevationError> {
    let file = wide(program);
    let parameters = wide(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to outlive the call, and the
    // process handle it returns is closed below.
    unsafe {
        ShellExecuteExW(&mut info).map_err(|e| {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                ElevationError::Declined
            } else {
                ElevationError::Failed(e.message())
            }
        })?;
        if info.hProcess.is_invalid() {
            return Err(ElevationError::Failed(
                "the elevated process did not start".into(),
            ));
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        let result = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        result
            .map(|()| code)
            .map_err(|e| ElevationError::Failed(e.message()))
    }
}

struct WindowSearch {
    process_ids: Vec<u32>,
    found: Option<HWND>,
}

/// Stops at the first visible, titled top-level window owned by one of the
/// wanted processes. Source 2 also creates untitled helper windows.
unsafe extern "system" fn visit_window(window: HWND, param: LPARAM) -> BOOL {
    // SAFETY: `param` is the `WindowSearch` passed to `EnumWindows` below,
    // which outlives the enumeration.
    let search = unsafe { &mut *(param.0 as *mut WindowSearch) };
    let mut owner = 0u32;
    // SAFETY: `window` comes from the enumeration and `owner` is writable.
    let wanted = unsafe {
        IsWindowVisible(window).as_bool()
            && GetWindowThreadProcessId(window, Some(&mut owner)) != 0
            && search.process_ids.contains(&owner)
            && GetWindowTextLengthW(window) > 0
    };
    if wanted {
        search.found = Some(window);
    }
    BOOL::from(!wanted)
}

fn find_window(name: &str) -> Option<HWND> {
    let mut search = WindowSearch {
        process_ids: process_ids(name),
        found: None,
    };
    if search.process_ids.is_empty() {
        return None;
    }
    // SAFETY: the callback only uses `search` during this call. The result is
    // an error when the callback stops the enumeration early, which is the
    // success case here.
    let _ = unsafe { EnumWindows(Some(visit_window), LPARAM(&raw mut search as isize)) };
    search.found
}

pub fn is_foreground(name: &str) -> bool {
    let mut owner = 0u32;
    // SAFETY: plain queries; a null foreground window yields thread id 0.
    let has_owner = unsafe {
        let foreground = GetForegroundWindow();
        !foreground.is_invalid() && GetWindowThreadProcessId(foreground, Some(&mut owner)) != 0
    };
    has_owner && process_ids(name).contains(&owner)
}

pub fn focus_process(name: &str) -> bool {
    let Some(window) = find_window(name) else {
        return false;
    };
    // Windows only grants the foreground to the thread that owns the current
    // foreground window, or one with recent input. Attaching this thread's
    // input queue to that thread makes the request count as coming from it.
    // SAFETY: all handles come from the system during this call, and the
    // input queues are detached again before returning.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let foreground = GetForegroundWindow();
        let this_thread = GetCurrentThreadId();
        let foreground_thread = GetWindowThreadProcessId(foreground, None);
        let attached = foreground_thread != 0
            && foreground_thread != this_thread
            && AttachThreadInput(this_thread, foreground_thread, true).as_bool();
        let _ = BringWindowToTop(window);
        let _ = SetForegroundWindow(window);
        if attached {
            let _ = AttachThreadInput(this_thread, foreground_thread, false);
        }
        GetForegroundWindow() == window
    }
}

pub fn hide_console(process: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;

    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    process.creation_flags(CREATE_NO_WINDOW.0);
}

/// The commands Windows runs when this user logs in, by name.
const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
/// Task Manager's startup list: a value here can switch a `Run` entry off
/// without removing it.
const STARTUP_APPROVED_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// What Task Manager writes for an entry that is switched on.
const STARTUP_APPROVED: [u8; 12] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// `Ok(None)` when the key or value a registry call asked for is not there.
fn if_present<T>(result: windows_registry::Result<T>) -> io::Result<Option<T>> {
    // ERROR_FILE_NOT_FOUND as an HRESULT.
    const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code().0 == NOT_FOUND => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn main_screen() -> Option<crate::quality::Screen> {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: `mode` is a DEVMODEW with its size set, as the API requires.
    // No device name asks for the main screen.
    let read = unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
    if !read.as_bool() || mode.dmPelsWidth == 0 || mode.dmPelsHeight == 0 {
        return None;
    }
    Some(crate::quality::Screen {
        width: mode.dmPelsWidth,
        height: mode.dmPelsHeight,
        // Windows gives 0 or 1 for "the screen's own rate".
        refresh: match mode.dmDisplayFrequency {
            0 | 1 => crate::quality::Screen::ASSUMED.refresh,
            rate => rate,
        },
    })
}

/// Where Windows keeps one key per display adapter.
const DISPLAY_ADAPTERS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

pub fn graphics_drivers() -> String {
    use windows_registry::LOCAL_MACHINE;

    let Ok(adapters) = LOCAL_MACHINE.open(DISPLAY_ADAPTERS_KEY) else {
        return String::new();
    };
    let Ok(names) = adapters.keys() else {
        return String::new();
    };
    let mut drivers: Vec<String> = names
        .filter_map(|name| adapters.open(name).ok())
        .filter_map(|adapter| {
            let version = adapter.get_string("DriverVersion").ok()?;
            let card = adapter.get_string("DriverDesc").unwrap_or_default();
            Some(format!("{card} {version}"))
        })
        .collect();
    drivers.sort();
    drivers.join("; ")
}

pub fn pc_started() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    // SAFETY: takes no arguments and cannot fail.
    let up_for = unsafe { GetTickCount64() } / 1000;
    now.saturating_sub(up_for)
}

pub fn login_command(name: &str) -> io::Result<Option<String>> {
    use windows_registry::CURRENT_USER;

    let run = CURRENT_USER
        .open(RUN_KEY)
        .and_then(|key| key.get_string(name));
    let Some(command) = if_present(run)? else {
        return Ok(None);
    };
    let approved = CURRENT_USER
        .open(STARTUP_APPROVED_KEY)
        .and_then(|key| key.get_value(name));
    // Switched on unless Task Manager wrote a time it was switched off at,
    // which is the last eight bytes.
    let switched_off = if_present(approved)?.is_some_and(|value| {
        let bytes: &[u8] = &value;
        bytes.len() >= 8 && bytes[bytes.len() - 8..].iter().any(|&byte| byte != 0)
    });
    Ok((!switched_off).then_some(command))
}

pub fn set_login_command(name: &str, command: Option<&str>) -> io::Result<()> {
    use windows_registry::{CURRENT_USER, Type};

    let Some(command) = command else {
        let removed = CURRENT_USER
            .options()
            .write()
            .open(RUN_KEY)
            .and_then(|key| key.remove_value(name));
        return if_present(removed).map(|_| ());
    };
    CURRENT_USER.create(RUN_KEY)?.set_string(name, command)?;
    let approved = CURRENT_USER.options().write().open(STARTUP_APPROVED_KEY);
    if let Some(key) = if_present(approved)? {
        key.set_bytes(name, Type::Bytes, &STARTUP_APPROVED)?;
    }
    Ok(())
}

/// How many wakes from sleep Windows has told the app of.
static WAKES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Called by Windows, on a thread of its own, for each power event.
unsafe extern "system" fn power_event(_context: *const c_void, kind: u32, _: *const c_void) -> u32 {
    // Sent on every wake, whether or not a person caused it.
    if kind == windows::Win32::UI::WindowsAndMessaging::PBT_APMRESUMEAUTOMATIC {
        WAKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    0
}

pub fn wakes_from_sleep() -> u32 {
    use std::sync::Once;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK;

    static ASKED: Once = Once::new();
    ASKED.call_once(|| {
        // Windows keeps the pointer for as long as the app runs.
        let subscription = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_event),
            Context: std::ptr::null_mut(),
        }));
        let mut registration: *mut c_void = std::ptr::null_mut();
        // With DEVICE_NOTIFY_CALLBACK the "recipient" is the subscription.
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                HANDLE(std::ptr::from_mut(subscription).cast()),
                &mut registration,
            )
        };
        if result.is_err() {
            log::warn!("Windows will not say when the PC wakes from sleep: {result:?}");
        }
    });
    WAKES.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn game_bar_records_in_background() -> bool {
    use windows_registry::CURRENT_USER;

    let captures = CURRENT_USER.open("Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR");
    let on = |name: &str| {
        captures
            .as_ref()
            .ok()
            .and_then(|key| key.get_u32(name).ok())
    };
    // Background recording is its own switch, under the switch for
    // recording at all, which is on unless set otherwise.
    on("HistoricalCaptureEnabled") == Some(1) && on("AppCaptureEnabled") != Some(0)
}

pub fn shadowplay_instant_replay_is_on() -> bool {
    use windows_registry::CURRENT_USER;

    CURRENT_USER
        .open("Software\\NVIDIA Corporation\\Global\\ShadowPlay\\NVSPCAPS")
        .and_then(|key| key.get_value("{1B1D3DAA-601D-49E5-8508-81736CA28C6D}"))
        .is_ok_and(|value| value.first().is_some_and(|on| *on != 0))
}

pub fn local_now() -> super::LocalTime {
    // SAFETY: takes nothing and returns the time by value.
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    super::LocalTime {
        year: now.wYear.into(),
        month: now.wMonth.into(),
        day: now.wDay.into(),
        hour: now.wHour.into(),
        minute: now.wMinute.into(),
        second: now.wSecond.into(),
    }
}

/// Whether the key or mouse button is down, whichever program has the
/// keyboard. Windows hides the keys from a program that is not run as
/// administrator while one that is has the keyboard; a registered hotkey is
/// still reported then.
pub fn key_is_down(virtual_key: u16) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    // SAFETY: takes a key code only. The top bit says the key is down.
    unsafe { GetAsyncKeyState(i32::from(virtual_key)) < 0 }
}

/// Registers a hotkey for the calling thread, with no window: Windows posts
/// its presses to the thread's own message queue, where `pressed_hotkeys`
/// reads them. A key held down is reported once.
pub fn register_hotkey(id: i32, key: crate::hotkeys::Key) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    };

    let mut held = MOD_NOREPEAT;
    for (is_held, modifier) in [
        (key.ctrl, MOD_CONTROL),
        (key.alt, MOD_ALT),
        (key.shift, MOD_SHIFT),
        (key.win, MOD_WIN),
    ] {
        if is_held {
            held |= modifier;
        }
    }
    // SAFETY: takes values only.
    unsafe { RegisterHotKey(None, id, held, u32::from(key.code.virtual_key())) }.is_ok()
}

pub fn unregister_hotkey(id: i32) {
    use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;

    // SAFETY: takes values only. Failing means it was not registered.
    let _ = unsafe { UnregisterHotKey(None, id) };
}

/// The ids of the calling thread's registered hotkeys pressed since the
/// last call.
pub fn pressed_hotkeys() -> Vec<i32> {
    use windows::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY};

    // A window of -1 asks for the thread's own messages only, which is
    // where a hotkey registered without a window is posted.
    let own_messages = HWND(-1isize as *mut c_void);
    let mut pressed = Vec::new();
    let mut message = MSG::default();
    // SAFETY: `message` is a valid place to write one message, and nothing
    // is kept of it after the call.
    while unsafe {
        PeekMessageW(
            &mut message,
            Some(own_messages),
            WM_HOTKEY,
            WM_HOTKEY,
            PM_REMOVE,
        )
    }
    .as_bool()
    {
        // A hotkey message carries its id as the first parameter.
        pressed.push(i32::try_from(message.wParam.0).unwrap_or(0));
    }
    pressed
}

// Cloud folders (#47). What is relied on is in `docs/apis/cloud-folders.md`.

pub fn onedrive_account_folders() -> Vec<PathBuf> {
    use windows_registry::CURRENT_USER;

    let Ok(accounts) = CURRENT_USER.open("Software\\Microsoft\\OneDrive\\Accounts") else {
        return Vec::new();
    };
    let Ok(names) = accounts.keys() else {
        return Vec::new();
    };
    names
        .filter_map(|name| accounts.open(name).ok())
        .filter_map(|account| account.get_string("UserFolder").ok())
        .filter(|folder| !folder.trim().is_empty())
        .map(PathBuf::from)
        .collect()
}

pub fn fixed_drives() -> Vec<crate::cloud::Drive> {
    /// `GetDriveTypeW`'s answer for a disk that cannot be removed.
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: the call takes nothing and returns a bit for each letter.
    let letters = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| letters & (1 << bit) != 0)
        .filter_map(|bit| {
            let root = format!("{}:\\", char::from(b'A' + bit));
            let root_wide = wide(&root);
            let mut label = [0u16; 261];
            // SAFETY: `root_wide` is NUL-terminated and outlives both
            // calls, and `label` is a writable buffer whose length the
            // slice carries.
            let named = unsafe {
                if GetDriveTypeW(PCWSTR(root_wide.as_ptr())) != DRIVE_FIXED {
                    return None;
                }
                GetVolumeInformationW(
                    PCWSTR(root_wide.as_ptr()),
                    Some(&mut label),
                    None,
                    None,
                    None,
                    None,
                )
            };
            named.ok()?;
            Some(crate::cloud::Drive {
                root: PathBuf::from(root),
                label: text(&label),
            })
        })
        .collect()
}

const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
const FILE_ATTRIBUTE_PINNED: u32 = 0x8_0000;
const FILE_ATTRIBUTE_UNPINNED: u32 = 0x10_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

pub fn cloud_presence(file: &Path) -> crate::cloud::Presence {
    use crate::cloud::Presence;

    let path = wide(file);
    let mut found = WIN32_FIND_DATAW::default();
    // The attributes come from the folder's listing, not from the file:
    // one of the recall attributes shows only there, and the file itself
    // is never opened.
    // SAFETY: `path` is NUL-terminated and outlives the call, `found` is
    // writable, and the search is closed as soon as it is opened.
    let listed = unsafe {
        FindFirstFileW(PCWSTR(path.as_ptr()), &mut found).map(|search| {
            let _ = FindClose(search);
        })
    };
    if listed.is_err() {
        return Presence::Here;
    }
    let attributes = found.dwFileAttributes;
    const NOT_HERE: u32 = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_OFFLINE;
    if attributes & NOT_HERE != 0 {
        Presence::OnlineOnly
    } else if attributes & FILE_ATTRIBUTE_UNPINNED != 0 {
        Presence::Leaving
    } else {
        Presence::Here
    }
}

/// Sets and clears pin attributes of `file`, leaving its others alone.
fn change_pin(file: &Path, set: u32, clear: u32) -> io::Result<()> {
    let path = wide(file);
    // SAFETY: `path` is NUL-terminated and outlives both calls.
    unsafe {
        let attributes = GetFileAttributesW(PCWSTR(path.as_ptr()));
        if attributes == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        let wanted = (attributes | set) & !clear;
        if wanted == attributes {
            return Ok(());
        }
        SetFileAttributesW(PCWSTR(path.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(wanted))
            .map_err(io::Error::from)
    }
}

pub fn free_up_cloud_file(file: &Path) -> io::Result<()> {
    change_pin(file, FILE_ATTRIBUTE_UNPINNED, FILE_ATTRIBUTE_PINNED)
}

pub fn keep_cloud_file_here(file: &Path) -> io::Result<()> {
    change_pin(file, 0, FILE_ATTRIBUTE_UNPINNED)
}

// Sharing (#49).

/// The clipboard format of a list of files, and of what pasting them is
/// to do with them.
const CF_HDROP: u32 = 15;
const DROPEFFECT_COPY: u32 = 1;
/// Another program may hold the clipboard for a moment.
const CLIPBOARD_TRIES: u32 = 10;
const CLIPBOARD_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

pub fn copy_file_to_clipboard(file: &Path) -> io::Result<()> {
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };

    // A DROPFILES header (20 bytes: where the names start, a point, and
    // two flags of which the second says the names are wide), then each
    // name ending in a NUL, then one more NUL.
    let mut names = wide(file);
    names.push(0);
    let mut list = Vec::with_capacity(20 + names.len() * 2);
    list.extend_from_slice(&20u32.to_le_bytes());
    list.extend_from_slice(&[0; 12]);
    list.extend_from_slice(&1u32.to_le_bytes());
    list.extend(names.iter().flat_map(|unit| unit.to_le_bytes()));

    let mut opened = Err(windows::core::Error::empty());
    for _ in 0..CLIPBOARD_TRIES {
        // SAFETY: no window owns the clipboard; it is closed below.
        opened = unsafe { OpenClipboard(None) };
        if opened.is_ok() {
            break;
        }
        std::thread::sleep(CLIPBOARD_WAIT);
    }
    opened.map_err(io::Error::other)?;
    // SAFETY: the clipboard is open on this thread until `CloseClipboard`.
    let put = unsafe {
        EmptyClipboard()
            .and_then(|()| put_on_clipboard(CF_HDROP, &list))
            .inspect(|()| {
                // Explorer says what a paste does with the files. Without
                // it a paste still copies, so a failure here is no loss.
                let effect = RegisterClipboardFormatW(w!("Preferred DropEffect"));
                let _ = put_on_clipboard(effect, &DROPEFFECT_COPY.to_le_bytes());
            })
    };
    // SAFETY: opened above by this thread.
    let _ = unsafe { CloseClipboard() };
    put.map_err(io::Error::other)?;
    // SAFETY: a plain query.
    unsafe { IsClipboardFormatAvailable(CF_HDROP) }.map_err(io::Error::other)
}

/// Hands `bytes` to the open clipboard as `format`.
///
/// # Safety
/// The clipboard must be open on this thread.
unsafe fn put_on_clipboard(format: u32, bytes: &[u8]) -> windows::core::Result<()> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::SetClipboardData;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    // SAFETY: the block is `bytes.len()` long and locked while written.
    // The clipboard owns it once it has taken it; until then it is ours
    // to free.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let memory = GlobalLock(block);
        if memory.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), memory.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(block);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(block.0))) {
            let _ = GlobalFree(Some(block));
            return Err(e);
        }
    }
    Ok(())
}

// HDR recordings (#88).

/// The newer answer about a screen's colours (Windows 11 24H2), which the
/// `windows` crate does not have yet: `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2`
/// of `wingdi.h`.
#[repr(C)]
struct AdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    color_encoding: u32,
    bits_per_color_channel: u32,
    /// 0 normal, 1 wide colours, 2 HDR.
    active_color_mode: u32,
}
const GET_ADVANCED_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE =
    DISPLAYCONFIG_DEVICE_INFO_TYPE(15);

pub fn main_screen_hdr() -> Option<super::HdrScreen> {
    let (adapter, target) = main_screen_target()?;
    let header = |kind, size: usize| DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: adapter,
        id: target,
    };

    let mut newer = AdvancedColorInfo2 {
        header: header(GET_ADVANCED_COLOR_INFO_2, size_of::<AdvancedColorInfo2>()),
        flags: 0,
        color_encoding: 0,
        bits_per_color_channel: 0,
        active_color_mode: 0,
    };
    // SAFETY: the packet starts with its header, which names its own size,
    // as the API requires. An older Windows refuses the type and writes
    // nothing.
    let answered = unsafe { DisplayConfigGetDeviceInfo(&mut newer.header) } == 0;
    let active_mode = answered.then_some(newer.active_color_mode);

    let mut older = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: header(
            DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(),
        ),
        ..Default::default()
    };
    // SAFETY: as above.
    let answered = unsafe { DisplayConfigGetDeviceInfo(&mut older.header) } == 0;
    // SAFETY: every bit pattern is a valid `u32`.
    let flags = if answered {
        unsafe { older.Anonymous.value }
    } else {
        0
    };
    if !super::colours_mean_hdr(active_mode, flags) {
        return None;
    }

    let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
        header: header(
            DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
            size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
        ),
        SDRWhiteLevel: 0,
    };
    // SAFETY: as above.
    let answered = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0;
    Some(super::HdrScreen {
        sdr_white_nits: super::sdr_white_nits(if answered { white.SDRWhiteLevel } else { 0 }),
    })
}

/// The adapter and target of the main screen: the active display whose
/// desktop starts at (0, 0).
fn main_screen_target() -> Option<(windows::Win32::Foundation::LUID, u32)> {
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: both counts are valid for writing.
    let sized =
        unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) };
    if sized != ERROR_SUCCESS {
        return None;
    }
    let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    // SAFETY: each list has as many elements as its count says, and the
    // API writes back how many it filled.
    let read = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            path_list.as_mut_ptr(),
            &mut modes,
            mode_list.as_mut_ptr(),
            None,
        )
    };
    if read != ERROR_SUCCESS {
        return None;
    }
    path_list.truncate(paths as usize);
    mode_list.truncate(modes as usize);
    let at_origin = |path: &&DISPLAYCONFIG_PATH_INFO| {
        // SAFETY: without the virtual-mode flag this member of the union
        // is the one Windows fills: the index of the source's mode.
        let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
        mode_list.get(index).is_some_and(|mode| {
            mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE && {
                // SAFETY: the mode says it is a source's, so that member
                // of the union is the one filled.
                let position = unsafe { mode.Anonymous.sourceMode.position };
                position.x == 0 && position.y == 0
            }
        })
    };
    let main = path_list.iter().find(at_origin).or(path_list.first())?;
    Some((main.targetInfo.adapterId, main.targetInfo.id))
}

/// What XInput says of the controller in place `slot`, of four: the bits of
/// its buttons and how far the left and the right trigger are pulled.
/// `None` when no controller is there. XInput answers whichever program is
/// in front. Asking an empty place is slow, so the caller asks one rarely.
pub fn controller_state(slot: usize) -> Option<(u16, u8, u8)> {
    use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};

    let slot = u32::try_from(slot).ok()?;
    let mut state = XINPUT_STATE::default();
    // SAFETY: `state` is a valid place to write one state, and nothing is
    // kept of it after the call. A place XInput does not have is an error
    // code, as an empty one is.
    let result = unsafe { XInputGetState(slot, &mut state) };
    // Zero is ERROR_SUCCESS; an empty place is ERROR_DEVICE_NOT_CONNECTED.
    (result == 0).then_some((
        state.Gamepad.wButtons.0,
        state.Gamepad.bLeftTrigger,
        state.Gamepad.bRightTrigger,
    ))
}

// Sharing: a file dragged into another app (#50). See
// `docs/apis/drag-out.md`.

pub fn drag_file_out(file: &Path) -> io::Result<bool> {
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{
        DROPEFFECT_COPY, DROPEFFECT_NONE, OleInitialize, OleUninitialize,
    };
    use windows::Win32::UI::Shell::{BHID_DataObject, SHDoDragDrop};

    let failed = |e: windows::core::Error| io::Error::other(e.message());
    let path = wide(file);
    // SAFETY: OLE is counted for each thread. The window's thread has it
    // already, for files dropped into the window, and then this only adds
    // one to the count; either way it is given back below.
    unsafe { OleInitialize(None) }.map_err(failed)?;
    // SAFETY: `path` ends in a zero and outlives the calls. The shell's
    // own description of the file is what Explorer drags, and the shell
    // supplies the drop source and the picture under the pointer. Only a
    // copy is offered, so no app can move the file away.
    let dropped = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(path.as_ptr()), None)
            .and_then(|item| item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject))
            .and_then(|data| SHDoDragDrop(None, &data, None, DROPEFFECT_COPY))
    };
    // SAFETY: pairs with the `OleInitialize` above, on the same thread.
    unsafe { OleUninitialize() };
    dropped
        .map(|effect| effect != DROPEFFECT_NONE)
        .map_err(failed)
}

// Instant replay (#81).
/// The PC's memory, from `GlobalMemoryStatusEx`: all of it, and what is
/// free now.
pub fn memory() -> Option<crate::instant_replay::Memory> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?,
        ..MEMORYSTATUSEX::default()
    };
    // SAFETY: `status` is a valid structure with its length set, which is
    // all the call asks for.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(crate::instant_replay::Memory {
        total: status.ullTotalPhys,
        free: status.ullAvailPhys,
    })
}

// Look back (#89).

/// Windows's own answer to "is a Direct3D app in exclusive full screen":
/// the state in which it holds back notifications.
pub fn exclusive_full_screen() -> bool {
    use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};

    // SAFETY: the call takes nothing and writes one value it returns.
    unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
}

fn hwnd(window: super::ScreenWindow) -> HWND {
    HWND(window.0 as *mut c_void)
}

pub fn window_in_front() -> Option<super::ScreenWindow> {
    // SAFETY: a plain query; no window in front yields a null handle.
    let front = unsafe { GetForegroundWindow() };
    (!front.is_invalid()).then_some(super::ScreenWindow(front.0 as isize))
}

pub fn bring_to_front(window: super::ScreenWindow) -> bool {
    let window = hwnd(window);
    // The same steps as `focus_process`: Windows grants the foreground to
    // the thread that has it, so this thread joins that thread's input
    // for the request.
    // SAFETY: all handles come from the system, a window that has gone
    // makes each call fail, and the input queues are detached again
    // before returning.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let foreground = GetForegroundWindow();
        let this_thread = GetCurrentThreadId();
        let foreground_thread = GetWindowThreadProcessId(foreground, None);
        let attached = foreground_thread != 0
            && foreground_thread != this_thread
            && AttachThreadInput(this_thread, foreground_thread, true).as_bool();
        let _ = BringWindowToTop(window);
        let _ = SetForegroundWindow(window);
        if attached {
            let _ = AttachThreadInput(this_thread, foreground_thread, false);
        }
        GetForegroundWindow() == window
    }
}

// Send to phone (#51).

/// The PC's network adapters with their IPv4 addresses, as
/// `GetAdaptersAddresses` lists them. Empty when Windows does not say.
pub fn network_adapters() -> Vec<crate::share::phone::Adapter> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_PPP, IF_TYPE_SOFTWARE_LOOPBACK,
        IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    // Windows asks for 15 kB to begin with, and says how much it needs
    // when that is too little. Eight-byte words keep the list aligned.
    let mut bytes: u32 = 16 * 1024;
    let mut list: Vec<u64> = Vec::new();
    let mut listed = false;
    for _ in 0..3 {
        list = vec![0u64; (bytes as usize).div_ceil(8)];
        // SAFETY: `list` is at least `bytes` long and aligned for the
        // structure, and `bytes` is a valid place for the size needed.
        let result = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET.0),
                flags,
                None,
                Some(list.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut bytes,
            )
        };
        if result == ERROR_SUCCESS.0 {
            listed = true;
            break;
        }
        if result != ERROR_BUFFER_OVERFLOW {
            break;
        }
    }
    if !listed {
        return Vec::new();
    }
    let text = |text: PWSTR| {
        if text.is_null() {
            return String::new();
        }
        // SAFETY: Windows wrote a NUL-ended string that lives in `list`.
        unsafe { text.to_string() }.unwrap_or_default()
    };
    let mut adapters = Vec::new();
    let mut next = list.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !next.is_null() {
        // SAFETY: the first entry is at the start of `list`, which
        // Windows filled, and each `Next` points to another entry inside
        // `list` or is null. `list` is not touched while they are read.
        let adapter = unsafe { &*next };
        let mut addresses = Vec::new();
        let mut unicast = adapter.FirstUnicastAddress;
        while !unicast.is_null() {
            // SAFETY: as above: an entry inside `list`, or null.
            let entry = unsafe { &*unicast };
            let address = entry.Address.lpSockaddr;
            // SAFETY: the address is inside `list` and at least a
            // `SOCKADDR`, whose family says what else it is.
            if !address.is_null() && unsafe { (*address).sa_family } == AF_INET {
                // SAFETY: the family says this is an IPv4 address, whose
                // four bytes lie in the order they are written in.
                let v4 = unsafe { (*address.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr };
                addresses.push(std::net::Ipv4Addr::from(v4.to_ne_bytes()));
            }
            unicast = entry.Next;
        }
        adapters.push(crate::share::phone::Adapter {
            name: text(adapter.FriendlyName),
            description: text(adapter.Description),
            up: adapter.OperStatus == IfOperStatusUp,
            tunnel: matches!(
                adapter.IfType,
                IF_TYPE_TUNNEL | IF_TYPE_PPP | IF_TYPE_SOFTWARE_LOOPBACK
            ),
            gateway: !adapter.FirstGatewayAddress.is_null(),
            addresses,
        });
        next = adapter.Next;
    }
    adapters
}

/// Leaves the window with this handle out of screen captures, or puts it
/// back. False when Windows refused.
pub fn hide_window_from_capture(window: isize, hidden: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };

    let affinity = if hidden {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    // SAFETY: the call takes a window handle by value and fails for one
    // that is not a window of this process.
    unsafe { SetWindowDisplayAffinity(HWND(window as *mut c_void), affinity) }.is_ok()
}

// Instant replay on disk (#82).

/// Told to Windows's data protection beside the key, so that a blob
/// wrapped for something else is not taken for a ring's key. Not a secret.
const RING_KEY_PURPOSE: &[u8] = b"shadowplay-recorder instant replay ring key v1";

/// Runs one of Windows's two data protection calls over `input` and copies
/// out what it allocated.
fn data_protection(input: &[u8], wrap: bool) -> io::Result<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    let blob = |bytes: &[u8]| -> io::Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).map_err(io::Error::other)?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    };
    let input = blob(input)?;
    let purpose = blob(RING_KEY_PURPOSE)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both blobs point at slices that outlive the call and are only
    // read; `output` is a writable blob the call fills with memory it
    // allocates. No window is ever shown (`CRYPTPROTECT_UI_FORBIDDEN`), and
    // no flag asks for the machine's key, so the account's is used.
    unsafe {
        match wrap {
            true => CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&purpose),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
            false => CryptUnprotectData(
                &input,
                None,
                Some(&purpose),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
        }
    }
    .map_err(io::Error::other)?;
    if output.pbData.is_null() {
        return Err(io::Error::other("Windows's data protection gave nothing"));
    }
    // SAFETY: the call succeeded, so `output` holds `cbData` readable bytes
    // that it allocated with `LocalAlloc`. They are copied, wiped (what was
    // unwrapped is a key) and freed once, and not used after.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = bytes.to_vec();
        bytes.fill(0);
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(copy)
    }
}

pub fn protect_for_account(secret: &[u8]) -> io::Result<Vec<u8>> {
    data_protection(secret, true)
}

pub fn unprotect_for_account(wrapped: &[u8]) -> io::Result<Vec<u8>> {
    data_protection(wrapped, false)
}

/// Asks the disk whether seeking costs it time: a hard disk says yes, an
/// SSD no. The volume is opened without any access, which needs no rights.
pub fn is_ssd(root: &Path) -> Option<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
        STORAGE_PROPERTY_QUERY, StorageDeviceSeekPenaltyProperty,
    };

    const FILE_SHARE_READ_WRITE: u32 = 3;
    // `C:\` is asked as the volume `\\.\C:`.
    let letter = root
        .to_str()?
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)?;
    let volume = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ_WRITE)
        .open(format!(r"\\.\{letter}:"))
        .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..STORAGE_PROPERTY_QUERY::default()
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut returned = 0u32;
    // SAFETY: `volume` is an open handle for the length of the call; the
    // query and the answer are valid structures of the sizes given, and
    // the call writes at most the answer's size into it.
    unsafe {
        DeviceIoControl(
            HANDLE(volume.as_raw_handle()),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some((&raw mut answer).cast()),
            std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    (returned as usize >= std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>())
        .then_some(!answer.IncursSeekPenalty)
}

pub fn hide(folder: &Path) -> io::Result<()> {
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    let path = wide(folder);
    // SAFETY: `path` is NUL-terminated and outlives the call.
    unsafe {
        SetFileAttributesW(
            PCWSTR(path.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(FILE_ATTRIBUTE_HIDDEN),
        )
    }
    .map_err(io::Error::other)
}

pub fn lower_thread_priority() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
    };

    // SAFETY: the pseudo handle of the calling thread is always valid.
    let lowered = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
    if let Err(e) = lowered {
        log::warn!("could not lower a thread's priority: {e}");
    }
}
