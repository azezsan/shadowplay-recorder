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
    // Look back (#89).
    /// Written the way a recording in progress is: in pieces, one per
    /// second, each whole by itself, with no index at the end to wait for.
    pub in_pieces: bool,
    // The sound of an edit (#70).
    /// The pitch of the first sound track's tone, in hertz. The second
    /// track's is twice that, the third's three times, and so on.
    pub tone: u32,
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
    /// A test pattern with a clock and a count of its pictures written in
    /// its top left corner (FFmpeg's `testsrc2`): something to read.
    Words,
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
            in_pieces: false,
            tone: 440,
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
            TestPicture::Words => {
                filter += &format!("testsrc2=s={size}:r={rate}:d={}", self.seconds);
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
                self.tone * (track + 1),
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
        if self.in_pieces {
            command.args(["-g", &self.frame_rate.to_string()]);
            command.args(["-movflags", "+frag_keyframe+empty_moov+default_base_moof"]);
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

// Look back (#89).
/// A recording in progress: a copy of a test video made
/// [`in_pieces`](TestVideo::in_pieces) that a test writes one piece at a
/// time, as a recorder does. Deleted when dropped.
#[derive(Debug)]
pub struct BeingWritten {
    path: PathBuf,
    whole: Vec<u8>,
    /// Where the part before the first piece ends, then where each piece
    /// ends.
    ends: Vec<usize>,
    written: usize,
}

impl BeingWritten {
    /// Starts the copy with what a recorder writes before its first
    /// piece, and no piece.
    ///
    /// # Panics
    /// If `video` is not in pieces.
    pub fn of(video: &TestFile) -> Self {
        let whole = std::fs::read(video.path()).expect("the test video can be read");
        let mut ends = Vec::new();
        let mut at = 0;
        while at + 8 <= whole.len() {
            let size = u32::from_be_bytes(whole[at..at + 4].try_into().expect("four bytes"));
            let kind = &whole[at + 4..at + 8];
            match kind {
                b"moof" => {
                    if ends.is_empty() {
                        ends.push(at);
                    }
                }
                // A piece is its `moof` and the `mdat` after it.
                b"mdat" if !ends.is_empty() => ends.push(at + size as usize),
                _ if !ends.is_empty() => break,
                _ => {}
            }
            at += size as usize;
        }
        assert!(ends.len() > 1, "the test video is not in pieces");
        let path = video.path().with_extension("written.mp4");
        std::fs::write(&path, &whole[..ends[0]]).expect("the temp folder can be written");
        Self {
            path,
            written: ends[0],
            whole,
            ends,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How many pieces the whole video has.
    pub fn pieces(&self) -> usize {
        self.ends.len() - 1
    }

    /// Writes on until `pieces` pieces are whole.
    pub fn write_up_to(&mut self, pieces: usize) {
        self.write_to(self.ends[pieces.min(self.pieces())]);
    }

    /// Writes the first half of the next piece, as a reader finds a file
    /// while the recorder is in the middle of a write.
    pub fn write_half_a_piece(&mut self) {
        let next = self.ends.iter().find(|end| **end > self.written);
        if let Some(next) = next {
            self.write_to(self.written + (next - self.written) / 2);
        }
    }

    /// What has been written so far, as it is on disk.
    pub fn on_disk(&self) -> Vec<u8> {
        std::fs::read(&self.path).expect("the copy can be read")
    }

    /// The same bytes of the video the copy was made from.
    pub fn as_made(&self) -> &[u8] {
        &self.whole[..self.written]
    }

    fn write_to(&mut self, end: usize) {
        use std::io::Write;
        let mut file = std::fs::File::options()
            .append(true)
            .open(&self.path)
            .expect("the copy can be opened");
        file.write_all(&self.whole[self.written..end])
            .expect("the copy can be written");
        self.written = end;
    }
}

impl Drop for BeingWritten {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

// The sound of an edit (#70).
/// A sound file for a test: a steady tone, as loud as a test video's, in
/// a WAV file.
#[derive(Clone, Copy, Debug)]
pub struct TestSound {
    pub hertz: u32,
    pub seconds: u32,
}

impl TestSound {
    /// Makes the file. It is deleted when the returned value is dropped.
    ///
    /// # Panics
    /// If `ffmpeg` cannot be run or fails: a test cannot go on without it.
    pub fn make(&self) -> TestFile {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join("recorder-media-tests");
        std::fs::create_dir_all(&folder).expect("the temp folder can be written");
        let name = format!(
            "{}-sound-{}.wav",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = folder.join(name);
        let tone = format!(
            "sine=frequency={}:sample_rate=48000:duration={}",
            self.hertz, self.seconds
        );
        let output = Command::new(ffmpeg_program())
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", &tone, "-c:a", "pcm_s16le"])
            .arg(&path)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|e| panic!("could not run {:?}: {e}", ffmpeg_program()));
        assert!(
            output.status.success(),
            "ffmpeg could not make the test sound: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        TestFile { path }
    }
}
