//! Media Foundation started once more before each of FFmpeg's encoders
//! that use it opens, and never shut down by the app.
//!
//! FFmpeg's Windows encoders (`h264_mf`, `hevc_mf`, `av1_mf`) call
//! `MFStartup` when they open and `MFShutdown` when they close, and Media
//! Foundation shuts down for the whole process at the last `MFShutdown`.
//! An encoder that fails to open shuts it down twice: once as it gives up
//! and once more as it is closed. So the count falls with every failed
//! open, and the shutdown it reaches deadlocks with another encoder opening
//! at the same moment (on CI, four exports at once froze this way). One
//! more start before every open means the count never falls: a failed open
//! comes out even, a working one a start ahead. See `docs/apis/ffmpeg.md`.

use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFStartup};

pub fn hold() {
    // SAFETY: a plain call. Its start is never paired with a shutdown, on
    // purpose: Windows ends Media Foundation with the process.
    if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) } {
        log::warn!("Media Foundation did not start: {e}");
    }
}
