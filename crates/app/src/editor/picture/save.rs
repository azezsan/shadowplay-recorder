//! Save: the edited picture drawn at its own size by the same canvas as
//! the preview, written as a PNG beside the original under a name that
//! marks it as not whole, and given its name only once it is
//! (`recorder_core::edit::picture::{temporary, keep}`). The original is
//! never written to, and no file is ever replaced.

use std::fs;
use std::path::{Path, PathBuf};

use recorder_core::edit::picture::{self, PictureEdit};
use recorder_core::library::Kind;

use super::*;

impl PictureEditor {
    /// Saves the picture as the edit makes it, off the main thread.
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let edit = open.history.edit().clone();
        if open.saving || open.error.is_some() || !edit.changes_anything() {
            return;
        }
        let (Some(picture), Some(canvas)) = (open.picture.clone(), self.canvas.clone()) else {
            return;
        };
        open.saving = true;
        open.said = None;
        let opened = self.opened;
        let saving = cx.background_spawn(async move {
            let (width, height) = edit.size();
            let drawn = canvas
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .draw(&picture, &edit, Size::new(width, height))
                .map_err(|e| e.to_string())?;
            write(&drawn, &edit)
        });
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(file) = &saved {
                    // Listed as a screenshot the app made.
                    this.files.index(|index| index.made(file, Kind::Screenshot));
                }
                let Some(open) = this.open.as_mut().filter(|_| this.opened == opened) else {
                    return;
                };
                open.saving = false;
                open.said = Some(match saved {
                    Ok(file) => {
                        let name = file.file_name().unwrap_or_default().to_string_lossy();
                        Said::Saved(format!("Saved as {name}"))
                    }
                    Err(e) => {
                        log::warn!("could not save {}: {e}", open.path.display());
                        Said::Failed(format!("Couldn't save the picture: {e}"))
                    }
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// Writes the frame `drawn` for `edit` beside its source. Returns where
/// it is.
fn write(drawn: &Picture, edit: &PictureEdit) -> Result<PathBuf, String> {
    let temporary = picture::temporary(&edit.source);
    let written = encode(drawn, &temporary)
        .and_then(|()| picture::keep(&temporary, &edit.source).map_err(|e| e.to_string()));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Writes `drawn` to `file` as a PNG.
fn encode(drawn: &Picture, file: &Path) -> Result<(), String> {
    let mut rgba = drawn.bgra.clone();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let picture = image::RgbaImage::from_raw(drawn.width, drawn.height, rgba)
        .ok_or("the picture does not hold its own size")?;
    // Written as it is: no picture to save is half see-through.
    image::DynamicImage::ImageRgba8(picture)
        .into_rgb8()
        .save_with_format(file, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
}
