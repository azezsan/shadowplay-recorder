//! Every sound track of a video decoded in one pass: what an export reads
//! its sound from.
//!
//! A [`Decoder`](crate::Decoder) gives one sound track beside the
//! pictures. A [`SoundReader`] gives all of them and no pictures, each in
//! a format of its own, and skips the pictures in the file without
//! reading them.

use std::collections::VecDeque;
use std::time::Duration;

use ffmpeg_next as ffmpeg;
use ffmpeg_next::{ffi, frame, media};

use crate::decoder::{SoundDecoder, input_start, micros};
use crate::{Error, Media, Sound, SoundFormat, open_input};

/// A video file opened to decode all of its sound tracks.
pub struct SoundReader {
    input: ffmpeg::format::context::Input,
    /// The file's own first timestamp, taken off every time reported.
    start: Duration,
    /// One per sound track, in the file's order.
    tracks: Vec<SoundDecoder>,
    /// Decoded and not yet handed out, with the track each is from.
    ready: VecDeque<(usize, Sound)>,
    /// After a seek: where it asked to be. What comes before is dropped.
    from: Duration,
    ended: bool,
}

// SAFETY: a reader owns every FFmpeg object it points at and shares none,
// so it may move to another thread. It is not `Sync`.
unsafe impl Send for SoundReader {}

impl Media {
    /// Opens the file to decode every sound track, the track at each place
    /// in `formats` into that format. There must be a format for every
    /// track ([`Facts::sound_tracks`](crate::Facts)).
    pub fn sound_reader(&self, formats: &[SoundFormat]) -> Result<SoundReader, Error> {
        self.reader_of(|track| {
            let format = formats.get(track).ok_or_else(|| {
                Error::new(
                    "could not decode the video's sound",
                    "a track has no format",
                )
            })?;
            Ok(Some(*format))
        })
    }

    // Speed, reverse and hold (#64): the one track a preview is heard by.
    /// Opens the file to decode one sound track alone, the one at `track`
    /// counting from zero, into `format`. The reader calls it track zero.
    /// A file without that track gives a reader with no sound.
    pub fn sound_track_reader(
        &self,
        track: usize,
        format: SoundFormat,
    ) -> Result<SoundReader, Error> {
        self.reader_of(|at| Ok((at == track).then_some(format)))
    }

    /// Opens the file to decode the sound tracks `format_of` gives a
    /// format for, asked with each track's place in the file.
    fn reader_of(
        &self,
        format_of: impl Fn(usize) -> Result<Option<SoundFormat>, Error>,
    ) -> Result<SoundReader, Error> {
        let mut input = open_input(self.path())?;
        let start = micros(input_start(&input));
        let mut tracks = Vec::new();
        let mut place = 0;
        for stream in input.streams() {
            if stream.parameters().medium() != media::Type::Audio {
                continue;
            }
            if let Some(format) = format_of(place)? {
                tracks.push(SoundDecoder::open(&stream, format)?);
            }
            place += 1;
        }
        // Everything but the sound is passed over unread.
        for mut stream in input.streams_mut() {
            if !tracks.iter().any(|track| track.stream == stream.index()) {
                // SAFETY: the stream belongs to the open input.
                unsafe { (*stream.as_mut_ptr()).discard = ffi::AVDiscard::AVDISCARD_ALL };
            }
        }
        Ok(SoundReader {
            input,
            start,
            tracks,
            ready: VecDeque::new(),
            from: Duration::ZERO,
            ended: false,
        })
    }
}

impl SoundReader {
    /// The next stretch of sound and the track it belongs to, counting
    /// from zero, or `None` at the end of the file. Each track's sound
    /// comes in order; the tracks take turns as the file stores them.
    // Not an `Iterator`: it can fail, and it starts again after a seek.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<(usize, Sound)>, Error> {
        loop {
            if let Some(sound) = self.ready.pop_front() {
                return Ok(Some(sound));
            }
            if self.ended || self.tracks.is_empty() {
                return Ok(None);
            }
            let mut packet = ffmpeg::Packet::empty();
            match packet.read(&mut self.input) {
                Ok(()) => {
                    let stream = packet.stream();
                    let track = self.tracks.iter().position(|track| track.stream == stream);
                    // A damaged stretch of sound is skipped, not fatal.
                    if let Some(track) = track
                        && self.tracks[track].decoder.send_packet(&packet).is_ok()
                    {
                        self.receive(track);
                    }
                }
                Err(ffmpeg::Error::Eof) => {
                    for track in 0..self.tracks.len() {
                        let _ = self.tracks[track].decoder.send_eof();
                        self.receive(track);
                    }
                    self.ended = true;
                }
                Err(e) => return Err(Error::new("could not read the video", e)),
            }
        }
    }

    /// Continues from `to`: every track's next sound starts there.
    pub fn seek(&mut self, to: Duration) -> Result<(), Error> {
        let timestamp = i64::try_from((to + self.start).as_micros()).unwrap_or(i64::MAX);
        // SAFETY: `input` is an open format context.
        let sought = unsafe {
            ffi::av_seek_frame(
                self.input.as_mut_ptr(),
                -1,
                timestamp,
                ffi::AVSEEK_FLAG_BACKWARD,
            )
        };
        if sought < 0 {
            return Err(Error::new(
                "could not seek in the video",
                ffmpeg::Error::from(sought),
            ));
        }
        for track in &mut self.tracks {
            track.flush();
        }
        self.ready.clear();
        self.from = to;
        self.ended = false;
        Ok(())
    }

    fn receive(&mut self, track: usize) {
        let mut decoded = frame::Audio::empty();
        let decoder = &mut self.tracks[track];
        while decoder.decoder.receive_frame(&mut decoded).is_ok() {
            if let Some(sound) = decoder.convert(&decoded, self.start, self.from) {
                self.ready.push_back((track, sound));
            }
        }
    }
}
