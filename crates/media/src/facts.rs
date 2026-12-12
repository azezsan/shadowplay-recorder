//! What a video file says about itself, read without decoding it.

use std::fmt;
use std::time::Duration;

use ffmpeg_next as ffmpeg;
use ffmpeg_next::ffi;

/// The facts of one video file.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub length: Duration,
    /// `None` for a file with sound only.
    pub picture: Option<PictureFacts>,
    /// In the file's order. Empty for a silent video.
    pub sound_tracks: Vec<SoundTrack>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PictureFacts {
    /// The stored size in pixels, before any scaling for the window.
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub codec: Codec,
    /// Whether the picture is brighter than a normal screen shows: its
    /// transfer curve is PQ or HLG.
    pub hdr: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SoundTrack {
    pub codec: Codec,
    pub channels: u16,
    pub sample_rate: u32,
    /// The track's own title, such as "Game" or "Microphone", if it has one.
    pub title: Option<String>,
}

/// Pictures per second as a fraction, so 59.94 stays exactly 60000/1001.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl FrameRate {
    pub fn new(numerator: u32, denominator: u32) -> Self {
        Self {
            numerator,
            denominator,
        }
    }

    pub fn per_second(self) -> f64 {
        if self.denominator == 0 {
            return 0.0;
        }
        f64::from(self.numerator) / f64::from(self.denominator)
    }

    /// How long one picture stays up. Zero if the rate is unknown.
    pub fn frame_time(self) -> Duration {
        if self.numerator == 0 {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(f64::from(self.denominator) / f64::from(self.numerator))
    }
}

/// How a picture or a sound track is compressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
    Aac,
    Opus,
    /// Any other, by FFmpeg's name for it.
    Other(String),
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
            Codec::Aac => "AAC",
            Codec::Opus => "Opus",
            Codec::Other(name) => name,
        })
    }
}

impl From<ffmpeg::codec::Id> for Codec {
    fn from(id: ffmpeg::codec::Id) -> Self {
        use ffmpeg::codec::Id;
        match id {
            Id::H264 => Codec::H264,
            Id::HEVC => Codec::Hevc,
            Id::AV1 => Codec::Av1,
            Id::AAC => Codec::Aac,
            Id::OPUS => Codec::Opus,
            other => Codec::Other(other.name().to_string()),
        }
    }
}

/// A sound track's title. An MP4 keeps it as the track's `name` (FFmpeg
/// writes a stream's `title` there and reads it back as `name`, and OBS
/// writes its track names there too); other files have a `title`.
pub(crate) fn track_title(tags: &ffmpeg::DictionaryRef) -> Option<String> {
    let title = tags.get("title").or_else(|| tags.get("name"))?;
    Some(title.to_string()).filter(|title| !title.is_empty())
}

pub(crate) fn read(input: &ffmpeg::format::context::Input) -> Facts {
    let length = u64::try_from(input.duration())
        .map(Duration::from_micros)
        .unwrap_or_default();
    let picture = input
        .streams()
        .best(ffmpeg::media::Type::Video)
        .map(|stream| {
            let parameters = stream.parameters();
            // SAFETY: the pointer is the stream's own parameters, alive as
            // long as `input`.
            let raw = unsafe { &*parameters.as_ptr() };
            let rate = match stream.avg_frame_rate() {
                rate if rate.numerator() > 0 => rate,
                _ => stream.rate(),
            };
            PictureFacts {
                width: raw.width.try_into().unwrap_or(0),
                height: raw.height.try_into().unwrap_or(0),
                frame_rate: FrameRate::new(
                    rate.numerator().try_into().unwrap_or(0),
                    rate.denominator().try_into().unwrap_or(0),
                ),
                codec: parameters.id().into(),
                hdr: matches!(
                    raw.color_trc,
                    ffi::AVColorTransferCharacteristic::AVCOL_TRC_SMPTE2084
                        | ffi::AVColorTransferCharacteristic::AVCOL_TRC_ARIB_STD_B67
                ),
            }
        });
    let sound_tracks = input
        .streams()
        .filter(|stream| stream.parameters().medium() == ffmpeg::media::Type::Audio)
        .map(|stream| {
            let parameters = stream.parameters();
            // SAFETY: as above.
            let raw = unsafe { &*parameters.as_ptr() };
            SoundTrack {
                codec: parameters.id().into(),
                channels: raw.ch_layout.nb_channels.try_into().unwrap_or(0),
                sample_rate: raw.sample_rate.try_into().unwrap_or(0),
                title: track_title(&stream.metadata()),
            }
        })
        .collect();
    Facts {
        length,
        picture,
        sound_tracks,
    }
}
