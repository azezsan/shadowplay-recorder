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
//! - [`PartsDecoder`] decodes stretches of a file as one unbroken video,
//!   and [`Player::open_parts`] plays them: an edit's preview.
//! - [`PacedDecoder`] decodes pieces of a file each at its own pace
//!   (faster, slower, backwards, or one picture that stays), with the
//!   sound's pitch kept ([`PacedSound`]), and [`Player::open_paced`] plays
//!   them: the preview of an edit, and what its export is drawn from.
//! - An export is written by [`copy_parts`] (nothing decoded) or by a
//!   [`FileEncoder`] (H.264 with AAC), with [`SoundReader`] to read every
//!   sound track and [`KeyFrames`] to say where a copy may start.
//! - `testing` (feature `test-support`) makes small videos for tests.
//! - [`copy`] makes the copies of a video that are shared: a part cut out
//!   as it is, or re-encoded to fit a size.
//! - [`Decoder::follow`] and [`Player::follow`] read a recording while it
//!   is still being written (`growing`).
//! - [`packets`] writes encoded packets into an MP4 as they are: a clip
//!   from what instant replay kept on disk.
//! - [`EditSound`] mixes the sound of an edit: levels, fades, added
//!   sounds and cuts that do not click. [`EditDecoder`] is an edit's
//!   pictures, from one video or several, with that sound, and
//!   [`Player::open_edit`] plays it.
//!
//! What the project relies on from FFmpeg, and how it is pinned and set
//! up, is in `docs/apis/ffmpeg.md`.

// Sharing (#49).
pub mod copy;
mod copy_parts;
mod decoder;
mod encoder;
mod facts;
mod key_frames;
// Speed, reverse and hold (#64).
mod paced;
mod paced_sound;
mod parts;
mod player;
pub mod shutter;
mod sound_out;
mod sound_reader;
mod stretch;
#[cfg(feature = "test-support")]
pub mod testing;
// Clips from instant replay kept on disk (#82).
pub mod packets;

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

// The editor's side (#61): the parts of a video as one.
pub use parts::{Decoding, PartsDecoder};
// And what an export is written with.
pub use copy_parts::{Finished, copy_parts};
pub use encoder::{EncodeSettings, EncodedSound, FileEncoder};
pub use key_frames::KeyFrames;
pub use sound_reader::SoundReader;

// Speed, reverse and hold (#64): the pieces of a video, each at its pace.
pub use paced::{Pace, PacedDecoder, Piece};
pub use paced_sound::PacedSound;
// Export options (#63).
pub mod encoders;
mod gif;
pub use encoders::PictureCodec;
pub use gif::GifEncoder;

// The sound of an edit, and an edit of more than one video (#70).
mod edit_decoder;
mod edit_sound;
pub use edit_decoder::{EditDecoder, VideoPieces};
pub use edit_sound::{AddedSound, CUT_FADE, EditSound, SoundBlock, SoundPlan, SoundStretch};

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
    start_ffmpeg();
    ffmpeg::format::input(path).map_err(|e| Error::new("could not open the video", e))
}

/// FFmpeg's first call, made once before anything else is asked of it.
pub(crate) fn start_ffmpeg() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // Registers nothing in a current FFmpeg, but is the library's
        // documented first call. FFmpeg's own messages stay off the
        // terminal; errors come back as values.
        let _ = ffmpeg::init();
        ffmpeg::log::set_level(ffmpeg::log::Level::Fatal);
    });
}
