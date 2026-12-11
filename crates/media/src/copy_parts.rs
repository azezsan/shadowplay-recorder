//! Parts of a video written to a new file without decoding anything: the
//! picture and every sound track are copied as they are. This is an
//! export's copy; a shared copy, of one part and one sound track, is
//! `copy::cut_out`.
//!
//! A picture can only be copied from a key frame on, so each part must
//! start on one, and end on one or at the end of the file: its picture is
//! then copied from the one key frame up to the other. Whoever calls
//! [`copy_parts`] has checked that (`recorder_core::edit::export::plan`).
//! Sound is copied by the packet, about a fiftieth of a second each, so a
//! sound track may be cut that much beside the picture.

use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use ffmpeg_next as ffmpeg;
use ffmpeg_next::{Rational, codec, ffi, media};

use crate::decoder::{input_start, micros, seconds};
use crate::{Error, open_input};

/// How far a time may be from a key frame's and still mean that key
/// frame: times are kept to the microsecond.
const SLACK: Duration = Duration::from_millis(1);
const MICROSECONDS: Rational = Rational(1, 1_000_000);

/// Whether a piece of work ran to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finished {
    Whole,
    /// It was told to stop. What it wrote is not a whole file.
    Stopped,
}

/// One stream being copied.
struct Copied {
    /// Its place in the new file.
    to: usize,
    picture: bool,
    from_time_base: Rational,
    to_time_base: Rational,
    /// The last decode time written, in the new file's time base.
    last: Option<i64>,
    /// Where the next packet of sound may start at the earliest.
    next: i64,
    /// This part of it has all been copied.
    done: bool,
}

/// Writes `parts` of `source`, each a stretch of time in it, one after
/// another into an MP4 at `target`, replacing what is there. `progress` is
/// told how far along it is, from 0 to 1, and `stop` is asked between
/// packets whether to give up.
pub fn copy_parts(
    source: &Path,
    target: &Path,
    parts: &[Range<Duration>],
    progress: &mut dyn FnMut(f32),
    stop: &dyn Fn() -> bool,
) -> Result<Finished, Error> {
    let failed = |e| Error::new("could not copy the video", e);
    let mut input = open_input(source)?;
    let start = micros(input_start(&input));
    let mut output = ffmpeg::format::output_as(target, "mp4").map_err(failed)?;

    let picture = input
        .streams()
        .best(media::Type::Video)
        .map(|stream| stream.index());
    let mut copied: Vec<Option<Copied>> = Vec::new();
    for stream in input.streams() {
        let is_picture = Some(stream.index()) == picture;
        if !is_picture && stream.parameters().medium() != media::Type::Audio {
            copied.push(None);
            continue;
        }
        let mut to = output
            .add_stream(codec::encoder::find(codec::Id::None))
            .map_err(failed)?;
        to.set_parameters(stream.parameters());
        to.set_time_base(stream.time_base());
        let mut tags = stream.metadata().to_owned();
        // An MP4 is read with a track's title under `name` and written
        // with it from `title`.
        if let Some(title) = crate::facts::track_title(&stream.metadata()) {
            tags.set("title", &title);
        }
        to.set_metadata(tags);
        // SAFETY: the new stream's parameters are its own. A tag from
        // another kind of file would be refused by the MP4 writer.
        unsafe { (*to.parameters().as_mut_ptr()).codec_tag = 0 };
        copied.push(Some(Copied {
            to: to.index(),
            picture: is_picture,
            from_time_base: stream.time_base(),
            to_time_base: stream.time_base(),
            last: None,
            next: i64::MIN,
            done: false,
        }));
    }
    output.write_header().map_err(failed)?;
    for stream in copied.iter_mut().flatten() {
        if let Some(to) = output.stream(stream.to) {
            stream.to_time_base = to.time_base();
        }
    }

    let length: Duration = parts.iter().map(|part| part.end - part.start).sum();
    let mut before = Duration::ZERO;
    for part in parts {
        // A hair past the start, so that rounding cannot land the seek on
        // the key frame before the one the part starts on.
        let timestamp = micro(part.start + start + SLACK / 2);
        // SAFETY: `input` is an open format context. The flag makes FFmpeg
        // land on the last key frame at or before the timestamp.
        let sought = unsafe {
            ffi::av_seek_frame(
                input.as_mut_ptr(),
                -1,
                timestamp,
                ffi::AVSEEK_FLAG_BACKWARD,
            )
        };
        if sought < 0 {
            return Err(failed(ffmpeg::Error::from(sought)));
        }
        for stream in copied.iter_mut().flatten() {
            stream.done = false;
        }
        // What is added to a time in the file to place it in the result.
        let moved = micro(before) - micro(part.start) - micro(start);
        let mut packet = ffmpeg::Packet::empty();
        loop {
            if stop() {
                return Ok(Finished::Stopped);
            }
            match packet.read(&mut input) {
                Ok(()) => {}
                Err(ffmpeg::Error::Eof) => break,
                Err(e) => return Err(Error::new("could not read the video", e)),
            }
            let Some(Some(stream)) = copied.get_mut(packet.stream()) else {
                continue;
            };
            let Some(shown) = packet.pts().or(packet.dts()) else {
                continue;
            };
            let from = stream.from_time_base;
            let at = seconds(shown, from).saturating_sub(start);
            if stream.picture {
                // From the key frame the part starts on, up to the one it
                // ends on.
                if packet.is_key() && at + SLACK >= part.end {
                    stream.done = true;
                }
                if at + SLACK < part.start {
                    continue;
                }
                let done = at.saturating_sub(part.start).as_secs_f32();
                progress((before.as_secs_f32() + done) / length.as_secs_f32().max(f32::EPSILON));
            } else {
                // A packet of sound belongs to the part its middle is in.
                let middle = at + seconds(packet.duration(), from) / 2;
                if middle >= part.end {
                    stream.done = true;
                }
                if middle < part.start {
                    continue;
                }
            }
            if !stream.done {
                let shift = rescale(moved, MICROSECONDS, from);
                let to = stream.to_time_base;
                let mut shown = rescale(shown + shift, from, to);
                let mut decoded = packet
                    .dts()
                    .map_or(shown, |dts| rescale(dts + shift, from, to));
                let lasts = rescale(packet.duration(), from, to);
                if !stream.picture {
                    // Sound never overlaps what was written before it.
                    shown = shown.max(stream.next);
                    decoded = shown;
                    stream.next = shown + lasts;
                }
                if let Some(last) = stream.last
                    && decoded <= last
                {
                    decoded = last + 1;
                }
                stream.last = Some(decoded);
                packet.set_pts(Some(shown.max(decoded)));
                packet.set_dts(Some(decoded));
                packet.set_duration(lasts);
                packet.set_position(-1);
                packet.set_stream(stream.to);
                packet.write_interleaved(&mut output).map_err(failed)?;
            }
            if copied.iter().flatten().all(|stream| stream.done) {
                break;
            }
        }
        before += part.end - part.start;
    }
    output.write_trailer().map_err(failed)?;
    progress(1.0);
    Ok(Finished::Whole)
}

fn micro(time: Duration) -> i64 {
    i64::try_from(time.as_micros()).unwrap_or(i64::MAX)
}

/// A count of `from` units as a count of `to` units, rounded to nearest.
fn rescale(value: i64, from: Rational, to: Rational) -> i64 {
    // SAFETY: plain arithmetic on its arguments.
    unsafe { ffi::av_rescale_q(value, from.into(), to.into()) }
}
