//! Media Foundation kept started for as long as the app runs.
//!
//! FFmpeg's Windows encoders (`h264_mf`, `hevc_mf`, `av1_mf`) call
//! `MFStartup` when they open and `MFShutdown` when they close. Media
//! Foundation counts these, and the last `MFShutdown` shuts it down for the
//! whole process. That shutdown deadlocks with another encoder opening at
//! the same moment: it waits for the encoder cache that the opening
//! encoder is building, which waits for the platform the shutdown holds.
//! Exports that fall through to `h264_mf` at once froze this way on CI.
//! Holding one start of our own means FFmpeg's never reach the last one.
//! See `docs/apis/ffmpeg.md`.

use std::sync::Once;

use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFStartup};

pub fn keep_started() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        // SAFETY: a plain call; its start is never paired with a shutdown,
        // on purpose, and Windows ends it with the process.
        if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) } {
            log::warn!("Media Foundation did not start: {e}");
        }
    });
}
