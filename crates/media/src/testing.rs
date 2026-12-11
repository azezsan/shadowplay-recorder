//! Small videos for tests, made with the `ffmpeg` program when the test
//! runs. No video is committed to the repo.
//!
//! A test video shows one flat colour per second, in the order of
//! [`COLOURS`], so a test can tell from one pixel which second a picture
//! came from. Each sound track is a steady tone.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

/// The colour shown during each second of a test video, as red, green,
/// blue. A video longer than this starts over.
pub const COLOURS: [[u8; 3]; 3] = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestCodec {
    H264,
    Hevc,
    Av1,
}

/// What a test video should be. Start from [`TestVideo::new`].
#[derive(Clone, Debug)]
pub struct TestVideo {
    pub codec: TestCodec,
    pub width: u32,
    pub height: u32,
    pub frame_rate: u32,
    pub seconds: u32,
    pub sound_tracks: u32,
    /// Marks the picture as HDR (ten bits, PQ transfer, BT.2020; HLG if
    /// [`hlg`](Self::hlg) is set too).
    pub hdr: bool,
    /// What the pictures show.
    pub shows: TestPicture,
    // Sharing (#49).
    /// Covers the picture in noise that changes with every frame, so that
    /// the file is as big as a recording of a game and takes as long to
    /// encode. The colours can no longer be told apart by one pixel.
    pub noisy: bool,
    /// With [`hdr`](Self::hdr): the HDR signal is HLG, where it is
    /// otherwise PQ.
    pub hlg: bool,
    // The player's extras (#41).
    /// The titles of the sound tracks, first track first. A track past
    /// the end of the list has no title.
    pub sound_track_titles: Vec<String>,
    // The editor (#61).
    /// A key frame every this many pictures, and nowhere else. `None`
    /// leaves it to the encoder, which for these short videos means the
    /// first picture only.
    pub key_frame_every: Option<u32>,
}

/// What a test video's pictures show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestPicture {
    /// One flat colour per second, in the order of [`COLOURS`].
    Colours,
    /// One flat colour (red, green, blue) throughout.
    Flat([u8; 3]),
    /// Colour bars over grey ramps (FFmpeg's `smptehdbars`), the same in
    /// every picture: something for a drawn frame to be compared by.
    Bars,
    // Speed, reverse and hold (#64).
    /// A test card with a bar that moves and a number that counts the
    /// seconds (FFmpeg's `testsrc`): no two pictures are alike, so a
    /// drawn frame tells which picture of the video it is.
    Moving,
}

impl TestVideo {
    /// Two seconds of 320 by 240 at 30 pictures a second, with one sound
    /// track.
    pub fn new(codec: TestCodec) -> Self {
        Self {
            codec,
            width: 320,
            height: 240,
            frame_rate: 30,
            seconds: 2,
            sound_tracks: 1,
            hdr: false,
            shows: TestPicture::Colours,
            noisy: false,
            hlg: false,
            sound_track_titles: Vec::new(),
            key_frame_every: None,
        }
    }

    /// Makes the file. It is deleted when the returned value is dropped.
    ///
    /// # Panics
    /// If `ffmpeg` cannot be run or fails: a test cannot go on without it.
    pub fn make(&self) -> TestFile {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join("recorder-media-tests");
        std::fs::create_dir_all(&folder).expect("the temp folder can be written");
        let name = format!(
            "{}-{}.mp4",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = folder.join(name);

        let mut command = Command::new(ffmpeg_program());
        command.args(["-hide_banner", "-loglevel", "error", "-y"]);
        let mut filter = String::new();
        let (size, rate) = (format!("{}x{}", self.width, self.height), self.frame_rate);
        match self.shows {
            TestPicture::Colours => {
                for second in 0..self.seconds {
                    let [r, g, b] = COLOURS[second as usize % COLOURS.len()];
                    filter += &format!(
                        "color=c=0x{r:02x}{g:02x}{b:02x}:s={size}:r={rate}:d=1[c{second}];"
                    );
                }
                for second in 0..self.seconds {
                    filter += &format!("[c{second}]");
                }
                filter += &format!("concat=n={}", self.seconds);
            }
            TestPicture::Flat([r, g, b]) => {
                filter += &format!(
                    "color=c=0x{r:02x}{g:02x}{b:02x}:s={size}:r={rate}:d={}",
                    self.seconds
                );
            }
            TestPicture::Moving => {
                filter += &format!("testsrc=s={size}:r={rate}:d={}", self.seconds);
            }
            TestPicture::Bars => {
                filter += &format!("smptehdbars=s={size}:r={rate}:d={}", self.seconds);
            }
        }
        if self.hdr {
            // Tagged in the filter: the output options alone do not reach
            // the file.
            let signal = if self.hlg {
                "arib-std-b67"
            } else {
                "smpte2084"
            };
            filter += &format!(
                ",setparams=color_primaries=bt2020:color_trc={signal}:colorspace=bt2020nc"
            );
        }
        if self.noisy {
            filter += ",noise=alls=40:allf=t";
        }
        filter += "[picture]";
        for track in 0..self.sound_tracks {
            filter += &format!(
                ";sine=frequency={}:sample_rate=48000:duration={}[sound{track}]",
                440 * (track + 1),
                self.seconds
            );
        }
        command.args(["-filter_complex", &filter, "-map", "[picture]"]);
        for track in 0..self.sound_tracks {
            command.args(["-map", &format!("[sound{track}]")]);
        }
        match self.codec {
            TestCodec::H264 => command.args(["-c:v", "libx264", "-preset", "ultrafast"]),
            TestCodec::Hevc => command.args([
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-tag:v",
                "hvc1",
                "-x265-params",
                "log-level=error",
            ]),
            TestCodec::Av1 => command.args(["-c:v", "libsvtav1", "-preset", "12"]),
        };
        if let Some(every) = self.key_frame_every {
            let every = every.to_string();
            command.args(["-g", &every, "-keyint_min", &every]);
            command.args(["-sc_threshold", "0"]);
        }
        if self.hdr {
            command.args(["-pix_fmt", "yuv420p10le"]);
        } else {
            command.args(["-pix_fmt", "yuv420p"]);
        }
        for (track, title) in self.sound_track_titles.iter().enumerate() {
            command.args([format!("-metadata:s:a:{track}"), format!("title={title}")]);
        }
        command.args(["-c:a", "aac"]).arg(&path);

        let output = command
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|e| panic!("could not run {:?}: {e}", ffmpeg_program()));
        assert!(
            output.status.success(),
            "ffmpeg could not make the test video: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        TestFile { path }
    }
}

/// A test video on disk, deleted when dropped.
#[derive(Debug)]
pub struct TestFile {
    path: PathBuf,
}

impl TestFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The `ffmpeg` program of the pinned FFmpeg, which `.cargo/config.toml`
/// points `FFMPEG_DIR` at, or whichever `ffmpeg` is on the path.
fn ffmpeg_program() -> PathBuf {
    std::env::var_os("FFMPEG_DIR")
        .map(|folder| {
            Path::new(&folder)
                .join("bin")
                .join("ffmpeg")
                .with_extension(std::env::consts::EXE_EXTENSION)
        })
        .filter(|program| program.exists())
        .unwrap_or_else(|| "ffmpeg".into())
}
