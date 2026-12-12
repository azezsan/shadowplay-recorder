//! "Save this picture": the picture on show in the player, written as a
//! PNG in the folder of the video's game (`recorder_core::pictures`).
//!
//! The player shows pictures no wider than the window needs, so the
//! picture is decoded again from the file at the video's own size. It is
//! written under a working name first and then given its name
//! (`recorder_core::pictures`), so the library never lists half a file
//! and nothing is replaced.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use image::{ImageFormat, RgbaImage};
use jiff::tz::TimeZone;
use recorder_core::pictures::place_saved_picture;

/// The ending of the file while it is being written. The library lists
/// neither a dot name nor this ending.
const WORKING_ENDING: &str = "part";

/// Saves the picture `video` shows at `at` as a PNG in the folder of the
/// video's game under the recordings folder `root`, named for `now`.
/// Returns the picture's file, or why there is none in words for the
/// player to show.
pub fn save_picture(
    video: &Path,
    root: Option<&Path>,
    at: Duration,
    now: SystemTime,
) -> Result<PathBuf, String> {
    // An HDR video's picture is brought down to normal brightness.
    let picture = crate::renderer::still(video, at, u32::MAX)?;
    let mut pixels = picture.bgra;
    // Decoded as blue, green, red; a PNG wants red first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let image = RgbaImage::from_raw(picture.width, picture.height, pixels)
        .ok_or("the picture's bytes do not fit its size")?;
    let folder = video.parent().unwrap_or(Path::new(""));
    let working = folder.join(format!(
        ".picture-{}-{}.{WORKING_ENDING}",
        std::process::id(),
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let saved = image::DynamicImage::ImageRgba8(image)
        // A video's picture has no see-through parts.
        .to_rgb8()
        .save_with_format(&working, ImageFormat::Png)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            place_saved_picture(&working, video, root, now, &TimeZone::system())
                .map_err(|e| e.to_string())
        });
    if saved.is_err() {
        let _ = std::fs::remove_file(&working);
    }
    saved
}

#[cfg(test)]
mod tests {
    use recorder_media::testing::{TestCodec, TestPicture, TestVideo};

    use super::*;

    #[test]
    fn a_picture_is_saved_at_the_video_s_own_size_even_when_the_window_shows_it_smaller() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Deadlock");
        std::fs::create_dir(&game).unwrap();
        // Wider than any picture the player is handed.
        let made = TestVideo {
            width: 2560,
            height: 1440,
            seconds: 2,
            ..TestVideo::new(TestCodec::H264)
        }
        .make();
        let video = game.join("Deadlock 2026-12-01 10-00-00.mp4");
        std::fs::copy(made.path(), &video).unwrap();

        // In the second second, which a test video shows in green.
        let at = Duration::from_millis(1500);
        let file = save_picture(&video, Some(dir.path()), at, SystemTime::now()).unwrap();

        assert_eq!(file.parent(), Some(game.as_path()));
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("Deadlock 20") && name.ends_with(".png"),
            "{name}"
        );
        let picture = image::open(&file).unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (2560, 1440));
        let middle = picture.get_pixel(1280, 720).0;
        assert!(
            middle[1] > 200 && middle[0] < 60 && middle[2] < 60,
            "{middle:?}"
        );
        // The video and the picture, and no working file.
        assert_eq!(std::fs::read_dir(&game).unwrap().count(), 2);
    }

    #[test]
    fn an_hdr_video_s_picture_is_saved_at_normal_brightness() {
        let dir = tempfile::tempdir().unwrap();
        // 203 nits, the white of a page in HDR: mid grey as it is stored,
        // near white once the renderer has brought it down.
        let made = TestVideo {
            hdr: true,
            shows: TestPicture::Flat([148, 148, 148]),
            ..TestVideo::new(TestCodec::Hevc)
        }
        .make();
        let video = dir.path().join("Deadlock 2026-12-01 10-00-00.mp4");
        std::fs::copy(made.path(), &video).unwrap();

        let at = Duration::from_millis(500);
        let file = save_picture(&video, Some(dir.path()), at, SystemTime::now()).unwrap();

        let picture = image::open(&file).unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (320, 240));
        let middle = picture.get_pixel(160, 120).0;
        assert!(middle.iter().all(|&level| level > 230), "{middle:?}");
    }

    #[test]
    fn a_file_that_is_no_video_saves_nothing_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("broken.mp4");
        std::fs::write(&video, b"not a video").unwrap();

        let saved = save_picture(&video, Some(dir.path()), Duration::ZERO, SystemTime::now());

        assert!(saved.is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
