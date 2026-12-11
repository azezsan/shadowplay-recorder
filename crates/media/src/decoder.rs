//! Decoding: a video file in, pictures and sound out, in the file's order.
//!
//! Pictures are decoded on the graphics card when FFmpeg has a hardware
//! decoder for the codec that works on this machine (Direct3D 11 on
//! Windows, VideoToolbox on macOS), and on the processor otherwise. Either
//! way a picture leaves here as BGRA bytes in ordinary memory, scaled down
//! to the width asked for, because that is what the window can draw.
//!
//! ffmpeg-next has no safe wrapper for hardware decoding, scaling into a
//! plain buffer or exact seeking, so those go through its raw bindings.

use std::collections::VecDeque;
use std::ffi::c_int;
use std::path::PathBuf;
use std::ptr;
use std::time::Duration;

use ffmpeg::format::{Pixel, Sample};
use ffmpeg::software::{resampling, scaling};
use ffmpeg::{ChannelLayout, codec, ffi, frame, media};
use ffmpeg_next as ffmpeg;

use crate::growing::Pieces;
use crate::{Error, Facts, Media, open_input};

/// The widest picture the window is given. Wider videos are scaled down.
pub const MAX_PICTURE_WIDTH: u32 = 1920;

/// The graphics-card decoders to try, in order, with the name reported
/// for each. One that FFmpeg was built without, or that this machine
/// lacks, fails to open and the next is tried.
const ACCELERATORS: [(ffi::AVHWDeviceType, &str); 2] = [
    (ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA, "Direct3D 11"),
    (
        ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
        "VideoToolbox",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeOptions {
    /// Pictures wider than this are scaled down, keeping their shape.
    pub max_width: u32,
    /// The format to decode sound into. `None` decodes no sound.
    pub sound: Option<SoundFormat>,
    /// Which of the file's sound tracks to decode, counting from zero.
    pub sound_track: usize,
    /// Whether to try the graphics card first.
    pub hardware: bool,
    /// Whether an HDR video's pictures keep their HDR signal
    /// ([`Picture::hdr`]), for the renderer to bring down to normal
    /// brightness. Without it they come out as eight-bit colour that looks
    /// washed out.
    pub keep_hdr: bool,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            max_width: MAX_PICTURE_WIDTH,
            sound: None,
            sound_track: 0,
            hardware: true,
            keep_hdr: false,
        }
    }
}

/// How sound samples are wanted: 32-bit floats, channels interleaved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug)]
pub enum Decoded {
    Picture(Picture),
    Sound(Sound),
}

/// One picture of the video.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// When it is shown, from the start of the video.
    pub at: Duration,
    /// When the video first shows it. Earlier than `at` only for the first
    /// picture after a seek to a time part-way through its stay.
    pub starts: Duration,
    pub width: u32,
    pub height: u32,
    /// `width * height` pixels, four bytes each: blue, green, red, alpha.
    /// Rows run top to bottom with no padding.
    ///
    /// A picture that kept its HDR signal ([`hdr`](Self::hdr)) holds
    /// something else in the same room: each pixel is one 32-bit number,
    /// low byte first, with red in its lowest ten bits, then green, then
    /// blue. Only the renderer can show that.
    pub bgra: Vec<u8>,
    /// The HDR signal the pixels are still in, for a picture decoded with
    /// [`DecodeOptions::keep_hdr`] from an HDR video. `None` is a picture
    /// at normal brightness, ready for the window.
    pub hdr: Option<HdrSignal>,
}

/// How an HDR video writes brightness down. Its colours are BT.2020's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrSignal {
    /// PQ (SMPTE ST 2084): what HDR10 and game recordings use.
    Pq,
    /// HLG (ARIB STD-B67): what cameras and broadcasts use.
    Hlg,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({:?}, {}x{})", self.at, self.width, self.height)
    }
}

/// A stretch of sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// When its first sample is heard, from the start of the video.
    pub at: Duration,
    /// Samples in the [`SoundFormat`] asked for.
    pub samples: Vec<f32>,
}

impl Media {
    /// Opens the file for decoding, from its start.
    pub fn decoder(&self, options: DecodeOptions) -> Result<Decoder, Error> {
        Decoder::open(self.path().to_path_buf(), options)
    }

    /// The one picture on show at `at`, at most `max_width` wide: what a
    /// thumbnail is made from. A time past the end gives the last picture.
    /// Decoded on the processor, which starts sooner than the graphics
    /// card does for a single picture.
    pub fn still(&self, at: Duration, max_width: u32) -> Result<Picture, Error> {
        let mut decoder = self.decoder(DecodeOptions {
            max_width,
            hardware: false,
            ..DecodeOptions::default()
        })?;
        let one_picture = self
            .facts()
            .picture
            .as_ref()
            .map(|picture| picture.frame_rate.frame_time())
            .unwrap_or_default();
        let last = self.facts().length.saturating_sub(one_picture);
        // The start is tried last: a file whose length is wrong still has
        // a first picture.
        for at in [at.min(last), Duration::ZERO] {
            decoder.seek(at)?;
            while let Some(decoded) = decoder.next()? {
                if let Decoded::Picture(picture) = decoded {
                    return Ok(picture);
                }
            }
        }
        Err(Error::new("could not read a picture", "the video has none"))
    }
}

pub struct Decoder {
    input: ffmpeg::format::context::Input,
    /// The file's own first timestamp, taken off every time reported.
    start: Duration,
    options: DecodeOptions,
    pictures: Option<PictureDecoder>,
    sound: Option<SoundDecoder>,
    /// Decoded and not yet handed out.
    ready: VecDeque<Decoded>,
    /// After a seek: where it asked to be. What comes before is dropped.
    from: Duration,
    ended: bool,
    /// Look back (#89): the pieces of a recording in progress, for a
    /// decoder that follows one, and how many of them `input` reads.
    following: Option<(Pieces, usize)>,
}

// SAFETY: a decoder owns every FFmpeg object it points at and shares none,
// so it may move to another thread. It is not `Sync`.
unsafe impl Send for Decoder {}

impl Decoder {
    fn open(path: PathBuf, options: DecodeOptions) -> Result<Self, Error> {
        let input = open_input(&path)?;
        let start = micros(input_start(&input));
        Self::over(input, start, options, None)
    }

    /// Opens a recording that is still being written, from its start. It
    /// decodes as far as the last piece the recorder has finished and then
    /// has nothing more until [`grown`](Self::grown) finds new pieces. The
    /// file is only read. Fails for a video that is not written in pieces
    /// and for a recording with no whole piece yet.
    pub fn follow(path: &std::path::Path, options: DecodeOptions) -> Result<Self, Error> {
        let pieces = Pieces::open(path)?;
        let input = pieces.input_from(0)?;
        let start = pieces.origin();
        let read = pieces.count();
        Self::over(input, start, options, Some((pieces, read)))
    }

    /// How much of a followed recording is written, as of now. For a
    /// whole video, nothing.
    pub fn written(&mut self) -> Duration {
        self.following
            .as_mut()
            .map_or(Duration::ZERO, |(pieces, _)| {
                pieces.look();
                pieces.length()
            })
    }

    /// Whether more of a followed recording was written since its end was
    /// reached. If so, [`next`](Self::next) has more to give.
    pub fn grown(&mut self) -> Result<bool, Error> {
        let Some((pieces, read)) = &mut self.following else {
            return Ok(false);
        };
        pieces.look();
        if !self.ended || pieces.count() <= *read {
            return Ok(!self.ended);
        }
        // The pieces written since, read on by the same decoders.
        self.input = pieces.input_from(*read)?;
        *read = pieces.count();
        self.ended = false;
        Ok(true)
    }

    /// The video's facts as this decoder's file gives them. A followed
    /// recording's length is what is written of it.
    pub(crate) fn facts(&mut self) -> Facts {
        let mut facts = crate::facts::read(&self.input);
        if self.following.is_some() {
            facts.length = self.written();
        }
        facts
    }

    fn over(
        input: ffmpeg::format::context::Input,
        start: Duration,
        options: DecodeOptions,
        following: Option<(Pieces, usize)>,
    ) -> Result<Self, Error> {
        let pictures = match input.streams().best(media::Type::Video) {
            Some(stream) => Some(PictureDecoder::open(&stream, options)?),
            None => None,
        };
        let sound = match options.sound {
            Some(format) => input
                .streams()
                .filter(|stream| stream.parameters().medium() == media::Type::Audio)
                .nth(options.sound_track)
                .map(|stream| SoundDecoder::open(&stream, format))
                .transpose()?,
            None => None,
        };
        Ok(Self {
            input,
            start,
            options,
            pictures,
            sound,
            ready: VecDeque::new(),
            from: Duration::ZERO,
            ended: false,
            following,
        })
    }

    /// The next picture or stretch of sound, or `None` at the end of the
    /// video. After the end, [`seek`](Self::seek) makes it usable again.
    // Not an `Iterator`: it can fail, and it starts again after a seek.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Decoded>, Error> {
        loop {
            if let Some(decoded) = self.ready.pop_front() {
                return Ok(Some(decoded));
            }
            if self.ended {
                return Ok(None);
            }
            self.decode_more()?;
        }
    }

    /// Continues from `to`: the next picture is the one shown at that
    /// time, and the next sound starts there.
    pub fn seek(&mut self, to: Duration) -> Result<(), Error> {
        if let Some((pieces, read)) = &mut self.following {
            // FFmpeg knows only the pieces it has read through. The list
            // of pieces says which one holds the time, and reading starts
            // over at that piece.
            pieces.look();
            self.input = pieces.input_from(pieces.piece_at(to))?;
            *read = pieces.count();
            self.restart_at(to);
            return Ok(());
        }
        let timestamp = i64::try_from((to + self.start).as_micros()).unwrap_or(i64::MAX);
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
            return Err(Error::new(
                "could not seek in the video",
                ffmpeg::Error::from(sought),
            ));
        }
        self.restart_at(to);
        Ok(())
    }

    /// Forgets what was decoded for another place: what comes next is
    /// what is shown and heard from `to`.
    fn restart_at(&mut self, to: Duration) {
        if let Some(pictures) = &mut self.pictures {
            pictures.decoder.flush();
        }
        if let Some(sound) = &mut self.sound {
            sound.flush();
        }
        self.ready.clear();
        self.from = to;
        self.ended = false;
    }

    /// The graphics-card decoder that made the last picture, or `None` if
    /// the processor did.
    pub fn accelerator(&self) -> Option<&'static str> {
        self.pictures.as_ref().and_then(|p| p.accelerated)
    }

    /// Reads one packet and decodes it, or finishes the decoders at the
    /// end of the file.
    fn decode_more(&mut self) -> Result<(), Error> {
        let mut packet = ffmpeg::Packet::empty();
        match packet.read(&mut self.input) {
            Ok(()) => {
                let index = packet.stream();
                if let Some(pictures) = &mut self.pictures
                    && pictures.stream == index
                {
                    let sent = pictures.decoder.send_packet(&packet);
                    let received = sent.and_then(|()| self.receive_pictures());
                    if let Err(e) = received {
                        self.recover_pictures(e)?;
                    }
                } else if let Some(sound) = &mut self.sound
                    && sound.stream == index
                {
                    // A damaged stretch of sound is skipped, not fatal.
                    if sound.decoder.send_packet(&packet).is_ok() {
                        self.receive_sound();
                    }
                }
            }
            // The end of what is written of a recording in progress: the
            // decoders are left as they are, to go on with the next piece.
            Err(ffmpeg::Error::Eof) if self.following.is_some() => self.ended = true,
            Err(ffmpeg::Error::Eof) => {
                if let Some(pictures) = &mut self.pictures {
                    let _ = pictures.decoder.send_eof();
                    if let Err(e) = self.receive_pictures() {
                        self.recover_pictures(e)?;
                        return Ok(());
                    }
                }
                if let Some(sound) = &mut self.sound {
                    let _ = sound.decoder.send_eof();
                    self.receive_sound();
                }
                self.ended = true;
            }
            Err(e) => return Err(Error::new("could not read the video", e)),
        }
        Ok(())
    }

    fn receive_pictures(&mut self) -> Result<(), ffmpeg::Error> {
        let Some(pictures) = &mut self.pictures else {
            return Ok(());
        };
        let mut decoded = frame::Video::empty();
        loop {
            match pictures.decoder.receive_frame(&mut decoded) {
                Ok(()) => {}
                Err(ffmpeg::Error::Eof) => return Ok(()),
                Err(ffmpeg::Error::Other { errno }) if errno == ffi::EAGAIN => return Ok(()),
                Err(e) => return Err(e),
            }
            let Some(at) = pictures.time_of(&decoded, self.start) else {
                continue;
            };
            // Before a seek's target, and replaced by a later picture
            // before the target is reached: never shown.
            if at + pictures.frame_time <= self.from && !pictures.frame_time.is_zero() {
                pictures.decoded += 1;
                continue;
            }
            let picture = pictures.convert(&decoded, at.max(self.from), at)?;
            self.ready.push_back(Decoded::Picture(picture));
        }
    }

    /// Called when decoding a picture failed. A graphics-card decoder that
    /// has made nothing yet is swapped for the processor and the video is
    /// read again from where it was asked to start; FFmpeg's own AV1
    /// decoder, for one, only works with a graphics card that knows AV1.
    /// Any other failure skips the damaged picture.
    fn recover_pictures(&mut self, error: ffmpeg::Error) -> Result<(), Error> {
        let Some(pictures) = &self.pictures else {
            return Ok(());
        };
        if !(pictures.hardware && pictures.decoded == 0) {
            log::debug!("skipped a picture that could not be decoded: {error}");
            return Ok(());
        }
        log::info!("the graphics card could not decode this video ({error}); using the processor");
        let stream = self
            .input
            .stream(pictures.stream)
            .ok_or_else(|| Error::new("could not decode the video", "its picture is gone"))?;
        let options = DecodeOptions {
            hardware: false,
            ..self.options
        };
        self.pictures = Some(PictureDecoder::open(&stream, options)?);
        self.seek(self.from)
    }

    fn receive_sound(&mut self) {
        let Some(sound) = &mut self.sound else {
            return;
        };
        let mut decoded = frame::Audio::empty();
        while sound.decoder.receive_frame(&mut decoded).is_ok() {
            if let Some(sound) = sound.convert(&decoded, self.start, self.from) {
                self.ready.push_back(Decoded::Sound(sound));
            }
        }
    }
}

struct PictureDecoder {
    stream: usize,
    decoder: codec::decoder::Video,
    time_base: ffmpeg::Rational,
    frame_time: Duration,
    max_width: u32,
    keep_hdr: bool,
    /// Whether a graphics-card decoder was attached when this was opened.
    hardware: bool,
    /// The pixel format of pictures still on the graphics card, and the
    /// name of the decoder that leaves them there.
    hardware_format: Option<(ffi::AVPixelFormat, &'static str)>,
    accelerated: Option<&'static str>,
    /// Pictures decoded since this was opened.
    decoded: u64,
    scaler: Option<Scaler>,
}

/// A converter to the picture's pixels, kept for as long as pictures keep
/// the same shape.
struct Scaler {
    from: (Pixel, u32, u32),
    to: (u32, u32),
    hdr: Option<HdrSignal>,
    context: scaling::Context,
}

impl PictureDecoder {
    fn open(stream: &ffmpeg::Stream, options: DecodeOptions) -> Result<Self, Error> {
        let failed = |e| Error::new("could not decode the video's picture", e);
        let parameters = stream.parameters();
        let id = parameters.id();
        let mut context = codec::Context::from_parameters(parameters.clone()).map_err(failed)?;
        let usual = codec::decoder::find(id);
        // FFmpeg prefers dav1d for AV1, which is processor only. Its own
        // AV1 decoder is the one that can use a graphics card.
        let for_a_card = (options.hardware && id == codec::Id::AV1)
            .then(|| codec::decoder::find_by_name("av1"))
            .flatten();
        let mut codec = for_a_card
            .or(usual)
            .ok_or_else(|| failed(ffmpeg::Error::DecoderNotFound))?;
        let keep_hdr = options.keep_hdr;
        let hardware_format = options
            .hardware
            .then(|| attach_accelerator(&mut context, &codec))
            .flatten();
        // FFmpeg's own AV1 decoder makes no picture and reports no error
        // without a graphics card, so with no device it is not used.
        if hardware_format.is_none()
            && for_a_card.is_some()
            && let Some(usual) = usual
        {
            codec = usual;
            context = codec::Context::from_parameters(parameters).map_err(failed)?;
        }
        if hardware_format.is_none() {
            context.set_threading(codec::threading::Config::kind(
                codec::threading::Type::Frame,
            ));
        }
        let mut decoder = context.decoder();
        decoder.set_packet_time_base(stream.time_base());
        let decoder = decoder
            .open_as(codec)
            .and_then(|opened| opened.video())
            .map_err(failed)?;
        let rate = match stream.avg_frame_rate() {
            rate if rate.numerator() > 0 => rate,
            _ => stream.rate(),
        };
        let frame_time = if rate.numerator() > 0 {
            Duration::from_secs_f64(f64::from(rate.denominator()) / f64::from(rate.numerator()))
        } else {
            Duration::ZERO
        };
        Ok(Self {
            stream: stream.index(),
            decoder,
            time_base: stream.time_base(),
            frame_time,
            max_width: options.max_width.max(2),
            keep_hdr,
            hardware: hardware_format.is_some(),
            hardware_format,
            accelerated: None,
            decoded: 0,
            scaler: None,
        })
    }

    fn time_of(&self, decoded: &frame::Video, start: Duration) -> Option<Duration> {
        let timestamp = decoded.timestamp().or(decoded.pts())?;
        Some(seconds(timestamp, self.time_base).saturating_sub(start))
    }

    /// Brings a decoded picture into memory as BGRA at the size the window
    /// gets, or in its HDR signal when that is kept.
    fn convert(
        &mut self,
        decoded: &frame::Video,
        at: Duration,
        starts: Duration,
    ) -> Result<Picture, ffmpeg::Error> {
        // SAFETY: `decoded` holds a picture the decoder just returned.
        let raw_format = unsafe { (*decoded.as_ptr()).format };
        let mut downloaded = frame::Video::empty();
        let source = match self.hardware_format {
            Some((format, name)) if raw_format == format as c_int => {
                // SAFETY: both frames are valid; FFmpeg allocates the
                // destination's buffers and picks its pixel format.
                let transferred = unsafe {
                    ffi::av_hwframe_transfer_data(downloaded.as_mut_ptr(), decoded.as_ptr(), 0)
                };
                if transferred < 0 {
                    return Err(ffmpeg::Error::from(transferred));
                }
                self.accelerated = Some(name);
                &downloaded
            }
            _ => {
                self.accelerated = None;
                decoded
            }
        };
        self.decoded += 1;

        // What the picture says about itself is on the decoder's frame; a
        // copy brought down from the graphics card does not carry it.
        let hdr = self.keep_hdr.then(|| hdr_signal(decoded)).flatten();
        let from = (source.format(), source.width(), source.height());
        let to = scaled_size(from.1, from.2, self.max_width);
        if !matches!(&self.scaler, Some(s) if s.from == from && s.to == to && s.hdr == hdr) {
            let flags = if to == (from.1, from.2) {
                scaling::Flags::POINT
            } else {
                scaling::Flags::BILINEAR
            };
            // Ten bits a colour for a kept HDR signal: eight would band
            // once the renderer stretches its dark end.
            let pixel = if hdr.is_some() {
                Pixel::X2BGR10LE
            } else {
                Pixel::BGRA
            };
            let mut context =
                scaling::Context::get(from.0, from.1, from.2, pixel, to.0, to.1, flags)?;
            if hdr.is_some() {
                use_hdr_colours(&mut context, decoded);
            }
            self.scaler = Some(Scaler {
                from,
                to,
                hdr,
                context,
            });
        }
        let scaler = self.scaler.as_mut().expect("just set");

        let row = to.0 as usize * 4;
        let size = row * to.1 as usize;
        // Room past the end: the scaler may write whole vector registers.
        let mut bgra = vec![0u8; size + 64];
        let planes = [
            bgra.as_mut_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        ];
        let strides = [row as c_int, 0, 0, 0];
        // SAFETY: the source planes and strides are the frame's own, and
        // the one destination plane holds `to.1` rows of `row` bytes.
        let rows = unsafe {
            let source = source.as_ptr();
            ffi::sws_scale(
                scaler.context.as_mut_ptr(),
                (*source).data.as_ptr().cast(),
                (*source).linesize.as_ptr(),
                0,
                from.2 as c_int,
                planes.as_ptr(),
                strides.as_ptr(),
            )
        };
        if rows < 0 {
            return Err(ffmpeg::Error::from(rows));
        }
        bgra.truncate(size);
        Ok(Picture {
            at,
            starts,
            width: to.0,
            height: to.1,
            bgra,
            hdr,
        })
    }
}

/// The HDR signal a decoded picture says it is in, if any.
fn hdr_signal(decoded: &frame::Video) -> Option<HdrSignal> {
    use ffmpeg::color::TransferCharacteristic;
    match decoded.color_transfer_characteristic() {
        TransferCharacteristic::SMPTE2084 => Some(HdrSignal::Pq),
        TransferCharacteristic::ARIB_STD_B67 => Some(HdrSignal::Hlg),
        _ => None,
    }
}

/// Makes `context` turn an HDR picture's brightness-and-colour planes into
/// red, green and blue with BT.2020's weights (BT.709's if the video asks
/// for them). Left alone, the scaler uses BT.601's, which tints every
/// colour.
fn use_hdr_colours(context: &mut scaling::Context, decoded: &frame::Video) {
    let weights = match decoded.color_space() {
        ffmpeg::color::Space::BT709 => ffi::SWS_CS_ITU709,
        _ => ffi::SWS_CS_BT2020,
    };
    let full_range = decoded.color_range() == ffmpeg::color::Range::JPEG;
    // SAFETY: the context was just made. The table FFmpeg returns is
    // static, and the call copies it. Brightness 0, contrast and
    // saturation 1 (in 16.16 fixed point) change nothing else.
    unsafe {
        let table = ffi::sws_getCoefficients(weights as c_int);
        ffi::sws_setColorspaceDetails(
            context.as_mut_ptr(),
            table,
            c_int::from(full_range),
            table,
            1,
            0,
            1 << 16,
            1 << 16,
        );
    }
}

/// Gives `context` a graphics-card device that `codec` can decode with.
/// Returns the pixel format its pictures will have, and the device's name.
fn attach_accelerator(
    context: &mut codec::Context,
    codec: &ffmpeg::Codec,
) -> Option<(ffi::AVPixelFormat, &'static str)> {
    for (kind, name) in ACCELERATORS {
        for index in 0.. {
            // SAFETY: `codec` is a registered codec; a null answer ends
            // its list of configurations.
            let config = unsafe { ffi::avcodec_get_hw_config(codec.as_ptr(), index) };
            if config.is_null() {
                break;
            }
            // SAFETY: not null, and static for the life of the process.
            let config = unsafe { &*config };
            let by_device =
                config.methods & ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as c_int != 0;
            if !(by_device && config.device_type == kind) {
                continue;
            }
            let mut device = ptr::null_mut();
            // SAFETY: FFmpeg writes a new device reference into `device`
            // on success. The codec context takes it over and frees it
            // with itself.
            unsafe {
                if ffi::av_hwdevice_ctx_create(&mut device, kind, ptr::null(), ptr::null_mut(), 0)
                    < 0
                {
                    break;
                }
                (*context.as_mut_ptr()).hw_device_ctx = device;
            }
            return Some((config.pix_fmt, name));
        }
    }
    None
}

/// The size a picture is shown at: no wider than `max_width`, the same
/// shape, and even on both sides.
fn scaled_size(width: u32, height: u32, max_width: u32) -> (u32, u32) {
    if width <= max_width {
        return (width, height);
    }
    let even = |n: u32| (n.max(2) / 2) * 2;
    let scaled_width = even(max_width);
    let scaled_height = u64::from(height) * u64::from(scaled_width) / u64::from(width.max(1));
    (scaled_width, even(scaled_height as u32))
}

pub(crate) struct SoundDecoder {
    pub(crate) stream: usize,
    pub(crate) decoder: codec::decoder::Audio,
    time_base: ffmpeg::Rational,
    format: SoundFormat,
    resampler: Option<Resampler>,
    /// Where the next sample to come out belongs, once known.
    next_at: Option<Duration>,
}

struct Resampler {
    from: (Sample, i32, u32),
    context: resampling::Context,
}

impl SoundDecoder {
    pub(crate) fn open(stream: &ffmpeg::Stream, format: SoundFormat) -> Result<Self, Error> {
        let failed = |e| Error::new("could not decode the video's sound", e);
        let mut decoder = codec::Context::from_parameters(stream.parameters())
            .map_err(failed)?
            .decoder();
        decoder.set_packet_time_base(stream.time_base());
        Ok(Self {
            stream: stream.index(),
            decoder: decoder.audio().map_err(failed)?,
            time_base: stream.time_base(),
            format,
            resampler: None,
            next_at: None,
        })
    }

    pub(crate) fn flush(&mut self) {
        self.decoder.flush();
        // Whatever the resampler still held belongs before the seek.
        self.resampler = None;
        self.next_at = None;
    }

    /// Resamples a decoded frame, dropping what comes before `from`.
    pub(crate) fn convert(
        &mut self,
        decoded: &frame::Audio,
        start: Duration,
        from: Duration,
    ) -> Option<Sound> {
        let channels = usize::from(self.format.channels);
        let source = (
            decoded.format(),
            decoded.channel_layout().channels(),
            decoded.rate(),
        );
        if !matches!(&self.resampler, Some(r) if r.from == source) {
            let layout = match decoded.channel_layout() {
                layout if layout.is_empty() => ChannelLayout::default(source.1),
                layout => layout,
            };
            let context = resampling::Context::get(
                source.0,
                layout,
                source.2,
                Sample::F32(ffmpeg::format::sample::Type::Packed),
                ChannelLayout::default(i32::from(self.format.channels)),
                self.format.sample_rate,
            )
            .inspect_err(|e| log::warn!("could not convert the video's sound: {e}"))
            .ok()?;
            self.resampler = Some(Resampler {
                from: source,
                context,
            });
        }
        let resampler = self.resampler.as_mut()?;

        let at = match self.next_at {
            Some(at) => at,
            None => {
                let timestamp = decoded.timestamp().or(decoded.pts())?;
                seconds(timestamp, self.time_base).saturating_sub(start)
            }
        };
        // SAFETY: the context is initialised and the frame was just
        // decoded. The output buffer holds as many frames as FFmpeg says
        // this input can produce.
        let mut samples = unsafe {
            let context = resampler.context.as_mut_ptr();
            let room = ffi::swr_get_out_samples(context, decoded.samples() as c_int).max(0);
            let mut samples = vec![0f32; room as usize * channels];
            let out = samples.as_mut_ptr().cast::<u8>();
            let made = ffi::swr_convert(
                context,
                &out,
                room,
                (*decoded.as_ptr()).extended_data.cast(),
                decoded.samples() as c_int,
            );
            samples.truncate(made.max(0) as usize * channels);
            samples
        };
        let rate = f64::from(self.format.sample_rate);
        let length = Duration::from_secs_f64((samples.len() / channels) as f64 / rate);
        self.next_at = Some(at + length);
        if at + length <= from {
            return None;
        }
        if at < from {
            let early = ((from - at).as_secs_f64() * rate).round() as usize;
            samples.drain(..(early * channels).min(samples.len()));
            return (!samples.is_empty()).then_some(Sound { at: from, samples });
        }
        (!samples.is_empty()).then_some(Sound { at, samples })
    }
}

pub(crate) fn input_start(input: &ffmpeg::format::context::Input) -> i64 {
    // SAFETY: `input` is an open format context.
    match unsafe { (*input.as_ptr()).start_time } {
        ffi::AV_NOPTS_VALUE => 0,
        start => start,
    }
}

pub(crate) fn micros(value: i64) -> Duration {
    Duration::from_micros(u64::try_from(value).unwrap_or(0))
}

/// A timestamp in `time_base` units as time. Negative ones count as zero.
pub(crate) fn seconds(timestamp: i64, time_base: ffmpeg::Rational) -> Duration {
    let microseconds = i128::from(timestamp) * 1_000_000 * i128::from(time_base.numerator())
        / i128::from(time_base.denominator().max(1));
    Duration::from_micros(u64::try_from(microseconds).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::scaled_size;

    #[test]
    fn a_picture_is_scaled_only_when_wider_than_the_limit() {
        assert_eq!(scaled_size(1920, 1080, 1920), (1920, 1080));
        assert_eq!(scaled_size(2560, 1440, 1920), (1920, 1080));
        assert_eq!(scaled_size(3440, 1440, 1920), (1920, 802));
        assert_eq!(scaled_size(1280, 720, 1920), (1280, 720));
    }
}
