//! The small pictures the seek bar shows under the pointer.
//!
//! The bar's width is a hundred places (`recorder_core::seek_bar`), and
//! the picture for a place is decoded the first time the pointer is there
//! and kept for as long as the video is open. One decoder, opened at the
//! preview's small size, does all of them on a background thread, one at
//! a time: a pointer that sweeps the bar gets the picture for where it
//! came to rest, not one for every place it passed.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui_kit::{App, AppContext, Context, RenderImage};
use recorder_core::seek_bar::{PREVIEW_WIDTH, preview_time};
use recorder_media::{DecodeOptions, Decoded, Decoder, Picture};
use recorder_render::EditFrames;

use super::PlayerView;

pub struct SeekPreview {
    video: PathBuf,
    length: Duration,
    /// The time one picture stays up: the last place on the bar is that
    /// far before the end, where the last picture is.
    frame: Duration,
    /// Opened by the first picture asked for. `None` inside if the file
    /// would not open.
    decoder: Arc<Mutex<Option<Option<Pictures>>>>,
    pictures: HashMap<u32, Arc<RenderImage>>,
    /// Places no picture came from: not tried again.
    failed: HashSet<u32>,
    /// The place the pointer is at, if its picture is not there yet.
    wanted: Option<u32>,
    making: bool,
}

impl SeekPreview {
    pub fn new(video: &Path, length: Duration, frame: Duration) -> Self {
        Self {
            video: video.to_path_buf(),
            length,
            frame,
            decoder: Arc::default(),
            pictures: HashMap::new(),
            failed: HashSet::new(),
            wanted: None,
            making: false,
        }
    }

    /// The picture for the place `step`, or until it is made the one made
    /// for the nearest other place.
    pub fn picture(&self, step: u32) -> Option<Arc<RenderImage>> {
        self.pictures
            .iter()
            .min_by_key(|(made, _)| made.abs_diff(step))
            .map(|(_, picture)| picture.clone())
    }

    /// Asks for the picture of the place `step`. The player is drawn again
    /// when it is there.
    pub fn want(&mut self, step: u32, cx: &mut Context<PlayerView>) {
        if self.pictures.contains_key(&step) || self.failed.contains(&step) {
            self.wanted = None;
            return;
        }
        self.wanted = Some(step);
        if self.making {
            return;
        }
        self.making = true;
        let video = self.video.clone();
        let at = preview_time(step, self.length).min(self.length.saturating_sub(self.frame));
        let decoder = self.decoder.clone();
        let decoding = cx.background_spawn(async move { decode(&decoder, &video, at) });
        let video = self.video.clone();
        cx.spawn(async move |player, cx| {
            let picture = decoding.await;
            let _ = player.update(cx, |player, cx| {
                // The video may have been closed or replaced meanwhile.
                let Some(preview) = player.seek_preview().filter(|p| p.video == video) else {
                    return;
                };
                preview.making = false;
                match picture {
                    Some(picture) => {
                        preview.pictures.insert(step, render_image(picture));
                    }
                    None => {
                        preview.failed.insert(step);
                    }
                }
                if let Some(wanted) = preview.wanted.take() {
                    preview.want(wanted, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Gives back the pictures GPUI holds for the preview.
    pub fn close(self, cx: &mut App) {
        for (_, picture) in self.pictures {
            cx.drop_image(picture, None);
        }
    }
}

/// Where the preview's pictures come from.
enum Pictures {
    Decoded(Box<Decoder>),
    /// An HDR video's, brought down to normal brightness.
    Drawn(Box<EditFrames>),
}

/// The picture `video` shows at `at`, at the preview's size.
fn decode(
    decoder: &Mutex<Option<Option<Pictures>>>,
    video: &Path,
    at: Duration,
) -> Option<Picture> {
    let mut decoder = decoder.lock().unwrap_or_else(PoisonError::into_inner);
    let pictures = decoder.get_or_insert_with(|| open(video)).as_mut()?;
    let decoder = match pictures {
        Pictures::Drawn(frames) => return crate::renderer::frame(frames, at, PREVIEW_WIDTH),
        Pictures::Decoded(decoder) => decoder,
    };
    decoder.seek(at).ok()?;
    while let Some(decoded) = decoder.next().ok()? {
        if let Decoded::Picture(picture) = decoded {
            return Some(picture);
        }
    }
    None
}

/// Opens `video` for the preview's pictures.
fn open(video: &Path) -> Option<Pictures> {
    let media = recorder_media::open(video)
        .inspect_err(|e| log::debug!("no pictures for the seek bar: {e}"))
        .ok()?;
    let facts = media.facts();
    if facts.picture.as_ref().is_some_and(|picture| picture.hdr)
        && let Some(frames) = crate::renderer::frames(video, facts.length, PREVIEW_WIDTH)
    {
        return Some(Pictures::Drawn(Box::new(frames)));
    }
    let options = DecodeOptions {
        max_width: PREVIEW_WIDTH,
        // One small picture at a time: the processor starts sooner.
        hardware: false,
        ..DecodeOptions::default()
    };
    media
        .decoder(options)
        .inspect_err(|e| log::debug!("no pictures for the seek bar: {e}"))
        .ok()
        .map(|decoder| Pictures::Decoded(Box::new(decoder)))
}

fn render_image(picture: Picture) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)
        .expect("a picture holds width by height pixels");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

#[cfg(test)]
mod tests {
    use recorder_media::testing::{TestCodec, TestPicture, TestVideo};

    use super::*;

    #[test]
    fn an_hdr_video_s_seek_bar_picture_is_at_normal_brightness() {
        // 203 nits, the white of a page in HDR: mid grey as it is stored,
        // near white once the renderer has brought it down.
        let file = TestVideo {
            hdr: true,
            shows: TestPicture::Flat([148, 148, 148]),
            ..TestVideo::new(TestCodec::Hevc)
        }
        .make();

        let picture =
            decode(&Mutex::default(), file.path(), Duration::from_millis(500)).expect("a picture");

        assert_eq!(picture.width, PREVIEW_WIDTH);
        let middle = (picture.height / 2 * picture.width + picture.width / 2) as usize * 4;
        let pixel = &picture.bgra[middle..middle + 3];
        assert!(pixel.iter().all(|&level| level > 230), "{pixel:?}");
    }
}
