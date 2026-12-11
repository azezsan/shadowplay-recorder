//! The media area: everything the app does with a video file goes through
//! this crate, and this crate is the only one that talks to FFmpeg.
//!
//! - [`open`] reads a file's [`Facts`] without decoding it.
//! - [`Media::decoder`] gives a [`Decoder`]: pictures as BGRA bytes scaled
//!   for the window, and sound as samples in the format asked for.
//! - [`Media::still`] gives one picture of the video, for a thumbnail.
//! - [`Player`] plays a file: it decodes on its own thread, keeps a short
//!   queue of pictures, and hands out the picture that belongs to the
//!   sound being heard.
//! - [`SoundOut`] is the system's sound output, fed by a player.
//! - `testing` (feature `test-support`) makes small videos for tests.
//! - [`copy`] makes the copies of a video that are shared: a part cut out
//!   as it is, or re-encoded to fit a size.
//! - [`Decoder::follow`] and [`Player::follow`] read a recording while it
//!   is still being written (`growing`).
//!
//! What the project relies on from FFmpeg, and how it is pinned and set
//! up, is in `docs/apis/ffmpeg.md`.

// Sharing (#49).
pub mod copy;
mod decoder;
mod facts;
mod player;
pub mod shutter;
mod sound_out;
#[cfg(feature = "test-support")]
pub mod testing;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Once;

use ffmpeg_next as ffmpeg;

pub use decoder::{
    DecodeOptions, Decoded, Decoder, MAX_PICTURE_WIDTH, Picture, Sound, SoundFormat,
};
pub use facts::{Codec, Facts, FrameRate, PictureFacts, SoundTrack};
pub use player::{Direction, Player, PlayerOptions, Readout, SoundFeed};
pub use sound_out::SoundOut;

// The renderer's side of decoding (#60).
pub use decoder::HdrSignal;
pub use player::PictureFinish;

// Look back (#89): a recording read while it is still being written.
mod growing;

/// Why a file could not be opened, decoded or played.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub(crate) fn new(what: &str, cause: impl fmt::Display) -> Self {
        Self(format!("{what}: {cause}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// A video file that was opened and read. Holds no open file.
#[derive(Clone, Debug)]
pub struct Media {
    path: PathBuf,
    facts: Facts,
}

impl Media {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn facts(&self) -> &Facts {
        &self.facts
    }
}

/// Opens a video file and reads its facts.
pub fn open(path: &Path) -> Result<Media, Error> {
    let input = open_input(path)?;
    Ok(Media {
        path: path.to_path_buf(),
        facts: facts::read(&input),
    })
}

pub(crate) fn open_input(path: &Path) -> Result<ffmpeg::format::context::Input, Error> {
    set_up_ffmpeg();
    ffmpeg::format::input(path).map_err(|e| Error::new("could not open the video", e))
}

/// Makes FFmpeg ready, once.
pub(crate) fn set_up_ffmpeg() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // Registers nothing in a current FFmpeg, but is the library's
        // documented first call. FFmpeg's own messages stay off the
        // terminal; errors come back as values.
        let _ = ffmpeg::init();
        ffmpeg::log::set_level(ffmpeg::log::Level::Fatal);
    });
}
