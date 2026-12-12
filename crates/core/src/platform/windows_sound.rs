//! What Windows knows about sound: the recording devices, the apps that
//! play sound, and the apps that have a window. None of it has side
//! effects; each call asks Windows afresh.
//!
//! Listing devices and apps for the settings is the core's, here in
//! `platform`, beside the rest of what the core asks Windows. Playing
//! sound stays in `recorder-media` and capturing it in the recorder
//! process: nothing here opens a device.

use std::collections::HashSet;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsWindowVisible, WS_CHILD, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, GUID, Interface, PWSTR};

use super::processes;
use crate::sound::SoundDevice;

/// The name of the driver family that lists a device
/// (`DEVPKEY_Device_EnumeratorName`), `BTHHFENUM` for Bluetooth hands-free.
const ENUMERATOR_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 24,
};

thread_local! {
    /// COM, set up once for each thread that asks about sound. A thread
    /// that already set it up another way keeps its own.
    static COM: () = {
        // SAFETY: no reserved pointer is passed; the result only says
        // whether this call was the one that set COM up.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    };
}

fn warn<T: Default>(what: &str, result: windows::core::Result<T>) -> T {
    result.unwrap_or_else(|e| {
        log::warn!("could not list {what}: {e}");
        T::default()
    })
}

/// Takes the text Windows allocated for the caller, and frees it.
///
/// # Safety
/// `text` must be a NUL-terminated string from the COM allocator, or null.
unsafe fn taken(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's promise; the memory is freed exactly once.
    unsafe {
        let string = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        string
    }
}

fn id_of(device: &IMMDevice) -> Option<String> {
    // SAFETY: `GetId` hands over a string from the COM allocator.
    unsafe { taken(device.GetId().ok()?) }
}

fn device_enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    COM.with(|()| ());
    // SAFETY: a plain COM object creation on a thread with COM set up.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub fn microphones() -> Vec<SoundDevice> {
    warn("the recording devices", list_microphones())
}

fn list_microphones() -> windows::core::Result<Vec<SoundDevice>> {
    let enumerator = device_enumerator()?;
    let mut found = Vec::new();
    // SAFETY: every interface is used on the thread that made it and
    // released when dropped; property keys are valid for the calls.
    unsafe {
        let default = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .ok()
            .and_then(|device| id_of(&device));
        let devices = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            let device = devices.Item(index)?;
            let Some(id) = id_of(&device) else {
                continue;
            };
            let store = device.OpenPropertyStore(STGM_READ)?;
            let text = |key: &PROPERTYKEY| {
                store
                    .GetValue(key)
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            };
            found.push(SoundDevice {
                is_default: default.as_deref() == Some(id.as_str()),
                name: text(&PKEY_Device_FriendlyName),
                enumerator: text(&ENUMERATOR_NAME),
                id,
            });
        }
    }
    Ok(found)
}

pub fn apps_playing_sound() -> Vec<String> {
    let ids = warn("the apps playing sound", playing_process_ids());
    names_of(&ids)
}

/// The processes with a sound session on the default output device that
/// has not ended. Windows's own sounds have no process and are left out.
fn playing_process_ids() -> windows::core::Result<HashSet<u32>> {
    let enumerator = device_enumerator()?;
    let mut ids = HashSet::new();
    // SAFETY: as in `list_microphones`.
    unsafe {
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            let Ok(session) = sessions.GetSession(index) else {
                continue;
            };
            if session.GetState() == Ok(AudioSessionStateExpired) {
                continue;
            }
            let id = session
                .cast::<IAudioSessionControl2>()
                .and_then(|session| session.GetProcessId());
            if let Ok(id) = id
                && id != 0
            {
                ids.insert(id);
            }
        }
    }
    Ok(ids)
}

pub fn apps_with_a_window() -> Vec<String> {
    let mut ids: HashSet<u32> = HashSet::new();
    // SAFETY: the callback only uses `ids` during this call.
    let _ = unsafe { EnumWindows(Some(note_owner), LPARAM(&raw mut ids as isize)) };
    names_of(&ids)
}

/// Notes the process of each top-level window OBS's engine would accept
/// when it looks for an app's window: visible, and neither a tool window
/// nor a child.
unsafe extern "system" fn note_owner(window: HWND, param: LPARAM) -> BOOL {
    // SAFETY: `param` is the set passed to `EnumWindows` above, which
    // outlives the enumeration.
    let ids = unsafe { &mut *(param.0 as *mut HashSet<u32>) };
    let mut owner = 0u32;
    // SAFETY: `window` comes from the enumeration and `owner` is writable.
    let counts = unsafe {
        IsWindowVisible(window).as_bool()
            && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
            && GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_CHILD.0 == 0
            && GetWindowThreadProcessId(window, Some(&mut owner)) != 0
    };
    if counts {
        ids.insert(owner);
    }
    BOOL::from(true)
}

/// The executable names of the processes `ids`, in lower case, each once.
fn names_of(ids: &HashSet<u32>) -> Vec<String> {
    if ids.is_empty() {
        return Vec::new();
    }
    let mut names: Vec<String> = processes()
        .into_iter()
        .filter(|(id, _)| ids.contains(id))
        .map(|(_, exe)| exe.to_lowercase())
        .collect();
    names.sort();
    names.dedup();
    names
}
