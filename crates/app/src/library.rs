//! The library's files in the app's data folder, and the making of
//! thumbnails.
//!
//! [`LibraryFiles`] is the index and the thumbnail cache, shared by
//! whatever part of the app works on the library. [`thumbnail`] is the one
//! slow step of the library page: it opens an item's file, reads its
//! facts, takes a picture from it and caches both. It runs on a background
//! thread, for the cards on screen only.
//!
//! In a cloud folder a file can be online only: [`thumbnail`] never opens
//! such a file, which would download it, and shows what was cached while
//! the file was here. [`free_up_saved`] is "Free up space": it caches a
//! newly saved file's thumbnail and then has the provider free the file.

use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, RgbaImage};
use recorder_core::cloud::{self, Pc};
use recorder_core::edit::drafts::Drafts;
use recorder_core::library::{self, Bin, Facts, Index, Item, THUMBNAIL_WIDTH, Thumbnails};

/// The index file and the thumbnail folder inside the app's data folder.
const INDEX_FILE: &str = "library.db";
const THUMBNAIL_FOLDER: &str = "thumbnails";
const DRAFT_FOLDER: &str = "drafts";

/// A thumbnail shows the picture a tenth of the way into a video, where a
/// game is on screen more often than at the very start, and no later than
/// this.
const LATEST_STILL: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct LibraryFiles {
    index: Arc<Mutex<Index>>,
    pub thumbnails: Thumbnails,
    /// Where deleted items go.
    pub bin: Arc<dyn Bin>,
    /// What is asked about cloud folders (#47).
    pub cloud: Arc<dyn Pc>,
    /// The editor's drafts (#62), in a folder beside the thumbnails.
    pub drafts: Drafts,
    /// The PC a test's library asks: one with no cloud provider until the
    /// test gives it one. A test never asks the real PC.
    #[cfg(test)]
    pub pc: cloud::testing::FakePc,
}

/// The computer's Recycle Bin. A test never reaches it: there the bin is a
/// folder beside the test's data, unless the test brings its own.
#[cfg(not(test))]
fn bin(_data_folder: &Path) -> Arc<dyn Bin> {
    Arc::new(recorder_core::library::SystemBin)
}

#[cfg(test)]
fn bin(data_folder: &Path) -> Arc<dyn Bin> {
    Arc::new(recorder_core::library::testing::FakeBin::new(
        data_folder.join("bin"),
    ))
}

impl LibraryFiles {
    /// The library's files under the app's data folder.
    pub fn in_folder(data_folder: &Path) -> Self {
        Self::of(
            Index::open(&data_folder.join(INDEX_FILE)),
            data_folder.join(THUMBNAIL_FOLDER),
            bin(data_folder),
        )
    }

    #[cfg(not(test))]
    fn of(index: Index, thumbnails: std::path::PathBuf, bin: Arc<dyn Bin>) -> Self {
        Self {
            index: Arc::new(Mutex::new(index)),
            drafts: Drafts::in_folder(&thumbnails.with_file_name(DRAFT_FOLDER)),
            thumbnails: Thumbnails::new(thumbnails),
            bin,
            cloud: Arc::new(cloud::SystemPc),
        }
    }

    #[cfg(test)]
    fn of(index: Index, thumbnails: std::path::PathBuf, bin: Arc<dyn Bin>) -> Self {
        let pc = cloud::testing::FakePc::new();
        Self {
            index: Arc::new(Mutex::new(index)),
            drafts: Drafts::in_folder(&thumbnails.with_file_name(DRAFT_FOLDER)),
            thumbnails: Thumbnails::new(thumbnails),
            bin,
            cloud: Arc::new(pc.clone()),
            pc,
        }
    }

    /// Files for a run with no data folder: nothing is kept past it.
    pub fn in_memory() -> Self {
        let folder = std::env::temp_dir().join(format!("recorder-app-{}", std::process::id()));
        Self::of(
            Index::in_memory(),
            folder.join(THUMBNAIL_FOLDER),
            bin(&folder),
        )
    }

    /// The same files asking another PC about cloud folders.
    #[cfg(test)]
    pub fn with_pc(mut self, pc: cloud::testing::FakePc) -> Self {
        self.cloud = Arc::new(pc.clone());
        self.pc = pc;
        self
    }

    /// The same files with another Recycle Bin.
    #[cfg(test)]
    pub fn with_bin(mut self, bin: impl Bin + 'static) -> Self {
        self.bin = Arc::new(bin);
        self
    }

    /// Works on the index. It is one SQLite connection, so one thread at a
    /// time.
    pub fn index<R>(&self, work: impl FnOnce(&mut Index) -> R) -> R {
        // A panic elsewhere leaves the index usable: each call is one
        // whole transaction.
        work(&mut self.index.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The library under `root` as it is now, or `None` when the folder
    /// cannot be read. The folder is walked before the index is taken, so
    /// a slow disk holds nobody else up.
    pub fn items(&self, root: &Path) -> Option<Vec<Item>> {
        let files = library::scan(root).ok()?;
        Some(self.list(root, files))
    }

    /// The items of the scanned `files` under `root`: what the index knows
    /// of each and, in a cloud folder, where each one's content is.
    pub fn list(&self, root: &Path, files: Vec<library::File>) -> Vec<Item> {
        let mut items = self.index(|index| index.list(root, files));
        cloud::mark(&*self.cloud, root, &mut items);
        items
    }
}

/// "Free up space": when `root` is in the folder of a provider that frees
/// space, caches the thumbnail of the newly saved `file` and then asks the
/// provider to free its local copy, which it does once the file is
/// uploaded. Returns whether it was asked. A file whose thumbnail could
/// not be looked for is left as it is: once it is online only no thumbnail
/// can be made without downloading it.
pub fn free_up_saved(files: &LibraryFiles, root: &Path, file: &Path) -> bool {
    let frees =
        cloud::provider_at(&*files.cloud, root).is_some_and(|provider| provider.frees_space());
    if !frees {
        return false;
    }
    let Some(item) = files
        .items(root)
        .and_then(|items| items.into_iter().find(|item| item.path == file))
    else {
        log::debug!("a saved file is not in the library, so it is not freed");
        return false;
    };
    thumbnail(&item, files);
    match files.cloud.free_up(file) {
        Ok(()) => true,
        Err(e) => {
            log::warn!(
                "could not free the local copy of {:?}: {e}",
                file.file_name().unwrap_or_default()
            );
            false
        }
    }
}

/// What [`thumbnail`] made of one item.
pub struct Made {
    /// What was read from the file. All empty for a file that cannot be
    /// read, so that it is not tried again.
    pub facts: Facts,
    /// The thumbnail as GPUI draws it: BGRA bytes in an RGBA image. `None`
    /// for a file no picture could be taken from.
    pub picture: Option<RgbaImage>,
}

/// `item`'s facts and thumbnail, from the cache when both are there, else
/// from the file itself, which fills the cache.
pub fn thumbnail(item: &Item, files: &LibraryFiles) -> Made {
    if let Some(facts) = item.facts
        && let Ok(cached) = image::open(files.thumbnails.file(item))
    {
        return Made {
            facts,
            picture: Some(for_gpui(cached)),
        };
    }
    // Opening an online-only file would download it. Nothing is remembered
    // of it, so that it is read once it is here again.
    if item.is_online_only() {
        return Made {
            facts: item.facts.unwrap_or_default(),
            picture: None,
        };
    }
    let (facts, picture) = if item.kind.is_video() {
        from_video(&item.path)
    } else {
        from_picture(&item.path)
    };
    if let Some(picture) = &picture
        && let Err(e) = store(picture, item, &files.thumbnails)
    {
        log::warn!("could not cache a thumbnail: {e}");
    }
    files.index(|index| index.remember(item, facts));
    Made {
        facts,
        picture: picture.map(for_gpui),
    }
}

fn from_video(file: &Path) -> (Facts, Option<DynamicImage>) {
    let media = match recorder_media::open(file) {
        Ok(media) => media,
        Err(e) => {
            log::debug!("no thumbnail for a video: {e}");
            return (Facts::default(), None);
        }
    };
    let read = media.facts();
    let facts = Facts {
        length: Some(read.length).filter(|length| !length.is_zero()),
        picture: read
            .picture
            .as_ref()
            .map(|picture| (picture.width, picture.height)),
    };
    let at = (read.length / 10).min(LATEST_STILL);
    // An HDR video's picture is brought down to normal brightness by the
    // renderer. A normal one the renderer would hand back as it is.
    let hdr = read.picture.as_ref().is_some_and(|picture| picture.hdr);
    let drawn = crate::renderer::shared()
        .filter(|_| hdr)
        .and_then(|renderer| drawn_still(&renderer, file, at, read.length));
    let still = drawn
        .map(Ok)
        .unwrap_or_else(|| media.still(at, THUMBNAIL_WIDTH))
        .inspect_err(|e| log::debug!("no thumbnail for a video: {e}"))
        .ok()
        .and_then(|picture| {
            let mut pixels = picture.bgra;
            swap_red_and_blue(&mut pixels);
            RgbaImage::from_raw(picture.width, picture.height, pixels)
        });
    (facts, still.map(DynamicImage::ImageRgba8))
}

/// The frame of `file` at `at` as the renderer draws it, thumbnail sized.
fn drawn_still(
    renderer: &recorder_render::Renderer,
    file: &Path,
    at: std::time::Duration,
    length: std::time::Duration,
) -> Option<recorder_media::Picture> {
    use recorder_render::{EditFrames, Size};
    let edit = recorder_core::edit::Edit::of(file, length);
    let drawn = EditFrames::open(renderer, &edit, THUMBNAIL_WIDTH).and_then(|mut frames| {
        let size = frames.size().within(Size::new(THUMBNAIL_WIDTH, u32::MAX));
        frames.frame(at, size)
    });
    drawn
        .inspect_err(|e| log::debug!("no drawn thumbnail for a video: {e}"))
        .ok()
}

fn from_picture(file: &Path) -> (Facts, Option<DynamicImage>) {
    match image::open(file) {
        Ok(picture) => {
            let facts = Facts {
                length: None,
                picture: Some((picture.width(), picture.height())),
            };
            // As wide as a video's thumbnail, whatever its height.
            let small = picture.thumbnail(THUMBNAIL_WIDTH, u32::MAX);
            (facts, Some(small))
        }
        Err(e) => {
            log::debug!("no thumbnail for a picture: {e}");
            (Facts::default(), None)
        }
    }
}

fn store(picture: &DynamicImage, item: &Item, thumbnails: &Thumbnails) -> Result<(), String> {
    let mut file = Cursor::new(Vec::new());
    picture
        .to_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut file, 80))
        .map_err(|e| e.to_string())?;
    thumbnails
        .store(item, file.get_ref())
        .map_err(|e| e.to_string())
}

/// GPUI draws BGRA bytes, and takes them wrapped as an RGBA image.
fn for_gpui(picture: DynamicImage) -> RgbaImage {
    let mut picture = picture.into_rgba8();
    swap_red_and_blue(&mut picture);
    picture
}

fn swap_red_and_blue(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

#[cfg(test)]
mod renderer_tests {
    use recorder_media::testing::{TestCodec, TestPicture, TestVideo};

    use super::from_video;

    #[test]
    fn an_hdr_video_s_thumbnail_is_at_normal_brightness() {
        // 203 nits, the white of a page in HDR: mid grey as it is stored,
        // near white once the renderer has brought it down.
        let file = TestVideo {
            hdr: true,
            shows: TestPicture::Flat([148, 148, 148]),
            ..TestVideo::new(TestCodec::Hevc)
        }
        .make();

        let (_, thumbnail) = from_video(file.path());

        let thumbnail = thumbnail.expect("a thumbnail").into_rgba8();
        assert_eq!(thumbnail.dimensions(), (320, 240));
        let middle = thumbnail.get_pixel(160, 120).0;
        assert!(middle[..3].iter().all(|&level| level > 230), "{middle:?}");
    }
}
