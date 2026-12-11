//! Windows's clipboard, for copying a picture together with its file.
//! GPUI writes a picture to the clipboard but not a file's path, so the
//! app hands both over here in one go. See `crate::pictures`.

use std::io;
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::core::w;

use crate::pictures::{clipboard_bitmap, clipboard_files};

/// Windows's numbers for a bitmap and for a list of files on the clipboard.
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;
/// Another program may hold the clipboard for a moment: this many tries,
/// this far apart.
const TRIES: u32 = 10;
const BETWEEN_TRIES: Duration = Duration::from_millis(20);

pub fn copy_picture(
    file: &Path,
    width: u32,
    height: u32,
    bgra: &[u8],
    png: &[u8],
) -> io::Result<()> {
    let bitmap = clipboard_bitmap(width, height, bgra).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the picture's bytes do not fit its size",
        )
    })?;
    let files = clipboard_files(file);
    let mut opened = Err(io::Error::other("the clipboard is busy"));
    for _ in 0..TRIES {
        // SAFETY: no window is named; the clipboard is closed below on
        // every path once this succeeds.
        opened = unsafe { OpenClipboard(None) }.map_err(io::Error::other);
        if opened.is_ok() {
            break;
        }
        std::thread::sleep(BETWEEN_TRIES);
    }
    opened?;
    let copied = (|| {
        // SAFETY: the clipboard is open on this thread.
        unsafe { EmptyClipboard() }?;
        put(CF_HDROP, &files)?;
        put(CF_DIB, &bitmap)?;
        // What browsers and chat apps read first, with the picture's
        // transparency. Not every app knows it, so its failure is not the
        // copy's.
        // SAFETY: the name is a constant wide string.
        let png_format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
        if png_format != 0 {
            let _ = put(png_format, png);
        }
        Ok(())
    })();
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    copied.map_err(|e: windows::core::Error| io::Error::other(e.message()))
}

/// Hands `bytes` to the open clipboard as `format`.
fn put(format: u32, bytes: &[u8]) -> windows::core::Result<()> {
    // SAFETY: the memory is allocated for `bytes.len()` bytes and written
    // while locked. Windows owns it once `SetClipboardData` succeeds, and
    // it is freed here if not.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let to = GlobalLock(memory);
        if to.is_null() {
            let error = windows::core::Error::from_thread();
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast::<u8>(), bytes.len());
        // Reports an error when the last lock is released, which is the
        // point.
        let _ = GlobalUnlock(memory);
        if let Err(error) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
    }
    Ok(())
}
