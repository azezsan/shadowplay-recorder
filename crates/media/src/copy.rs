//! Copies of a video made for sharing.
//!
//! - [`cut_out`] copies a part of a video without re-encoding: the
//!   picture and the first sound track as they are. The copy starts on
//!   the key picture at or before the part's start, because a picture
//!   that leans on earlier ones cannot be the first.
//! - [`encode`] re-encodes a part to a [`Recipe`]: H.264 at a picture
//!   size, frame rate and bitrate, with the first sound track kept as it
//!   is or re-encoded as AAC. The H.264 encoders in [`ENCODERS`] are
//!   tried in order and the first that opens is used.
//!
//! Either way the copy is an MP4 with its index first, so that it starts
//! playing before it has fully arrived. It is written beside its final
//! name and takes that name only when it is whole; a copy that failed or
//! was cancelled leaves nothing.
//!
//! What to make (which of the two, and the recipe's numbers) is decided
//! by the core's `share::plan`. An HDR video is brought down to normal
//! brightness by the renderer, which [`encode_through`] takes as the
//! finish of every picture
//! (`docs/adr/0003-one-renderer-for-preview-and-export.md`); [`encode`]
//! by itself re-encodes it washed out.

use std::ffi::c_int;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ffmpeg::format::{Pixel, Sample, sample};
use ffmpeg::software::scaling;
use ffmpeg::{ChannelLayout, Dictionary, Packet, Rational, codec, encoder, ffi, format, frame};
use ffmpeg_next as ffmpeg;

use crate::{DecodeOptions, Decoded, Error, Picture, Sound, SoundFormat, open, open_input};

/// The part of a video a copy holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub start: Duration,
    pub end: Duration,
}

/// What a re-encoded copy is to be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    pub width: u32,
    pub height: u32,
    pub frames_per_second: f64,
    /// The picture's bits a second.
    pub video_bits: u64,
    pub sound: CopySound,
    /// Encode the picture on the processor, whatever else could. Its
    /// encoder is the one known to hold the bits a second asked for, so
    /// the rewrite of a copy that came out too big uses it.
    pub on_the_processor: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopySound {
    /// No sound track.
    Silent,
    /// The video's first sound track, as it is.
    Keep,
    /// The first sound track re-encoded as AAC at this many bits a second.
    Aac(u64),
}

/// How making a copy ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The copy is in its file. `encoder` names what encoded the picture;
    /// `None` when nothing was re-encoded.
    Made { encoder: Option<&'static str> },
    /// Stopped by the cancel flag. No file is left.
    Cancelled,
}

/// An H.264 encoder a copy can be made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encoder {
    /// The name it is reported by.
    pub name: &'static str,
    pub ffmpeg_name: &'static str,
}

/// The H.264 encoders, in the order they are tried: the graphics card's
/// (NVIDIA, then AMD), Windows's own, and the processor. One that FFmpeg
/// was built without, or that this machine cannot run, fails to open and
/// the next is tried.
pub const ENCODERS: [Encoder; 4] = [
    Encoder {
        name: "NVIDIA",
        ffmpeg_name: "h264_nvenc",
    },
    Encoder {
        name: "AMD",
        ffmpeg_name: "h264_amf",
    },
    Encoder {
        name: "Windows",
        ffmpeg_name: "h264_mf",
    },
    Encoder {
        name: "the processor",
        ffmpeg_name: "libx264",
    },
];

/// A key picture at least this often, in seconds.
const KEY_PICTURE_EVERY: f64 = 2.;
/// What re-encoded sound is: 48 kHz stereo.
const SOUND: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};
/// How far ahead of the picture kept sound is written, so that the two
/// lie side by side in the file.
const SOUND_AHEAD: Duration = Duration::from_millis(500);

/// What a plan needs to know of a video's first sound track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirstSound {
    pub aac: bool,
    pub bits_per_second: u64,
}

/// The first sound track of `video`, or `None` for a silent video.
pub fn first_sound(video: &Path) -> Result<Option<FirstSound>, Error> {
    let input = open_input(video)?;
    let Some(stream) = sound_stream(&input) else {
        return Ok(None);
    };
    let parameters = stream.parameters();
    // SAFETY: the stream's own parameters, alive as long as `input`.
    let stated = unsafe { (*parameters.as_ptr()).bit_rate };
    let bits_per_second = match u64::try_from(stated) {
        Ok(stated) if stated > 0 => stated,
        // A container that does not say: an even share of the file is
        // the safe guess, since it only ever makes the plan re-encode.
        _ => u64::try_from(input.bit_rate()).unwrap_or(0),
    };
    Ok(Some(FirstSound {
        aac: parameters.id() == codec::Id::AAC,
        bits_per_second,
    }))
}

fn sound_stream(input: &format::context::Input) -> Option<ffmpeg::Stream<'_>> {
    input
        .streams()
        .find(|stream| stream.parameters().medium() == ffmpeg::media::Type::Audio)
}

/// Copies `part` of `video` into the file `to` without re-encoding.
pub fn cut_out(video: &Path, part: Part, to: &Path, cancel: &AtomicBool) -> Result<Outcome, Error> {
    let file = PartFile::new(to)?;
    let cancelled = write_cut(video, part, &file.path, cancel)?;
    if cancelled {
        return Ok(Outcome::Cancelled);
    }
    file.keep(to)?;
    Ok(Outcome::Made { encoder: None })
}

/// Re-encodes `part` of `video` into the file `to`. `progress` is told
/// how far along it is, from 0 to 1; setting `cancel` stops it.
pub fn encode(
    video: &Path,
    part: Part,
    recipe: &Recipe,
    to: &Path,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Outcome, Error> {
    encode_with(
        video,
        part,
        recipe,
        recipe.width,
        to,
        None,
        progress,
        cancel,
    )
}

/// As [`encode`], with every picture handed to `finish` on its way to the
/// encoder. An HDR video's pictures arrive there with their HDR signal
/// kept ([`Picture::hdr`]), and `finish` must hand back pictures at normal
/// brightness: it is where the renderer brings them down
/// (`docs/adr/0003-one-renderer-for-preview-and-export.md`).
pub fn encode_through(
    video: &Path,
    part: Part,
    recipe: &Recipe,
    to: &Path,
    finish: &mut dyn FnMut(Picture) -> Picture,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Outcome, Error> {
    encode_with(
        video,
        part,
        recipe,
        recipe.width,
        to,
        Some(finish),
        progress,
        cancel,
    )
}

/// As [`encode_through`], with the pictures decoded up to `widest` pixels
/// wide rather than at the copy's width: for a `finish` that draws a frame
/// of another shape from them, such as a vertical 9:16 copy (#67), whose
/// 1080 pixels across are a piece of a wider picture.
#[allow(clippy::too_many_arguments)]
pub fn encode_through_at(
    video: &Path,
    part: Part,
    recipe: &Recipe,
    widest: u32,
    to: &Path,
    finish: &mut dyn FnMut(Picture) -> Picture,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Outcome, Error> {
    encode_with(
        video,
        part,
        recipe,
        widest,
        to,
        Some(finish),
        progress,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn encode_with(
    video: &Path,
    part: Part,
    recipe: &Recipe,
    widest: u32,
    to: &Path,
    finish: Option<&mut dyn FnMut(Picture) -> Picture>,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Outcome, Error> {
    let file = PartFile::new(to)?;
    match write_encoded(
        video, part, recipe, widest, &file.path, finish, progress, cancel,
    )? {
        Some(encoder) => {
            file.keep(to)?;
            Ok(Outcome::Made {
                encoder: Some(encoder),
            })
        }
        None => Ok(Outcome::Cancelled),
    }
}

/// The file a copy is written to until it is whole. Deleted when dropped,
/// unless the copy was kept.
struct PartFile {
    path: PathBuf,
}

impl PartFile {
    fn new(to: &Path) -> Result<Self, Error> {
        let failed = |e| Error::new("could not write the copy", e);
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder).map_err(failed)?;
        }
        let mut name = to.as_os_str().to_os_string();
        // Not a video's name: a folder listing skips it.
        name.push(".part");
        Ok(Self { path: name.into() })
    }

    fn keep(self, to: &Path) -> Result<(), Error> {
        fs::rename(&self.path, to).map_err(|e| Error::new("could not write the copy", e))
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// An MP4 to write, with its index moved to the front when it is done.
fn mp4(file: &Path) -> Result<format::context::Output, Error> {
    format::output_as(file, "mp4").map_err(written)
}

fn index_first() -> Dictionary<'static> {
    let mut options = Dictionary::new();
    options.set("movflags", "+faststart");
    options
}

fn written(error: ffmpeg::Error) -> Error {
    Error::new("could not write the copy", error)
}

fn read(error: ffmpeg::Error) -> Error {
    Error::new("could not read the video", error)
}

/// A new stream in `output` that carries `stream`'s packets as they are.
fn carry(output: &mut format::context::Output, stream: &ffmpeg::Stream) -> Result<usize, Error> {
    let mut carried = output
        .add_stream(encoder::find(codec::Id::None))
        .map_err(written)?;
    carried.set_parameters(stream.parameters());
    // SAFETY: the new stream's own parameters. The tag belongs to the
    // file the stream came from; zero lets the MP4 writer pick its own.
    unsafe {
        (*carried.parameters().as_mut_ptr()).codec_tag = 0;
    }
    Ok(carried.index())
}

/// A time as a timestamp in `time_base` units.
fn stamp(time: f64, time_base: Rational) -> i64 {
    (time * f64::from(time_base.denominator()) / f64::from(time_base.numerator().max(1))).round()
        as i64
}

/// A timestamp in `time_base` units as seconds.
fn time_of(stamp: i64, time_base: Rational) -> f64 {
    stamp as f64 * f64::from(time_base.numerator()) / f64::from(time_base.denominator().max(1))
}

fn seek(input: &mut format::context::Input, stream: usize, to: i64) -> Result<(), Error> {
    // SAFETY: `input` is an open format context and `stream` one of its
    // streams. The flag lands on the key picture at or before `to`.
    let sought = unsafe {
        ffi::av_seek_frame(
            input.as_mut_ptr(),
            stream as c_int,
            to,
            ffi::AVSEEK_FLAG_BACKWARD,
        )
    };
    if sought < 0 {
        return Err(Error::new(
            "could not seek in the video",
            ffmpeg::Error::from(sought),
        ));
    }
    Ok(())
}

/// The first timestamp of `stream`, which its times count from.
fn first_stamp(stream: &ffmpeg::Stream) -> i64 {
    match stream.start_time() {
        ffi::AV_NOPTS_VALUE => 0,
        start => start,
    }
}

/// Writes the cut. Returns whether it was cancelled.
fn write_cut(video: &Path, part: Part, file: &Path, cancel: &AtomicBool) -> Result<bool, Error> {
    let mut input = open_input(video)?;
    let picture = input
        .streams()
        .best(ffmpeg::media::Type::Video)
        .ok_or_else(|| Error::new("could not copy the video", "it has no picture"))?;
    let (picture_in, picture_base, picture_first) =
        (picture.index(), picture.time_base(), first_stamp(&picture));
    let sound = sound_stream(&input).map(|sound| (sound.index(), sound.time_base()));

    let mut output = mp4(file)?;
    let picture_out = carry(&mut output, &input.stream(picture_in).expect("just found"))?;
    let sound_out = match sound {
        Some((index, _)) => Some(carry(&mut output, &input.stream(index).expect("found"))?),
        None => None,
    };
    output.write_header_with(index_first()).map_err(written)?;
    let picture_out_base = output.stream(picture_out).expect("just added").time_base();
    let sound_out_base = sound_out.map(|index| output.stream(index).expect("added").time_base());

    let start = part.start.as_secs_f64();
    let end = part.end.as_secs_f64();
    seek(
        &mut input,
        picture_in,
        picture_first + stamp(start, picture_base),
    )?;
    // Where the copy starts: the time of the first picture written, once
    // it has been read. Sound from before it is left out.
    let mut from: Option<f64> = None;
    let (mut picture_done, mut sound_done) = (false, sound.is_none());
    let mut packet = Packet::empty();
    while !(picture_done && sound_done) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(true);
        }
        match packet.read(&mut input) {
            Ok(()) => {}
            Err(ffmpeg::Error::Eof) => break,
            Err(e) => return Err(read(e)),
        }
        if packet.stream() == picture_in && !picture_done {
            let (Some(shown), Some(decoded)) = (packet.pts(), packet.dts()) else {
                continue;
            };
            let from = *from.get_or_insert(time_of(shown, picture_base));
            // By the order pictures are decoded in: every picture kept
            // then has the ones it leans on.
            if time_of(decoded - picture_first, picture_base) >= end {
                picture_done = true;
                continue;
            }
            let shift = stamp(from, picture_base);
            packet.set_pts(Some(shown - shift));
            packet.set_dts(Some(decoded - shift));
            packet.rescale_ts(picture_base, picture_out_base);
            packet.set_position(-1);
            packet.set_stream(picture_out);
            packet.write_interleaved(&mut output).map_err(written)?;
        } else if let (Some((sound_in, base)), Some(out), Some(out_base), Some(from)) =
            (sound, sound_out, sound_out_base, from)
            && packet.stream() == sound_in
            && !sound_done
        {
            let Some(heard) = packet.pts() else {
                continue;
            };
            let at = time_of(heard, base);
            if at < from {
                continue;
            }
            if at - time_of(picture_first, picture_base) >= end {
                sound_done = true;
                continue;
            }
            let shift = stamp(from, base);
            packet.set_pts(Some(heard - shift));
            packet.set_dts(packet.dts().map(|decoded| decoded - shift));
            packet.rescale_ts(base, out_base);
            packet.set_position(-1);
            packet.set_stream(out);
            packet.write_interleaved(&mut output).map_err(written)?;
        }
    }
    output.write_trailer().map_err(written)?;
    Ok(false)
}

/// Writes the re-encoded copy. Returns the name of the encoder that made
/// the picture, or `None` if it was cancelled.
#[allow(clippy::too_many_arguments)]
fn write_encoded(
    video: &Path,
    part: Part,
    recipe: &Recipe,
    widest: u32,
    file: &Path,
    mut finish: Option<&mut dyn FnMut(Picture) -> Picture>,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Option<&'static str>, Error> {
    let media = open(video)?;
    let mut decoder = media.decoder(DecodeOptions {
        max_width: widest,
        sound: matches!(recipe.sound, CopySound::Aac(_)).then_some(SOUND),
        // Only a finish can bring a kept HDR signal down.
        keep_hdr: finish.is_some(),
        ..DecodeOptions::default()
    })?;
    decoder.seek(part.start)?;

    let mut output = mp4(file)?;
    let global_header = output
        .format()
        .flags()
        .contains(format::Flags::GLOBAL_HEADER);
    let colours = Colours::of(video)?;
    let mut picture = PictureEncoder::open(&mut output, recipe, &colours, global_header)?;
    let mut sound = match recipe.sound {
        CopySound::Silent => SoundCopy::Silent,
        CopySound::Keep => match KeptSound::open(video, part, &mut output)? {
            Some(kept) => SoundCopy::Kept(kept),
            None => SoundCopy::Silent,
        },
        CopySound::Aac(bits) if media.facts().sound_tracks.is_empty() => {
            let _ = bits;
            SoundCopy::Silent
        }
        CopySound::Aac(bits) => {
            SoundCopy::Encoded(SoundEncoder::open(&mut output, bits, global_header)?)
        }
    };
    output.write_header_with(index_first()).map_err(written)?;
    picture.out_base = output.stream(picture.out).expect("just added").time_base();
    match &mut sound {
        SoundCopy::Encoded(sound) => {
            sound.out_base = output.stream(sound.out).expect("just added").time_base();
        }
        SoundCopy::Kept(sound) => {
            sound.out_base = output.stream(sound.out).expect("just added").time_base();
        }
        SoundCopy::Silent => {}
    }

    let length = part
        .end
        .saturating_sub(part.start)
        .max(Duration::from_millis(1));
    let mut picture_done = false;
    let mut sound_done = !matches!(sound, SoundCopy::Encoded(_));
    while !(picture_done && sound_done) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match decoder.next()? {
            Some(Decoded::Picture(decoded)) => {
                if decoded.at >= part.end {
                    picture_done = true;
                    continue;
                }
                let at = decoded.at.saturating_sub(part.start);
                let decoded = match &mut finish {
                    Some(finish) => finish(decoded),
                    None => decoded,
                };
                picture.add(&decoded, at, &mut output)?;
                if let SoundCopy::Kept(kept) = &mut sound {
                    kept.write_until(at + SOUND_AHEAD, &mut output)?;
                }
                progress((at.as_secs_f32() / length.as_secs_f32()).clamp(0., 1.));
            }
            Some(Decoded::Sound(decoded)) => {
                if decoded.at >= part.end {
                    sound_done = true;
                    continue;
                }
                if let SoundCopy::Encoded(sound) = &mut sound {
                    sound.add(decoded, part.end, &mut output)?;
                }
            }
            None => break,
        }
    }
    picture.finish(&mut output)?;
    match &mut sound {
        SoundCopy::Encoded(sound) => sound.finish(&mut output)?,
        SoundCopy::Kept(kept) => kept.write_until(length, &mut output)?,
        SoundCopy::Silent => {}
    }
    output.write_trailer().map_err(written)?;
    Ok(Some(picture.name))
}

/// How the video says its colours are to be read. A copy says the same,
/// since its pictures hold the same colours.
struct Colours {
    space: ffi::AVColorSpace,
    primaries: ffi::AVColorPrimaries,
    transfer: ffi::AVColorTransferCharacteristic,
    range: ffi::AVColorRange,
}

impl Colours {
    fn of(video: &Path) -> Result<Self, Error> {
        let input = open_input(video)?;
        let unspecified = Self {
            space: ffi::AVColorSpace::AVCOL_SPC_UNSPECIFIED,
            primaries: ffi::AVColorPrimaries::AVCOL_PRI_UNSPECIFIED,
            transfer: ffi::AVColorTransferCharacteristic::AVCOL_TRC_UNSPECIFIED,
            range: ffi::AVColorRange::AVCOL_RANGE_UNSPECIFIED,
        };
        let Some(stream) = input.streams().best(ffmpeg::media::Type::Video) else {
            return Ok(unspecified);
        };
        let parameters = stream.parameters();
        // SAFETY: the stream's own parameters, alive as long as `input`.
        let raw = unsafe { &*parameters.as_ptr() };
        let hdr = matches!(
            raw.color_trc,
            ffi::AVColorTransferCharacteristic::AVCOL_TRC_SMPTE2084
                | ffi::AVColorTransferCharacteristic::AVCOL_TRC_ARIB_STD_B67
        );
        if hdr {
            // Eight bits cannot be read as HDR. Left unsaid until the
            // picture is brought down to normal brightness.
            return Ok(unspecified);
        }
        Ok(Self {
            space: raw.color_space,
            primaries: raw.color_primaries,
            transfer: raw.color_trc,
            range: raw.color_range,
        })
    }
}

/// A frame rate as a fraction. Rates such as 59.94 are a whole number
/// over 1.001.
fn rate_of(frames_per_second: f64) -> Rational {
    let whole = frames_per_second.round();
    if (frames_per_second - whole).abs() < 0.005 {
        return Rational::new(whole.max(1.) as i32, 1);
    }
    let film = (frames_per_second * 1.001).round();
    if (frames_per_second * 1.001 - film).abs() < 0.005 {
        return Rational::new(film as i32 * 1000, 1001);
    }
    Rational::new((frames_per_second * 1000.).round() as i32, 1000)
}

struct PictureEncoder {
    encoder: encoder::video::Encoder,
    name: &'static str,
    out: usize,
    out_base: Rational,
    rate: Rational,
    size: (u32, u32),
    /// Made again when the pictures coming in change size.
    scaler: Option<((u32, u32), scaling::Context)>,
    /// The number of the last picture sent, counting at the copy's rate.
    last: Option<i64>,
}

impl PictureEncoder {
    /// Opens the first of [`ENCODERS`] that works and adds its stream.
    fn open(
        output: &mut format::context::Output,
        recipe: &Recipe,
        colours: &Colours,
        global_header: bool,
    ) -> Result<Self, Error> {
        let failed = |e| Error::new("could not encode the copy", e);
        let rate = rate_of(recipe.frames_per_second);
        let frames_a_second = f64::from(rate.numerator()) / f64::from(rate.denominator());
        let mut refused = ffmpeg::Error::EncoderNotFound;
        for candidate in ENCODERS {
            if recipe.on_the_processor && candidate.ffmpeg_name != "libx264" {
                continue;
            }
            let Some(codec) = encoder::find_by_name(candidate.ffmpeg_name) else {
                continue;
            };
            let mut encoder = codec::Context::new_with_codec(codec)
                .encoder()
                .video()
                .map_err(failed)?;
            encoder.set_width(recipe.width);
            encoder.set_height(recipe.height);
            encoder.set_format(Pixel::YUV420P);
            encoder.set_time_base(rate.invert());
            encoder.set_frame_rate(Some(rate));
            encoder.set_gop((frames_a_second * KEY_PICTURE_EVERY).round().max(1.) as u32);
            encoder.set_bit_rate(recipe.video_bits as usize);
            encoder.set_max_bit_rate(recipe.video_bits as usize);
            // SAFETY: the encoder's own context, not yet opened.
            unsafe {
                let raw = encoder.as_mut_ptr();
                // Two seconds of room for a busy moment.
                (*raw).rc_buffer_size = (recipe.video_bits * 2).min(i32::MAX as u64) as c_int;
                (*raw).colorspace = colours.space;
                (*raw).color_primaries = colours.primaries;
                (*raw).color_trc = colours.transfer;
                (*raw).color_range = colours.range;
            }
            if global_header {
                encoder.set_flags(codec::Flags::GLOBAL_HEADER);
            }
            let mut options = Dictionary::new();
            if candidate.ffmpeg_name == "libx264" {
                options.set("preset", "veryfast");
            }
            crate::encoders::opening(candidate.ffmpeg_name);
            match encoder.open_as_with(codec, options) {
                Ok(opened) => {
                    let mut stream = output.add_stream(codec).map_err(written)?;
                    stream.set_parameters(&opened);
                    stream.set_time_base(rate.invert());
                    stream.set_avg_frame_rate(rate);
                    return Ok(Self {
                        out: stream.index(),
                        out_base: rate.invert(),
                        encoder: opened,
                        name: candidate.name,
                        rate,
                        size: (recipe.width, recipe.height),
                        scaler: None,
                        last: None,
                    });
                }
                Err(e) => {
                    log::info!("{} cannot encode this copy: {e}", candidate.name);
                    refused = e;
                }
            }
        }
        Err(failed(refused))
    }

    /// Encodes `picture`, shown `at` from the copy's start, unless the
    /// copy's frame rate has no place for it.
    fn add(
        &mut self,
        picture: &Picture,
        at: Duration,
        output: &mut format::context::Output,
    ) -> Result<(), Error> {
        let failed = |e| Error::new("could not encode the copy", e);
        let frames_a_second = f64::from(self.rate.numerator()) / f64::from(self.rate.denominator());
        // A little past the picture's own time, so that one due exactly
        // on a frame is not rounded into the frame before.
        let number = (at.as_secs_f64() * frames_a_second + 0.01).floor() as i64;
        if self.last.is_some_and(|last| number <= last) {
            return Ok(());
        }
        self.last = Some(number);

        let from = (picture.width, picture.height);
        if !matches!(&self.scaler, Some((size, _)) if *size == from) {
            let scaler = scaling::Context::get(
                Pixel::BGRA,
                from.0,
                from.1,
                Pixel::YUV420P,
                self.size.0,
                self.size.1,
                scaling::Flags::BILINEAR,
            )
            .map_err(failed)?;
            self.scaler = Some((from, scaler));
        }
        let (_, scaler) = self.scaler.as_mut().expect("just set");
        let mut source = frame::Video::new(Pixel::BGRA, from.0, from.1);
        let (stride, row) = (source.stride(0), from.0 as usize * 4);
        for (to, from) in source
            .data_mut(0)
            .chunks_mut(stride)
            .zip(picture.bgra.chunks(row))
        {
            to[..row].copy_from_slice(from);
        }
        let mut scaled = frame::Video::empty();
        scaler.run(&source, &mut scaled).map_err(failed)?;
        scaled.set_pts(Some(number));
        self.encoder.send_frame(&scaled).map_err(failed)?;
        self.write_ready(output)
    }

    fn finish(&mut self, output: &mut format::context::Output) -> Result<(), Error> {
        self.encoder
            .send_eof()
            .map_err(|e| Error::new("could not encode the copy", e))?;
        self.write_ready(output)
    }

    fn write_ready(&mut self, output: &mut format::context::Output) -> Result<(), Error> {
        let mut packet = Packet::empty();
        while self.encoder.receive_packet(&mut packet).is_ok() {
            packet.rescale_ts(self.rate.invert(), self.out_base);
            packet.set_stream(self.out);
            packet.write_interleaved(output).map_err(written)?;
        }
        Ok(())
    }
}

enum SoundCopy {
    Silent,
    Kept(KeptSound),
    Encoded(SoundEncoder),
}

/// The video's first sound track, read a second time beside the decoder
/// and written into the copy as it is.
struct KeptSound {
    input: format::context::Input,
    stream: usize,
    base: Rational,
    /// The time in the video the copy starts at.
    start: f64,
    /// How long the copy is.
    length: f64,
    out: usize,
    out_base: Rational,
    /// Read and not yet due.
    waiting: Option<Packet>,
    ended: bool,
}

impl KeptSound {
    fn open(
        video: &Path,
        part: Part,
        output: &mut format::context::Output,
    ) -> Result<Option<Self>, Error> {
        let mut input = open_input(video)?;
        let Some(stream) = sound_stream(&input) else {
            return Ok(None);
        };
        let (index, base, first) = (stream.index(), stream.time_base(), first_stamp(&stream));
        let out = carry(output, &stream)?;
        let start = part.start.as_secs_f64() + time_of(first, base);
        seek(&mut input, index, stamp(start, base))?;
        Ok(Some(Self {
            input,
            stream: index,
            base,
            start,
            length: part.end.saturating_sub(part.start).as_secs_f64(),
            out,
            out_base: base,
            waiting: None,
            ended: false,
        }))
    }

    /// Writes the sound heard before `until`, counted from the copy's
    /// start.
    fn write_until(
        &mut self,
        until: Duration,
        output: &mut format::context::Output,
    ) -> Result<(), Error> {
        let until = until.as_secs_f64().min(self.length);
        while !self.ended {
            let mut packet = match self.waiting.take() {
                Some(packet) => packet,
                None => {
                    let mut packet = Packet::empty();
                    match packet.read(&mut self.input) {
                        Ok(()) => {}
                        Err(ffmpeg::Error::Eof) => {
                            self.ended = true;
                            break;
                        }
                        Err(e) => return Err(read(e)),
                    }
                    packet
                }
            };
            let Some(heard) = packet.pts().filter(|_| packet.stream() == self.stream) else {
                continue;
            };
            let at = time_of(heard, self.base) - self.start;
            if at < 0. {
                continue;
            }
            if at >= self.length {
                self.ended = true;
                break;
            }
            if at >= until {
                self.waiting = Some(packet);
                break;
            }
            let shift = stamp(self.start, self.base);
            packet.set_pts(Some(heard - shift));
            packet.set_dts(packet.dts().map(|decoded| decoded - shift));
            packet.rescale_ts(self.base, self.out_base);
            packet.set_position(-1);
            packet.set_stream(self.out);
            packet.write_interleaved(output).map_err(written)?;
        }
        Ok(())
    }
}

/// Sound re-encoded as AAC, from the decoder's samples.
struct SoundEncoder {
    encoder: encoder::audio::Encoder,
    out: usize,
    out_base: Rational,
    /// Samples decoded and not yet a whole frame, channels interleaved.
    waiting: Vec<f32>,
    /// Sample frames sent to the encoder: the next frame's timestamp.
    sent: i64,
}

impl SoundEncoder {
    fn open(
        output: &mut format::context::Output,
        bits: u64,
        global_header: bool,
    ) -> Result<Self, Error> {
        let failed = |e| Error::new("could not encode the copy's sound", e);
        let codec = encoder::find(codec::Id::AAC).ok_or(failed(ffmpeg::Error::EncoderNotFound))?;
        let mut encoder = codec::Context::new_with_codec(codec)
            .encoder()
            .audio()
            .map_err(failed)?;
        let base = Rational::new(1, SOUND.sample_rate as i32);
        encoder.set_rate(SOUND.sample_rate as i32);
        encoder.set_channel_layout(ChannelLayout::STEREO);
        encoder.set_format(Sample::F32(sample::Type::Planar));
        encoder.set_bit_rate(bits as usize);
        encoder.set_time_base(base);
        if global_header {
            encoder.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let opened = encoder.open_as(codec).map_err(failed)?;
        let mut stream = output.add_stream(codec).map_err(written)?;
        stream.set_parameters(&opened);
        stream.set_time_base(base);
        Ok(Self {
            out: stream.index(),
            out_base: base,
            encoder: opened,
            waiting: Vec::new(),
            sent: 0,
        })
    }

    /// Takes decoded sound, leaving out what is heard after `end`.
    fn add(
        &mut self,
        sound: Sound,
        end: Duration,
        output: &mut format::context::Output,
    ) -> Result<(), Error> {
        let channels = usize::from(SOUND.channels);
        let room = end.saturating_sub(sound.at).as_secs_f64() * f64::from(SOUND.sample_rate);
        let keep = (room.round() as usize * channels).min(sound.samples.len());
        self.waiting.extend_from_slice(&sound.samples[..keep]);
        let frame = self.encoder.frame_size().max(1) as usize * channels;
        while self.waiting.len() >= frame {
            let samples: Vec<f32> = self.waiting.drain(..frame).collect();
            self.send(&samples, output)?;
        }
        Ok(())
    }

    fn finish(&mut self, output: &mut format::context::Output) -> Result<(), Error> {
        if !self.waiting.is_empty() {
            // The last frame is filled up with silence.
            let frame = self.encoder.frame_size().max(1) as usize * usize::from(SOUND.channels);
            let mut samples = std::mem::take(&mut self.waiting);
            samples.resize(frame, 0.);
            self.send(&samples, output)?;
        }
        self.encoder
            .send_eof()
            .map_err(|e| Error::new("could not encode the copy's sound", e))?;
        self.write_ready(output)
    }

    /// Encodes one frame of interleaved samples.
    fn send(&mut self, samples: &[f32], output: &mut format::context::Output) -> Result<(), Error> {
        let channels = usize::from(SOUND.channels);
        let count = samples.len() / channels;
        let mut frame = frame::Audio::new(
            Sample::F32(sample::Type::Planar),
            count,
            ChannelLayout::STEREO,
        );
        frame.set_rate(SOUND.sample_rate);
        for channel in 0..channels {
            let plane = frame.plane_mut::<f32>(channel);
            for (to, from) in plane.iter_mut().zip(samples.chunks(channels)) {
                *to = from[channel];
            }
        }
        frame.set_pts(Some(self.sent));
        self.sent += count as i64;
        self.encoder
            .send_frame(&frame)
            .map_err(|e| Error::new("could not encode the copy's sound", e))?;
        self.write_ready(output)
    }

    fn write_ready(&mut self, output: &mut format::context::Output) -> Result<(), Error> {
        let mut packet = Packet::empty();
        while self.encoder.receive_packet(&mut packet).is_ok() {
            packet.rescale_ts(Rational::new(1, SOUND.sample_rate as i32), self.out_base);
            packet.set_stream(self.out);
            packet.write_interleaved(output).map_err(written)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_rate_is_a_whole_number_or_one_over_1_001() {
        assert_eq!(rate_of(60.), Rational::new(60, 1));
        assert_eq!(rate_of(30.), Rational::new(30, 1));
        assert_eq!(rate_of(59.94), Rational::new(60000, 1001));
        assert_eq!(rate_of(29.97), Rational::new(30000, 1001));
        assert_eq!(rate_of(23.976), Rational::new(24000, 1001));
        assert_eq!(rate_of(12.5), Rational::new(12500, 1000));
    }
}
