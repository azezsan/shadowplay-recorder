//! Encoded packets in and out of a video file, without decoding them.
//!
//! - [`write`] puts packets that an encoder made into an MP4 as they are.
//!   It is how a clip is made from what instant replay kept on disk: the
//!   recorder's encoders gave the packets, and nothing is encoded again.
//! - [`read`] takes a video file apart into its packets, which is what
//!   tests feed [`write`] with.
//!
//! Times are in microseconds. H.264 and HEVC packets may be in the form
//! with start codes (Annex B), as OBS's encoders give them, or with
//! lengths, as an MP4 holds them: FFmpeg's MP4 writer tells the two apart
//! by the track's header and converts the first into the second.

use std::ffi::c_int;
use std::path::Path;

use ffmpeg::{Dictionary, Rational, codec, encoder, ffi, format};
use ffmpeg_next as ffmpeg;

use crate::{Error, open_input};

/// The unit of a packet's times: a microsecond.
const MICROSECONDS: Rational = Rational(1, 1_000_000);

/// One track of packets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub kind: TrackKind,
    /// The codec's name as OBS gives it: `h264`, `hevc`, `av1` or `aac`.
    pub codec: String,
    /// The codec's own header, as the encoder gave it.
    pub extradata: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Picture {
        width: u32,
        height: u32,
        /// Pictures a second, as a fraction.
        fps_num: u32,
        fps_den: u32,
    },
    Sound {
        sample_rate: u32,
        channels: u32,
    },
}

/// One encoded picture or stretch of sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    /// Which track it belongs to.
    pub track: usize,
    /// A key picture: one that needs no earlier picture.
    pub key: bool,
    /// When it is shown, in microseconds.
    pub pts: i64,
    /// When it is decoded, in microseconds.
    pub dts: i64,
    pub data: Vec<u8>,
}

fn codec_id(name: &str) -> Option<codec::Id> {
    Some(match name {
        "h264" => codec::Id::H264,
        "hevc" => codec::Id::HEVC,
        "av1" => codec::Id::AV1,
        "aac" => codec::Id::AAC,
        _ => return None,
    })
}

fn codec_name(id: codec::Id) -> Option<&'static str> {
    Some(match id {
        codec::Id::H264 => "h264",
        codec::Id::HEVC => "hevc",
        codec::Id::AV1 => "av1",
        codec::Id::AAC => "aac",
        _ => return None,
    })
}

fn written(error: ffmpeg::Error) -> Error {
    Error::new("could not write the clip", error)
}

fn refused(why: &str) -> Error {
    Error::new("could not write the clip", why)
}

/// Writes `packets` of `tracks` into the MP4 `file`, which must not
/// exist, as they are. The first packet is the clip's start. A packet of
/// a track that is not there is left out. A file that failed is removed.
pub fn write(
    tracks: &[Track],
    packets: &mut dyn Iterator<Item = Packet>,
    file: &Path,
) -> Result<(), Error> {
    if file.exists() {
        return Err(refused("the file exists already"));
    }
    let made = write_into(tracks, packets, file);
    if made.is_err() {
        let _ = std::fs::remove_file(file);
    }
    made
}

fn write_into(
    tracks: &[Track],
    packets: &mut dyn Iterator<Item = Packet>,
    file: &Path,
) -> Result<(), Error> {
    if tracks.is_empty() {
        return Err(refused("there is no track"));
    }
    // Makes sure FFmpeg is set up, as opening a file does.
    crate::start_ffmpeg();
    let mut output = format::output_as(file, "mp4").map_err(written)?;
    for track in tracks {
        add_track(&mut output, track)?;
    }
    let mut options = Dictionary::new();
    // The index first, so that the clip starts playing before it has
    // fully arrived.
    options.set("movflags", "+faststart");
    output.write_header_with(options).map_err(written)?;
    let bases: Vec<Rational> = (0..tracks.len())
        .map(|index| output.stream(index).expect("just added").time_base())
        .collect();

    let mut start = None;
    let mut wrote = 0u64;
    for packet in packets {
        let Some(base) = bases.get(packet.track) else {
            continue;
        };
        let start = *start.get_or_insert(packet.dts);
        let mut out = ffmpeg::Packet::copy(&packet.data);
        out.set_stream(packet.track);
        out.set_pts(Some(packet.pts - start));
        out.set_dts(Some(packet.dts - start));
        if packet.key {
            out.set_flags(ffmpeg::packet::Flags::KEY);
        }
        out.rescale_ts(MICROSECONDS, *base);
        out.set_position(-1);
        out.write_interleaved(&mut output).map_err(written)?;
        wrote += 1;
    }
    if wrote == 0 {
        return Err(refused("there is no packet"));
    }
    output.write_trailer().map_err(written)
}

fn add_track(output: &mut format::context::Output, track: &Track) -> Result<(), Error> {
    let id = codec_id(&track.codec)
        .ok_or_else(|| refused(&format!("the codec {} is not known", track.codec)))?;
    let size =
        c_int::try_from(track.extradata.len()).map_err(|_| refused("a header is too large"))?;
    let mut stream = output
        .add_stream(encoder::find(codec::Id::None))
        .map_err(written)?;
    stream.set_time_base(MICROSECONDS);
    // SAFETY: the new stream's own parameters, which nothing else holds.
    // The header is copied into memory FFmpeg allocated, with the zeroed
    // padding FFmpeg asks for after it, and FFmpeg frees it with the
    // stream. The channel layout is written into the parameters' own.
    unsafe {
        let parameters = stream.parameters().as_mut_ptr();
        (*parameters).codec_id = id.into();
        (*parameters).codec_tag = 0;
        match track.kind {
            TrackKind::Picture {
                width,
                height,
                fps_num,
                fps_den,
            } => {
                (*parameters).codec_type = ffi::AVMediaType::AVMEDIA_TYPE_VIDEO;
                (*parameters).width = c_int::try_from(width).unwrap_or(0);
                (*parameters).height = c_int::try_from(height).unwrap_or(0);
                if fps_num > 0 && fps_den > 0 {
                    (*stream.as_mut_ptr()).avg_frame_rate = ffi::AVRational {
                        num: c_int::try_from(fps_num).unwrap_or(0),
                        den: c_int::try_from(fps_den).unwrap_or(1),
                    };
                }
            }
            TrackKind::Sound {
                sample_rate,
                channels,
            } => {
                (*parameters).codec_type = ffi::AVMediaType::AVMEDIA_TYPE_AUDIO;
                (*parameters).sample_rate = c_int::try_from(sample_rate).unwrap_or(0);
                ffi::av_channel_layout_default(
                    &raw mut (*parameters).ch_layout,
                    c_int::try_from(channels).unwrap_or(2),
                );
                // An AAC packet holds 1024 samples.
                (*parameters).frame_size = 1024;
            }
        }
        if !track.extradata.is_empty() {
            let padded = track.extradata.len() + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
            let header = ffi::av_mallocz(padded).cast::<u8>();
            if header.is_null() {
                return Err(refused("no memory for a header"));
            }
            std::ptr::copy_nonoverlapping(track.extradata.as_ptr(), header, track.extradata.len());
            (*parameters).extradata = header;
            (*parameters).extradata_size = size;
        }
    }
    Ok(())
}

/// The tracks and packets of the video at `file`: its first picture
/// track and every AAC sound track, in the file's order.
pub fn read(file: &Path) -> Result<(Vec<Track>, Vec<Packet>), Error> {
    let mut input = open_input(file)?;
    // Which track each of the file's streams becomes.
    let mut places: Vec<Option<usize>> = Vec::new();
    let mut tracks = Vec::new();
    let mut bases = Vec::new();
    let mut has_picture = false;
    for stream in input.streams() {
        let parameters = stream.parameters();
        // SAFETY: the stream's own parameters, alive as long as `input`;
        // the header is `extradata_size` readable bytes when not null.
        let (kind, extradata) = unsafe {
            let raw = parameters.as_ptr();
            let extradata = match (*raw).extradata.is_null() {
                true => Vec::new(),
                false => std::slice::from_raw_parts(
                    (*raw).extradata,
                    usize::try_from((*raw).extradata_size).unwrap_or(0),
                )
                .to_vec(),
            };
            let kind = match parameters.medium() {
                ffmpeg::media::Type::Video if !has_picture => {
                    let rate = stream.avg_frame_rate();
                    Some(TrackKind::Picture {
                        width: u32::try_from((*raw).width).unwrap_or(0),
                        height: u32::try_from((*raw).height).unwrap_or(0),
                        fps_num: u32::try_from(rate.numerator()).unwrap_or(0),
                        fps_den: u32::try_from(rate.denominator()).unwrap_or(1),
                    })
                }
                ffmpeg::media::Type::Audio => Some(TrackKind::Sound {
                    sample_rate: u32::try_from((*raw).sample_rate).unwrap_or(0),
                    channels: u32::try_from((*raw).ch_layout.nb_channels).unwrap_or(0),
                }),
                _ => None,
            };
            (kind, extradata)
        };
        let track = kind.zip(codec_name(parameters.id()));
        places.push(track.map(|_| tracks.len()));
        if let Some((kind, codec)) = track {
            has_picture |= matches!(kind, TrackKind::Picture { .. });
            bases.push(stream.time_base());
            tracks.push(Track {
                kind,
                codec: codec.into(),
                extradata,
            });
        }
    }

    let mut packets = Vec::new();
    let mut packet = ffmpeg::Packet::empty();
    loop {
        match packet.read(&mut input) {
            Ok(()) => {}
            Err(ffmpeg::Error::Eof) => break,
            Err(e) => return Err(Error::new("could not read the video", e)),
        }
        let Some(track) = places.get(packet.stream()).copied().flatten() else {
            continue;
        };
        let (Some(pts), Some(dts), Some(data)) = (packet.pts(), packet.dts(), packet.data()) else {
            continue;
        };
        let micros = |stamp: i64| {
            // SAFETY: plain arithmetic on two valid fractions.
            unsafe { ffi::av_rescale_q(stamp, bases[track].into(), MICROSECONDS.into()) }
        };
        packets.push(Packet {
            track,
            key: packet.is_key(),
            pts: micros(pts),
            dts: micros(dts),
            data: data.to_vec(),
        });
    }
    Ok((tracks, packets))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::testing::{TestCodec, TestVideo};
    use crate::{Codec, open};

    /// A name in the test folder that no file has.
    fn clip_path(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join("recorder-media-tests");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("packets-{}-{name}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// The pieces of `data` between its four-byte lengths.
    fn pieces(data: &[u8]) -> Vec<&[u8]> {
        let mut pieces = Vec::new();
        let mut at = 0;
        while at + 4 <= data.len() {
            let length = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            pieces.push(&data[at + 4..at + 4 + length]);
            at += 4 + length;
        }
        pieces
    }

    const START: [u8; 4] = [0, 0, 0, 1];

    /// An MP4's H.264 packet as an encoder gives it: start codes in place
    /// of lengths.
    fn with_start_codes(data: &[u8]) -> Vec<u8> {
        pieces(data)
            .into_iter()
            .flat_map(|piece| START.into_iter().chain(piece.iter().copied()))
            .collect()
    }

    /// An MP4's H.264 header as an encoder gives it: the parameter sets
    /// after start codes.
    fn header_with_start_codes(avcc: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = 5;
        for mask in [0x1f, 0xff] {
            let count = avcc[at] & mask;
            at += 1;
            for _ in 0..count {
                let length = usize::from(u16::from_be_bytes([avcc[at], avcc[at + 1]]));
                out.extend(START);
                out.extend(&avcc[at + 2..at + 2 + length]);
                at += 2 + length;
            }
        }
        out
    }

    #[test]
    fn packets_read_from_a_video_and_written_again_are_the_same_video() {
        let source = TestVideo {
            seconds: 3,
            sound_tracks: 2,
            ..TestVideo::new(TestCodec::H264)
        }
        .make();
        let (tracks, packets) = read(source.path()).unwrap();
        assert_eq!(tracks.len(), 3);
        let clip = clip_path("same");

        write(&tracks, &mut packets.clone().into_iter(), &clip).unwrap();

        let facts = open(&clip).unwrap().facts().clone();
        let original = open(source.path()).unwrap().facts().clone();
        let (picture, was) = (facts.picture.unwrap(), original.picture.unwrap());
        assert_eq!(picture.codec, Codec::H264);
        assert_eq!((picture.width, picture.height), (was.width, was.height));
        assert_eq!(facts.sound_tracks.len(), 2);
        assert!(
            (facts.length.as_secs_f64() - 3.).abs() < 0.2,
            "{:?}",
            facts.length
        );
        // Nothing was encoded again: the packets are the ones put in.
        let (_, again) = read(&clip).unwrap();
        assert_eq!(again.len(), packets.len());
        let data = |packets: &[Packet]| -> Vec<Vec<u8>> {
            packets
                .iter()
                .filter(|p| p.track == 0)
                .map(|p| p.data.clone())
                .collect()
        };
        assert_eq!(data(&again), data(&packets));
        std::fs::remove_file(clip).unwrap();
    }

    #[test]
    fn packets_with_start_codes_as_an_encoder_gives_them_become_a_video_that_decodes() {
        let source = TestVideo::new(TestCodec::H264).make();
        let (mut tracks, mut packets) = read(source.path()).unwrap();
        tracks[0].extradata = header_with_start_codes(&tracks[0].extradata);
        for packet in packets.iter_mut().filter(|packet| packet.track == 0) {
            packet.data = with_start_codes(&packet.data);
        }
        let clip = clip_path("start-codes");

        write(&tracks, &mut packets.into_iter(), &clip).unwrap();

        let media = open(&clip).unwrap();
        assert_eq!(media.facts().picture.as_ref().unwrap().codec, Codec::H264);
        // It decodes: a still comes out of it.
        let still = media.still(std::time::Duration::from_secs(1), 320).unwrap();
        assert_eq!(still.width, 320);
        std::fs::remove_file(clip).unwrap();
    }

    #[test]
    fn a_clip_starts_at_its_first_packet() {
        // Long enough for the encoder to make a second key picture.
        let source = TestVideo {
            seconds: 10,
            ..TestVideo::new(TestCodec::H264)
        }
        .make();
        let (tracks, packets) = read(source.path()).unwrap();
        let from = packets
            .iter()
            .position(|p| p.track == 0 && p.key && p.dts >= 1_000_000)
            .expect("a second key picture");
        let clip = clip_path("later");

        write(&tracks, &mut packets[from..].iter().cloned(), &clip).unwrap();

        let length = open(&clip).unwrap().facts().length.as_secs_f64();
        let expected = 10. - packets[from].dts as f64 / 1e6;
        assert!((length - expected).abs() < 0.2, "{length} for {expected}");
        std::fs::remove_file(clip).unwrap();
    }

    #[test]
    fn no_packets_and_unknown_codecs_leave_no_file() {
        let source = TestVideo::new(TestCodec::H264).make();
        let (mut tracks, packets) = read(source.path()).unwrap();
        let clip = clip_path("none");

        assert!(write(&tracks, &mut std::iter::empty(), &clip).is_err());
        assert!(!clip.exists());

        tracks[0].codec = "vp9".into();
        assert!(write(&tracks, &mut packets.into_iter(), &clip).is_err());
        assert!(!clip.exists());
    }

    #[test]
    fn a_file_is_never_written_over() {
        let source = TestVideo::new(TestCodec::H264).make();
        let (tracks, packets) = read(source.path()).unwrap();

        let refused = write(&tracks, &mut packets.into_iter(), source.path());

        assert!(refused.is_err());
        assert!(open(source.path()).is_ok());
    }
}
