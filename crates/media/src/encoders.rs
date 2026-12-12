//! Which picture encoders an export tries, in which order, and how each
//! is set up (#63).
//!
//! [`order`] is the list for a codec: that codec on NVIDIA's cards, on
//! AMD's and by Windows's own encoder, then H.264 on the graphics card,
//! then the processor. An encoder FFmpeg was built without, or that this
//! PC cannot run, fails to open and the next is tried; so does one that
//! fails while it encodes (the export starts over with the rest of the
//! list). The file may therefore be H.264 where another codec was asked
//! for: an export that plays beats none.
//!
//! Each encoder is asked for a quality, or for a bitrate when the export
//! must fit a size. Only the processor's encoders run on macOS; the
//! options of the others are from FFmpeg's documentation
//! (`docs/apis/ffmpeg.md`).

use std::sync::OnceLock;

use ffmpeg::format::Pixel;
use ffmpeg_next as ffmpeg;

/// What runs just before one of Windows's Media Foundation encoders opens.
static BEFORE_MEDIA_FOUNDATION: OnceLock<fn()> = OnceLock::new();

/// Sets what runs just before FFmpeg opens a Media Foundation encoder
/// (`h264_mf`, `hevc_mf`, `av1_mf`): the app's platform layer starts Media
/// Foundation once more with it, so it never shuts down while another
/// encoder opens or runs, which deadlocks (`docs/apis/ffmpeg.md`). The
/// first call counts; later ones are ignored.
pub fn before_media_foundation(hook: fn()) {
    let _ = BEFORE_MEDIA_FOUNDATION.set(hook);
}

/// Called with an encoder's name just before it is opened.
pub(crate) fn opening(name: &str) {
    if name.ends_with("_mf")
        && let Some(hook) = BEFORE_MEDIA_FOUNDATION.get()
    {
        hook();
    }
}

/// What the picture of an export is encoded as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PictureCodec {
    #[default]
    H264,
    Hevc,
    Av1,
}

/// The graphics card's H.264 encoders: NVIDIA's, AMD's, then Windows's
/// own, which also reaches Intel's.
const H264_ON_THE_CARD: [&str; 3] = ["h264_nvenc", "h264_amf", "h264_mf"];
/// The processor's H.264 encoder, which every build has: the last resort.
const LAST: &str = "libx264";

/// The encoders tried for `codec`, first to last, by FFmpeg's names.
pub fn order(codec: PictureCodec) -> Vec<&'static str> {
    let own: [&str; 3] = match codec {
        PictureCodec::H264 => H264_ON_THE_CARD,
        PictureCodec::Hevc => ["hevc_nvenc", "hevc_amf", "hevc_mf"],
        PictureCodec::Av1 => ["av1_nvenc", "av1_amf", "av1_mf"],
    };
    let mut order = own.to_vec();
    if codec != PictureCodec::H264 {
        order.extend(H264_ON_THE_CARD);
        order.push(on_the_processor(codec));
    }
    order.push(LAST);
    order
}

/// The encoder that makes `codec` on the processor.
pub fn on_the_processor(codec: PictureCodec) -> &'static str {
    match codec {
        PictureCodec::H264 => LAST,
        PictureCodec::Hevc => "libx265",
        PictureCodec::Av1 => "libsvtav1",
    }
}

/// How an encoder is set up.
pub(crate) struct SetUp {
    /// The pixels it is handed.
    pub pixel: Pixel,
    pub options: &'static [(&'static str, &'static str)],
    /// Whether it takes a most-bits-a-second beside a bitrate.
    pub takes_a_maximum: bool,
}

/// How the encoder FFmpeg calls `name` is set up: for a quality about
/// that of x264's CRF 18 (an export should not look worse than its
/// source), or, with `to_a_bitrate`, to hold the bitrate it is given.
pub(crate) fn set_up(name: &str, to_a_bitrate: bool) -> SetUp {
    let card = |options| SetUp {
        pixel: Pixel::NV12,
        options,
        takes_a_maximum: true,
    };
    let processor = |options, takes_a_maximum| SetUp {
        pixel: Pixel::YUV420P,
        options,
        takes_a_maximum,
    };
    if to_a_bitrate {
        return match name {
            "h264_nvenc" | "hevc_nvenc" | "av1_nvenc" => card(&[("preset", "p5"), ("rc", "vbr")]),
            "h264_amf" | "hevc_amf" | "av1_amf" => {
                card(&[("rc", "vbr_peak"), ("quality", "quality")])
            }
            "h264_mf" | "hevc_mf" | "av1_mf" => card(&[("hw_encoding", "1")]),
            "libx264" => processor(&[("preset", "veryfast")], true),
            "libx265" => processor(&[("preset", "fast")], true),
            // SVT-AV1 takes a maximum only beside a quality.
            "libsvtav1" => processor(&[("preset", "8")], false),
            _ => processor(&[], false),
        };
    }
    match name {
        "h264_nvenc" => card(&[("preset", "p5"), ("rc", "vbr"), ("cq", "19"), ("b", "0")]),
        "hevc_nvenc" => card(&[("preset", "p5"), ("rc", "vbr"), ("cq", "21"), ("b", "0")]),
        "av1_nvenc" => card(&[("preset", "p5"), ("rc", "vbr"), ("cq", "27"), ("b", "0")]),
        "h264_amf" => card(&[
            ("rc", "cqp"),
            ("qp_i", "18"),
            ("qp_p", "20"),
            ("qp_b", "22"),
            ("quality", "quality"),
        ]),
        "hevc_amf" => card(&[
            ("rc", "cqp"),
            ("qp_i", "20"),
            ("qp_p", "22"),
            ("quality", "quality"),
        ]),
        // AV1 counts quality from 0 to 255.
        "av1_amf" => card(&[
            ("rc", "cqp"),
            ("qp_i", "80"),
            ("qp_p", "90"),
            ("quality", "quality"),
        ]),
        // Windows's own, on whichever graphics card has one: Intel's too.
        "h264_mf" | "hevc_mf" | "av1_mf" => card(&[
            ("hw_encoding", "1"),
            ("rate_control", "quality"),
            ("quality", "80"),
        ]),
        "libx264" => processor(&[("preset", "veryfast"), ("crf", "18")], false),
        "libx265" => processor(&[("preset", "fast"), ("crf", "20")], false),
        "libsvtav1" => processor(&[("preset", "8"), ("crf", "26")], false),
        _ => processor(&[], false),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static RAN: AtomicUsize = AtomicUsize::new(0);

    fn count() {
        RAN.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn only_a_media_foundation_encoder_runs_the_hook_before_it_opens() {
        before_media_foundation(count);

        opening("h264_mf");
        opening("hevc_mf");
        opening("libx264");
        opening("h264_nvenc");

        assert_eq!(RAN.load(Ordering::SeqCst), 2);
    }
}
