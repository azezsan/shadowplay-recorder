//! A GIF: frames in, an animated GIF out, with no sound (#63).
//!
//! A GIF holds 256 colours. A [`GifEncoder`] makes one palette for the
//! whole file from a few of its pictures (median cut: the colours the
//! pictures use most get the most entries), and writes every frame in it
//! with a fixed dither pattern, so that a slope of colour does not break
//! into bands and a still area stays still from frame to frame, which is
//! what keeps a GIF small. FFmpeg's own `gif` encoder and muxer write the
//! file; its filters, which would otherwise make the palette, are not
//! linked (`docs/apis/ffmpeg.md`).

use std::path::Path;

use ffmpeg::format::Pixel;
use ffmpeg::{Rational, codec, frame};
use ffmpeg_next as ffmpeg;

use crate::{Error, FrameRate};

/// The colours of the palette. One more entry is see-through, which lets
/// the encoder leave out what did not change since the frame before.
const COLOURS: usize = 255;
const SEE_THROUGH: u8 = 255;
/// Colours are counted to five bits a channel.
const BINS: usize = 1 << 15;
/// A GIF counts time in hundredths of a second.
const TICKS: i32 = 100;
/// How far the dither moves a channel either way, at most: about half
/// the gap between two neighbours of a well-spread palette.
const DITHER: i32 = 5;
/// The dither's pattern, repeated over the picture.
const PATTERN: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// A GIF being written.
pub struct GifEncoder {
    output: ffmpeg::format::context::Output,
    encoder: codec::encoder::video::Encoder,
    width: u32,
    height: u32,
    rate: FrameRate,
    /// The palette as FFmpeg takes it: blue, green, red, alpha.
    palette: Vec<u8>,
    /// The palette entry nearest each five-bit colour.
    nearest: Vec<u8>,
    frames: i64,
    stream_time_base: Rational,
}

// SAFETY: an encoder owns every FFmpeg object it points at and shares
// none, so it may move to another thread. It is not `Sync`.
unsafe impl Send for GifEncoder {}

impl GifEncoder {
    /// Starts writing a GIF at `file`, replacing what is there. `samples`
    /// are some of the pictures it will hold, as [`write_frame`] takes
    /// them: the palette is made from their colours.
    ///
    /// [`write_frame`]: Self::write_frame
    pub fn create(
        file: &Path,
        width: u32,
        height: u32,
        rate: FrameRate,
        samples: &[&[u8]],
    ) -> Result<Self, Error> {
        crate::start_ffmpeg();
        let failed = |e| Error::new("could not write the GIF", e);
        let (width, height) = (width.max(1), height.max(1));
        let rate = Some(rate)
            .filter(|rate| rate.numerator > 0 && rate.denominator > 0)
            .unwrap_or(FrameRate::new(30, 1));
        let colours = palette(samples);
        let nearest = nearest(&colours);
        let mut bytes = Vec::with_capacity(256 * 4);
        for [red, green, blue] in &colours {
            bytes.extend([*blue, *green, *red, 255]);
        }
        // Every entry past the colours is see-through.
        bytes.resize(256 * 4, 0);

        let mut output = ffmpeg::format::output_as(file, "gif").map_err(failed)?;
        let codec = codec::encoder::find_by_name("gif")
            .ok_or_else(|| failed(ffmpeg::Error::EncoderNotFound))?;
        let mut encoder = codec::Context::new_with_codec(codec)
            .encoder()
            .video()
            .map_err(failed)?;
        let time_base = Rational(1, TICKS);
        encoder.set_width(width);
        encoder.set_height(height);
        encoder.set_format(Pixel::PAL8);
        encoder.set_time_base(time_base);
        let encoder = encoder.open_as(codec).map_err(failed)?;
        let mut stream = output.add_stream(codec).map_err(failed)?;
        stream.set_parameters(&encoder);
        stream.set_time_base(time_base);
        let stream = stream.index();
        output.write_header().map_err(failed)?;
        let stream_time_base = output
            .stream(stream)
            .map_or(time_base, |stream| stream.time_base());
        Ok(Self {
            output,
            encoder,
            width,
            height,
            rate,
            palette: bytes,
            nearest,
            frames: 0,
            stream_time_base,
        })
    }

    /// Adds the next frame: `width * height` pixels of four bytes each
    /// (blue, green, red, alpha), rows top to bottom.
    pub fn write_frame(&mut self, bgra: &[u8]) -> Result<(), Error> {
        let failed = |e| Error::new("could not encode a frame of the GIF", e);
        let (width, height) = (self.width as usize, self.height as usize);
        if bgra.len() != width * height * 4 {
            return Err(failed(ffmpeg::Error::InvalidData));
        }
        let mut frame = frame::Video::new(Pixel::PAL8, self.width, self.height);
        let stride = frame.stride(0);
        let indices = frame.data_mut(0);
        for (y, row) in bgra.chunks_exact(width * 4).enumerate() {
            let pattern = PATTERN[y % 4];
            let line = &mut indices[y * stride..y * stride + width];
            for (x, (pixel, index)) in row.as_chunks::<4>().0.iter().zip(line).enumerate() {
                // From -DITHER to +DITHER over the pattern's sixteen steps.
                let nudge = (pattern[x % 4] * 2 - 15) * DITHER / 15;
                let five = |value: u8| ((i32::from(value) + nudge).clamp(0, 255) >> 3) as usize;
                *index = self.nearest[five(pixel[2]) << 10 | five(pixel[1]) << 5 | five(pixel[0])];
            }
        }
        // SAFETY: a PAL8 frame's second plane is its palette, 256 entries
        // of four bytes, which FFmpeg allocated with the frame.
        unsafe {
            let to = (*frame.as_mut_ptr()).data[1];
            std::ptr::copy_nonoverlapping(self.palette.as_ptr(), to, 256 * 4);
        }
        // The frame's place in hundredths of a second.
        let ticks = self.frames as f64 * f64::from(TICKS) * f64::from(self.rate.denominator)
            / f64::from(self.rate.numerator);
        frame.set_pts(Some(ticks.round() as i64));
        self.frames += 1;
        self.encoder.send_frame(&frame).map_err(failed)?;
        self.write_packets()
    }

    /// Writes what is still held back and completes the file.
    pub fn finish(mut self) -> Result<(), Error> {
        let failed = |e| Error::new("could not finish the GIF", e);
        self.encoder.send_eof().map_err(failed)?;
        self.write_packets()?;
        self.output.write_trailer().map_err(failed)
    }

    fn write_packets(&mut self) -> Result<(), Error> {
        let mut packet = ffmpeg::Packet::empty();
        while self.encoder.receive_packet(&mut packet).is_ok() {
            packet.set_stream(0);
            packet.rescale_ts(Rational(1, TICKS), self.stream_time_base);
            packet
                .write_interleaved(&mut self.output)
                .map_err(|e| Error::new("could not write the GIF", e))?;
        }
        Ok(())
    }
}

/// A five-bit colour's count and the sum of the true colours in it.
#[derive(Clone, Copy, Default)]
struct Bin {
    count: u64,
    sum: [u64; 3],
}

/// The palette for `pictures`, as red, green, blue: at most [`COLOURS`].
fn palette(pictures: &[&[u8]]) -> Vec<[u8; 3]> {
    let mut bins = vec![Bin::default(); BINS];
    for picture in pictures {
        for pixel in picture.as_chunks::<4>().0 {
            let (red, green, blue) = (pixel[2], pixel[1], pixel[0]);
            let place =
                usize::from(red >> 3) << 10 | usize::from(green >> 3) << 5 | usize::from(blue >> 3);
            let bin = &mut bins[place];
            bin.count += 1;
            for (sum, value) in bin.sum.iter_mut().zip([red, green, blue]) {
                *sum += u64::from(value);
            }
        }
    }
    let channel = |place: usize, channel: usize| (place >> (10 - 5 * channel)) & 31;
    let used: Vec<usize> = (0..BINS).filter(|place| bins[*place].count > 0).collect();
    if used.is_empty() {
        return vec![[0, 0, 0]];
    }
    // Median cut: the box that spreads furthest is cut in two where half
    // its pixels lie on either side, until there is a box for each colour.
    let mut boxes = vec![used];
    while boxes.len() < COLOURS {
        let spread = |places: &Vec<usize>| {
            (0..3)
                .map(|c| {
                    let values = places.iter().map(|place| channel(*place, c));
                    let (low, high) =
                        values.fold((31, 0), |(low, high), v| (low.min(v), high.max(v)));
                    (high - low, c)
                })
                .max()
                .unwrap_or((0, 0))
        };
        let Some((widest, (_, along))) = boxes
            .iter()
            .enumerate()
            .filter(|(_, places)| places.len() > 1)
            .map(|(place, places)| (place, spread(places)))
            .max_by_key(|(_, (spread, _))| *spread)
        else {
            break;
        };
        let mut places = boxes.swap_remove(widest);
        places.sort_by_key(|place| channel(*place, along));
        let total: u64 = places.iter().map(|place| bins[*place].count).sum();
        let mut before = 0;
        let mut cut = 1;
        for (at, place) in places.iter().enumerate() {
            before += bins[*place].count;
            if before * 2 >= total {
                cut = (at + 1).clamp(1, places.len() - 1);
                break;
            }
        }
        let rest = places.split_off(cut);
        boxes.push(places);
        boxes.push(rest);
    }
    boxes
        .iter()
        .map(|places| {
            let mut all = Bin::default();
            for place in places {
                all.count += bins[*place].count;
                for (sum, part) in all.sum.iter_mut().zip(bins[*place].sum) {
                    *sum += part;
                }
            }
            all.sum.map(|sum| (sum / all.count.max(1)) as u8)
        })
        .collect()
}

/// For each five-bit colour, the entry of `palette` nearest to it.
fn nearest(palette: &[[u8; 3]]) -> Vec<u8> {
    (0..BINS)
        .map(|place| {
            // The middle of the bin.
            let colour =
                [place >> 10 & 31, place >> 5 & 31, place & 31].map(|v| (v << 3 | 4) as i32);
            let far = |entry: &[u8; 3]| -> i32 {
                (0..3)
                    .map(|c| (i32::from(entry[c]) - colour[c]).pow(2))
                    .sum()
            };
            let nearest = palette
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| far(entry));
            nearest.map_or(SEE_THROUGH, |(index, _)| index as u8)
        })
        .collect()
}
