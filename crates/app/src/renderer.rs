//! The app's one renderer: the graphics card every picture from a video is
//! drawn with (`recorder-render`).
//!
//! It is found the first time something needs it and kept for the life of
//! the app. On a machine where none can be found the app goes on without:
//! videos still play, and an HDR one looks washed out.
//!
//! [`still`] and [`frames`] are how a picture of a video is shown outside
//! the player: an HDR one is brought down to normal brightness.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use recorder_media::Picture;
use recorder_render::{EditFrames, Renderer, Size};

/// The renderer, or `None` on a machine that has no way to draw.
pub fn shared() -> Option<Renderer> {
    static RENDERER: OnceLock<Option<Renderer>> = OnceLock::new();
    RENDERER
        .get_or_init(|| match Renderer::new() {
            Ok(renderer) => {
                log::info!("frames are drawn by {}", renderer.name());
                Some(renderer)
            }
            Err(e) => {
                log::warn!("videos are shown without the renderer: {e}");
                None
            }
        })
        .clone()
}

/// `file`'s frames as the renderer draws them, no wider than `widest`:
/// how an HDR video's pictures are shown at normal brightness. `None`
/// without a renderer, or when the file cannot be drawn.
pub fn frames(file: &Path, length: Duration, widest: u32) -> Option<EditFrames> {
    let renderer = shared()?;
    let edit = recorder_core::edit::Edit::of(file, length);
    EditFrames::open(&renderer, &edit, widest)
        .inspect_err(|e| log::debug!("{} cannot be drawn: {e}", file.display()))
        .ok()
}

/// The frame `frames` shows at `at`, no wider than `widest`.
pub fn frame(frames: &mut EditFrames, at: Duration, widest: u32) -> Option<Picture> {
    let size = frames.size().within(Size::new(widest, u32::MAX));
    frames
        .frame(at, size)
        .inspect_err(|e| log::debug!("no drawn picture: {e}"))
        .ok()
}

/// The picture `file` shows at `at`, no wider than `widest`, as the app
/// shows it: an HDR video's brought down to normal brightness by the
/// renderer, any other decoded as it is.
pub fn still(file: &Path, at: Duration, widest: u32) -> Result<Picture, String> {
    let media = recorder_media::open(file).map_err(|e| e.to_string())?;
    let facts = media.facts();
    let hdr = facts.picture.as_ref().is_some_and(|picture| picture.hdr);
    let drawn = hdr
        .then(|| frames(file, facts.length, widest))
        .flatten()
        .and_then(|mut frames| frame(&mut frames, at, widest));
    match drawn {
        Some(picture) => Ok(picture),
        None => media.still(at, widest).map_err(|e| e.to_string()),
    }
}
