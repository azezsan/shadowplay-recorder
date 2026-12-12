//! Where a video's key frames are: the pictures a copy without re-encoding
//! can start on.
//!
//! Nothing is decoded and the file is not read through: each question is
//! one seek, which FFmpeg answers from the file's own index.

use std::time::Duration;

use ffmpeg_next as ffmpeg;
use ffmpeg_next::{ffi, media};

use crate::decoder::{input_start, micros, seconds};
use crate::{Error, Media, open_input};

/// A video file opened to be asked about its key frames.
pub struct KeyFrames {
    input: ffmpeg::format::context::Input,
    /// The file's own first timestamp, taken off every time reported.
    start: Duration,
    stream: usize,
    time_base: ffmpeg::Rational,
}

impl Media {
    /// Opens the file to be asked where its key frames are.
    pub fn key_frames(&self) -> Result<KeyFrames, Error> {
        let input = open_input(self.path())?;
        let stream = input
            .streams()
            .best(media::Type::Video)
            .ok_or_else(|| Error::new("could not read the video", "it has no picture"))?;
        let (stream, time_base) = (stream.index(), stream.time_base());
        Ok(KeyFrames {
            start: micros(input_start(&input)),
            input,
            stream,
            time_base,
        })
    }
}

impl KeyFrames {
    /// When the last key frame at or before `time` starts, or `None` if
    /// the file cannot say.
    pub fn before(&mut self, time: Duration) -> Option<Duration> {
        let timestamp = i64::try_from((time + self.start).as_micros()).ok()?;
        // SAFETY: `input` is an open format context. The flag makes FFmpeg
        // land on the last key frame at or before the timestamp.
        let sought = unsafe {
            ffi::av_seek_frame(
                self.input.as_mut_ptr(),
                -1,
                timestamp,
                ffi::AVSEEK_FLAG_BACKWARD,
            )
        };
        if sought < 0 {
            return None;
        }
        let mut packet = ffmpeg::Packet::empty();
        // The first packet of the picture after the seek is the key frame.
        while packet.read(&mut self.input).is_ok() {
            if packet.stream() == self.stream {
                let key_frame = packet.is_key().then(|| packet.pts().or(packet.dts()))??;
                return Some(seconds(key_frame, self.time_base).saturating_sub(self.start));
            }
        }
        None
    }
}
