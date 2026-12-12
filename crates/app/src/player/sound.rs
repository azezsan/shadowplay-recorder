//! What every video played in the app shares: the one sound output, and
//! how loud it plays.
//!
//! The output is opened when the first video that is to be heard opens,
//! and kept. The loudness is read from its file once ([`remember_in`]) and
//! written back each time it changes, so the next video and the next run
//! start as loud as the last one ended.

use std::path::PathBuf;

use gpui_kit::{App, Global};
use recorder_core::playback::Loudness;
use recorder_media::{SoundFeed, SoundFormat, SoundOut};

#[derive(Default)]
struct Speakers {
    /// `None` until a video wants to be heard; `Some(None)` on a machine
    /// with no sound device, so it is asked for once.
    out: Option<Option<SoundOut>>,
}

impl Global for Speakers {}

/// The format a video must decode its sound into to be heard, or `None`
/// when there is nothing to hear it through.
pub fn format(cx: &mut App) -> Option<SoundFormat> {
    // Tests run without a sound device, on the time that passes.
    if cfg!(test) {
        return None;
    }
    let speakers = cx.default_global::<Speakers>();
    let out = speakers.out.get_or_insert_with(|| {
        SoundOut::open()
            .inspect_err(|e| log::warn!("{e}; playing without sound"))
            .ok()
    });
    out.as_ref().map(SoundOut::format)
}

/// Plays this feed through the output in place of any other. `None` is
/// silence.
pub fn connect(feed: Option<SoundFeed>, cx: &mut App) {
    if let Some(Some(out)) = &cx.default_global::<Speakers>().out {
        out.play(feed);
    }
}

#[derive(Default)]
struct Remembered {
    loudness: Loudness,
    /// `None` keeps the loudness for this run only.
    file: Option<PathBuf>,
}

impl Global for Remembered {}

/// Keeps the loudness in `file`, starting with what is there.
pub fn remember_in(file: PathBuf, cx: &mut App) {
    cx.set_global(Remembered {
        loudness: Loudness::load(&file),
        file: Some(file),
    });
}

/// How loud videos play.
pub fn loudness(cx: &mut App) -> Loudness {
    cx.default_global::<Remembered>().loudness
}

/// Changes how loud videos play, for this one and every one after it.
pub fn set_loudness(loudness: Loudness, cx: &mut App) {
    let remembered = cx.default_global::<Remembered>();
    if remembered.loudness == loudness {
        return;
    }
    remembered.loudness = loudness;
    if let Some(file) = &remembered.file
        && let Err(e) = loudness.save(file)
    {
        log::warn!("the volume could not be remembered: {e}");
    }
}
