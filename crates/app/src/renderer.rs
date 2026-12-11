//! The app's one renderer: the graphics card every picture from a video is
//! drawn with (`recorder-render`).
//!
//! It is found the first time something needs it and kept for the life of
//! the app. On a machine where none can be found the app goes on without:
//! videos still play, and an HDR one looks washed out.

use std::sync::OnceLock;

use recorder_render::Renderer;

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
