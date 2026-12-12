//! Encoding: frames and sound in, an MP4 file out, as H.264 with AAC.
//!
//! A [`FileEncoder`] is handed the frames of a video in order, as the BGRA
//! bytes the renderer draws, and each sound track's samples in order. It
//! writes one picture stream and one AAC stream per sound track. It is
//! what an export is encoded with; a shared copy, which is made to a
//! bitrate from one sound track and without the renderer, has its own
//! encoding in `copy`.
//!
//! The picture is encoded by the first of [`EncodeSettings::encoders`]
//! that opens: for a codec that is `encoders::order`, the graphics card's
//! first and the processor's last. Which one opened is
//! [`FileEncoder::name`]. Each is asked for a quality, or for a bitrate
//! when [`EncodeSettings::picture_bits`] gives one.
//!
//! What is written should be interleaved in time: hand over sound and
//! frames for the same moment near each other, not all of one and then
//! all of the other, or FFmpeg holds the early one in memory.

use std::ffi::c_int;
use std::path::Path;
use std::ptr;

use ffmpeg::format::{Pixel, Sample, sample};
use ffmpeg::software::scaling;
use ffmpeg::{ChannelLayout, Dictionary, Rational, codec, ffi, frame};
use ffmpeg_next as ffmpeg;

use crate::encoders::{self, PictureCodec, SetUp, set_up};
use crate::{Error, FrameRate, SoundFormat, SoundTrack};

/// A key frame at least this often, in seconds, so the export seeks well
/// and can itself be trimmed without re-encoding.
const KEY_FRAME_EVERY: f64 = 2.0;
/// The fewest bits a second a picture is encoded at, whatever is asked.
const FEWEST_PICTURE_BITS: u64 = 10_000;
/// AAC's bitrate for each channel of a sound track.
const SOUND_BITS_PER_CHANNEL: usize = 96_000;
/// The sample rates AAC takes. A track at another rate is brought to the
/// first.
const AAC_RATES: [u32; 12] = [
    48_000, 96_000, 88_200, 64_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
];
/// The rate of a video that does not say its own.
const UNKNOWN_RATE: FrameRate = FrameRate {
    numerator: 30,
    denominator: 1,
};

/// What a [`FileEncoder`] writes. Start from [`EncodeSettings::new`].
#[derive(Clone, Debug, PartialEq)]
pub struct EncodeSettings {
    /// The size of the frames handed over, in pixels. An odd side loses
    /// its last row or column: H.264 holds even sizes.
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    /// The sound tracks, in the order they are written.
    pub sound: Vec<EncodedSound>,
    // Export options (#63).
    /// The picture encoders to try, first to last, by FFmpeg's names.
    /// [`EncodeSettings::with_codec`] fills it for a codec.
    pub encoders: Vec<&'static str>,
    /// The picture's bits a second, for a file that must fit a size.
    /// `None` asks the encoder for a quality.
    pub picture_bits: Option<u64>,
    /// Each sound track's bits a second. `None` is 96 kbit/s a channel.
    pub sound_bits: Option<u64>,
}

/// One sound track of an encoded file.
#[derive(Clone, Debug, PartialEq)]
pub struct EncodedSound {
    /// The format of the samples handed over for it.
    pub format: SoundFormat,
    /// The track's title, such as "Game" or "Microphone".
    pub title: Option<String>,
}

impl EncodedSound {
    /// How a track of a source video is written again: its own rate and
    /// channels where AAC takes them, mono or stereo, under its own title.
    pub fn of(track: &SoundTrack) -> Self {
        let sample_rate = if AAC_RATES.contains(&track.sample_rate) {
            track.sample_rate
        } else {
            AAC_RATES[0]
        };
        Self {
            format: SoundFormat {
                sample_rate,
                channels: track.channels.clamp(1, 2),
            },
            title: track.title.clone(),
        }
    }
}

impl EncodeSettings {
    /// A silent video of this size and rate.
    pub fn new(width: u32, height: u32, frame_rate: FrameRate) -> Self {
        Self {
            width,
            height,
            frame_rate,
            sound: Vec::new(),
            encoders: encoders::order(PictureCodec::H264),
            picture_bits: None,
            sound_bits: None,
        }
    }

    /// The same, with the picture as `codec`: its encoders are tried
    /// first, and H.264's when none of them works.
    pub fn with_codec(self, codec: PictureCodec) -> Self {
        Self {
            encoders: encoders::order(codec),
            ..self
        }
    }
}

/// A file being written.
pub struct FileEncoder {
    output: ffmpeg::format::context::Output,
    picture: PictureOut,
    sound: Vec<SoundOut>,
    name: &'static str,
}

// SAFETY: an encoder owns every FFmpeg object it points at and shares
// none, so it may move to another thread. It is not `Sync`.
unsafe impl Send for FileEncoder {}

struct PictureOut {
    stream: usize,
    encoder: codec::encoder::video::Encoder,
    /// The size frames come in at, and the even size they are encoded at.
    from: (u32, u32),
    to: (u32, u32),
    pixel: Pixel,
    scaler: scaling::Context,
    /// Frames handed over so far: the next frame's place in time.
    frames: i64,
    time_base: Rational,
}

struct SoundOut {
    stream: usize,
    encoder: codec::encoder::audio::Encoder,
    channels: usize,
    /// Samples handed over and not yet encoded: AAC takes them a fixed
    /// number at a time.
    waiting: Vec<f32>,
    /// Sample frames encoded so far: the next one's place in time.
    frames: i64,
    time_base: Rational,
}

impl FileEncoder {
    /// Starts writing an MP4 at `file`, replacing what is there.
    pub fn create(file: &Path, settings: &EncodeSettings) -> Result<Self, Error> {
        crate::start_ffmpeg();
        let failed = |e| Error::new("could not write the video", e);
        let mut output = ffmpeg::format::output_as(file, "mp4").map_err(failed)?;
        let (picture, name) = PictureOut::open(&mut output, settings)?;
        let sound = settings
            .sound
            .iter()
            .map(|track| SoundOut::open(&mut output, track, settings.sound_bits))
            .collect::<Result<Vec<_>, _>>()?;
        output.write_header().map_err(failed)?;
        let mut encoder = Self {
            output,
            picture,
            sound,
            name,
        };
        // The muxer may have chosen other time bases than it was asked for.
        encoder.picture.time_base = encoder.stream_time_base(encoder.picture.stream);
        for track in 0..encoder.sound.len() {
            encoder.sound[track].time_base = encoder.stream_time_base(encoder.sound[track].stream);
        }
        Ok(encoder)
    }

    fn stream_time_base(&self, stream: usize) -> Rational {
        self.output
            .stream(stream)
            .map_or(Rational(1, 1), |stream| stream.time_base())
    }

    /// The encoder that makes the picture, by FFmpeg's name for it:
    /// `libx264` is the processor.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Adds the next frame: `width * height` pixels of four bytes each
    /// (blue, green, red, alpha), rows top to bottom, in the size the
    /// encoder was made for.
    pub fn write_frame(&mut self, bgra: &[u8]) -> Result<(), Error> {
        let picture = &mut self.picture;
        let (width, height) = picture.from;
        if bgra.len() != width as usize * height as usize * 4 {
            return Err(Error::new(
                "could not encode a frame",
                "it is not the size the video was started with",
            ));
        }
        let failed = |e| Error::new("could not encode a frame", e);
        let mut converted = frame::Video::new(picture.pixel, picture.to.0, picture.to.1);
        let planes = [bgra.as_ptr(), ptr::null(), ptr::null(), ptr::null()];
        let strides = [(width * 4) as c_int, 0, 0, 0];
        // SAFETY: the one source plane holds `height` rows of `width * 4`
        // bytes, and the destination frame was just allocated at the size
        // and format the scaler was made for.
        let rows = unsafe {
            let to = converted.as_mut_ptr();
            ffi::sws_scale(
                picture.scaler.as_mut_ptr(),
                planes.as_ptr(),
                strides.as_ptr(),
                0,
                height as c_int,
                (*to).data.as_ptr().cast(),
                (*to).linesize.as_ptr(),
            )
        };
        if rows < 0 {
            return Err(failed(ffmpeg::Error::from(rows)));
        }
        converted.set_pts(Some(picture.frames));
        picture.frames += 1;
        picture.encoder.send_frame(&converted).map_err(failed)?;
        self.write_pictures()
    }

    /// Adds the next samples of the sound track at `track`, counting from
    /// zero: 32-bit floats, channels interleaved, in the track's format.
    pub fn write_sound(&mut self, track: usize, samples: &[f32]) -> Result<(), Error> {
        let Some(sound) = self.sound.get_mut(track) else {
            return Err(Error::new(
                "could not encode sound",
                "the video was started without this track",
            ));
        };
        sound.waiting.extend_from_slice(samples);
        self.write_sound_frames(track, false)
    }

    /// How many sample frames of the sound track at `track` were handed
    /// over so far.
    pub fn sound_written(&self, track: usize) -> u64 {
        self.sound.get(track).map_or(0, |sound| {
            sound.frames as u64 + (sound.waiting.len() / sound.channels) as u64
        })
    }

    /// Writes what is still held back and completes the file.
    pub fn finish(mut self) -> Result<(), Error> {
        let failed = |e| Error::new("could not finish the video", e);
        self.picture.encoder.send_eof().map_err(failed)?;
        self.write_pictures()?;
        for track in 0..self.sound.len() {
            self.write_sound_frames(track, true)?;
            self.sound[track].encoder.send_eof().map_err(failed)?;
            self.write_sound_packets(track)?;
        }
        self.output.write_trailer().map_err(failed)
    }

    /// Writes every picture packet the encoder has ready.
    fn write_pictures(&mut self) -> Result<(), Error> {
        let picture = &mut self.picture;
        let from = Rational(
            picture.encoder.time_base().numerator(),
            picture.encoder.time_base().denominator(),
        );
        let mut packet = ffmpeg::Packet::empty();
        while picture.encoder.receive_packet(&mut packet).is_ok() {
            packet.set_stream(picture.stream);
            packet.rescale_ts(from, picture.time_base);
            packet
                .write_interleaved(&mut self.output)
                .map_err(|e| Error::new("could not write the video", e))?;
        }
        Ok(())
    }

    /// Encodes the waiting samples of a track a whole AAC frame at a time,
    /// and at the end what is left as a last short one.
    fn write_sound_frames(&mut self, track: usize, last: bool) -> Result<(), Error> {
        let failed = |e| Error::new("could not encode sound", e);
        loop {
            let sound = &mut self.sound[track];
            let waiting = sound.waiting.len() / sound.channels;
            let whole = sound.encoder.frame_size() as usize;
            let frames = match waiting {
                0 => break,
                waiting if waiting >= whole && whole > 0 => whole,
                waiting if last || whole == 0 => waiting,
                _ => break,
            };
            let layout = ChannelLayout::default(sound.channels as i32);
            let mut encoded = frame::Audio::new(Sample::F32(sample::Type::Planar), frames, layout);
            encoded.set_rate(sound.encoder.rate());
            encoded.set_pts(Some(sound.frames));
            for channel in 0..sound.channels {
                let plane = encoded.plane_mut::<f32>(channel);
                let samples = sound.waiting.iter().skip(channel).step_by(sound.channels);
                for (to, from) in plane.iter_mut().zip(samples) {
                    *to = *from;
                }
            }
            sound.waiting.drain(..frames * sound.channels);
            sound.frames += frames as i64;
            sound.encoder.send_frame(&encoded).map_err(failed)?;
            self.write_sound_packets(track)?;
        }
        Ok(())
    }

    fn write_sound_packets(&mut self, track: usize) -> Result<(), Error> {
        let sound = &mut self.sound[track];
        let from = Rational(1, sound.encoder.rate() as i32);
        let mut packet = ffmpeg::Packet::empty();
        while sound.encoder.receive_packet(&mut packet).is_ok() {
            packet.set_stream(sound.stream);
            packet.rescale_ts(from, sound.time_base);
            packet
                .write_interleaved(&mut self.output)
                .map_err(|e| Error::new("could not write the video", e))?;
        }
        Ok(())
    }
}

impl PictureOut {
    /// Opens the first picture encoder that will, and gives the file its
    /// picture stream.
    fn open(
        output: &mut ffmpeg::format::context::Output,
        settings: &EncodeSettings,
    ) -> Result<(Self, &'static str), Error> {
        let failed = |e| Error::new("could not encode the video's picture", e);
        let even = |side: u32| (side.max(2) / 2) * 2;
        let from = (settings.width.max(1), settings.height.max(1));
        let to = (even(settings.width), even(settings.height));
        let rate = Some(settings.frame_rate)
            .filter(|rate| rate.numerator > 0 && rate.denominator > 0)
            .unwrap_or(UNKNOWN_RATE);
        let per_second = Rational(rate.numerator as i32, rate.denominator as i32);
        let time_base = Rational(rate.denominator as i32, rate.numerator as i32);
        let global_header = output
            .format()
            .flags()
            .contains(ffmpeg::format::Flags::GLOBAL_HEADER);

        let mut last = ffmpeg::Error::EncoderNotFound;
        for name in settings.encoders.iter().copied() {
            let SetUp {
                pixel,
                options,
                takes_a_maximum,
            } = set_up(name, settings.picture_bits.is_some());
            let Some(codec) = codec::encoder::find_by_name(name) else {
                continue;
            };
            let mut encoder = codec::Context::new_with_codec(codec)
                .encoder()
                .video()
                .map_err(failed)?;
            encoder.set_width(to.0);
            encoder.set_height(to.1);
            encoder.set_format(pixel);
            encoder.set_time_base(time_base);
            encoder.set_frame_rate(Some(per_second));
            encoder.set_gop((rate.per_second() * KEY_FRAME_EVERY).round().max(1.0) as u32);
            if global_header {
                encoder.set_flags(codec::Flags::GLOBAL_HEADER);
            }
            if let Some(bits) = settings.picture_bits {
                // No encoder opens for next to nothing.
                let bits = bits.clamp(FEWEST_PICTURE_BITS, i32::MAX as u64 / 2) as usize;
                encoder.set_bit_rate(bits);
                if takes_a_maximum {
                    encoder.set_max_bit_rate(bits);
                    // SAFETY: the encoder's own context, not yet opened.
                    // Two seconds of room for a busy moment.
                    unsafe { (*encoder.as_mut_ptr()).rc_buffer_size = (bits * 2) as c_int };
                }
            }
            let mut asked = Dictionary::new();
            for (key, value) in options {
                asked.set(key, value);
            }
            crate::encoders::opening(name);
            let encoder = match encoder.open_as_with(codec, asked) {
                Ok(encoder) => encoder,
                Err(e) => {
                    log::debug!("the encoder {name} did not open: {e}");
                    last = e;
                    continue;
                }
            };
            let scaler = scaling::Context::get(
                Pixel::BGRA,
                from.0,
                from.1,
                pixel,
                to.0,
                to.1,
                scaling::Flags::BILINEAR,
            )
            .map_err(failed)?;
            let mut stream = output.add_stream(codec).map_err(failed)?;
            stream.set_parameters(&encoder);
            stream.set_time_base(time_base);
            stream.set_avg_frame_rate(per_second);
            if codec.id() == codec::Id::HEVC {
                // The name players outside FFmpeg know HEVC in an MP4 by.
                // SAFETY: the stream was just added and is this output's.
                unsafe {
                    (*(*stream.as_mut_ptr()).codecpar).codec_tag = u32::from_le_bytes(*b"hvc1");
                }
            }
            let picture = Self {
                stream: stream.index(),
                encoder,
                from,
                to,
                pixel,
                scaler,
                frames: 0,
                time_base,
            };
            return Ok((picture, name));
        }
        Err(failed(last))
    }
}

impl SoundOut {
    fn open(
        output: &mut ffmpeg::format::context::Output,
        track: &EncodedSound,
        bits: Option<u64>,
    ) -> Result<Self, Error> {
        let failed = |e| Error::new("could not encode the video's sound", e);
        let codec = codec::encoder::find(codec::Id::AAC)
            .ok_or_else(|| failed(ffmpeg::Error::EncoderNotFound))?;
        let channels = usize::from(track.format.channels.max(1));
        let rate = track.format.sample_rate as i32;
        let mut encoder = codec::Context::new_with_codec(codec)
            .encoder()
            .audio()
            .map_err(failed)?;
        encoder.set_rate(rate);
        encoder.set_channel_layout(ChannelLayout::default(channels as i32));
        encoder.set_format(Sample::F32(sample::Type::Planar));
        encoder.set_bit_rate(bits.map_or(SOUND_BITS_PER_CHANNEL * channels, |bits| bits as usize));
        encoder.set_time_base(Rational(1, rate));
        if output
            .format()
            .flags()
            .contains(ffmpeg::format::Flags::GLOBAL_HEADER)
        {
            encoder.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let encoder = encoder.open_as(codec).map_err(failed)?;
        let mut stream = output.add_stream(codec).map_err(failed)?;
        stream.set_parameters(&encoder);
        stream.set_time_base(Rational(1, rate));
        if let Some(title) = &track.title {
            let mut names = Dictionary::new();
            // An MP4 keeps this as the track's name.
            names.set("title", title);
            stream.set_metadata(names);
        }
        Ok(Self {
            stream: stream.index(),
            encoder,
            channels,
            waiting: Vec::new(),
            frames: 0,
            time_base: Rational(1, rate),
        })
    }
}
