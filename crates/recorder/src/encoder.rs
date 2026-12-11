//! How a video encoder is set up for one attempt at a recording. Pure rules
//! over the names OBS gives its encoders and their settings; `capture`
//! applies them. Which encoder is tried, and in what order, is the app's
//! plan (`recorder_core::encoders`).
//!
//! Every encoder is asked to aim for a quality and stay under a top
//! bitrate, in whatever way its maker offers that. The quality value
//! arrives on AV1's scale (0 to 63) and is brought onto the encoder's own. The names and values
//! are OBS 32.1.0's, read from its source; `docs/apis/libobs.md` records
//! them and what has not met a real card.

use recorder_core::encoders::{Card, card, codec};
use recorder_core::quality::{Codec, Quality, Screen};
use recorder_core::recorder_process::protocol::Attempt;

/// NVIDIA's preset for the encoder, from P1 (fastest) to P7 (best picture).
/// P5 is what the owner's comparison with ShadowPlay used. P6 and P7 are
/// never used: they turn look-ahead on whatever the look-ahead setting
/// says, and look-ahead made RTX 30 cards skip most frames.
pub const NVIDIA_PRESET: &str = "p5";
/// The ends of the two scales encoders count quality on. The levels'
/// quality values are on the first, AV1's; H.264, HEVC, Intel's quality
/// mode and x264 use the second.
const AV1_SCALE: u32 = 63;
const H264_SCALE: u32 = 51;
/// Intel's encoder takes its bitrates as 16-bit numbers of kilobits.
const INTEL_MOST_KBPS: u32 = 65_000;

/// A value for one of an encoder's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(&'static str),
    Number(i64),
    Flag(bool),
}

/// The settings to give the attempt's encoder, by OBS's names for them. An
/// encoder ignores the names it does not have.
pub fn settings(attempt: &Attempt) -> Vec<(&'static str, Value)> {
    let on = card(&attempt.encoder);
    // NVIDIA's and AMD's AV1 encoders count quality as the levels do.
    let counts_as_av1 =
        codec(&attempt.encoder) == Codec::Av1 && matches!(on, Some(Card::Nvidia | Card::Amd));
    let quality = match counts_as_av1 {
        true => u32::from(attempt.quality),
        // Rounded to the nearest, and never 0, which means "automatic".
        false => ((u32::from(attempt.quality) * H264_SCALE + AV1_SCALE / 2) / AV1_SCALE).max(1),
    };
    let quality = Value::Number(i64::from(quality));
    let top = Value::Number(i64::from(attempt.top_kbps));
    let b_frames = Value::Number(i64::from(attempt.b_frames));
    let mut settings = match on {
        // Constant quality under a top bitrate. A single pass and no
        // look-ahead, as in the comparison.
        Some(Card::Nvidia) => vec![
            ("rate_control", Value::Text("CQVBR")),
            ("target_quality", quality),
            ("max_bitrate", top.clone()),
            ("bitrate", top),
            ("preset", Value::Text(NVIDIA_PRESET)),
            ("multipass", Value::Text("disabled")),
            ("lookahead", Value::Flag(false)),
            ("bf", b_frames),
        ],
        // AMD's quality mode. OBS gives it no top bitrate; the bitrate is
        // set for the day it does. Pre-analysis is AMD's look-ahead.
        Some(Card::Amd) => vec![
            ("rate_control", Value::Text("QVBR")),
            ("cqp", quality),
            ("bitrate", top),
            ("pre_analysis", Value::Flag(false)),
            ("bf", b_frames),
        ],
        // Intel's quality mode, which has no top bitrate and never looks
        // ahead.
        Some(Card::Intel) => {
            let top = Value::Number(i64::from(attempt.top_kbps.min(INTEL_MOST_KBPS)));
            vec![
                ("rate_control", Value::Text("ICQ")),
                ("icq_quality", quality),
                ("max_bitrate", top.clone()),
                ("bitrate", top),
                ("bframes", b_frames),
            ]
        }
        // x264's "VBR" is its constant quality under a top bitrate.
        Some(Card::Processor) | None => vec![
            ("rate_control", Value::Text("VBR")),
            ("crf", quality),
            ("bitrate", top),
            ("bf", b_frames),
        ],
    };
    // HDR (#88). NVIDIA's and Intel's HEVC encoders have a profile for ten
    // bits. OBS forces it for a ten-bit picture anyway; naming it keeps
    // the encoder's log free of that warning. AMD's HEVC and every AV1
    // encoder go by the picture they are handed.
    if records_hdr(attempt)
        && codec(&attempt.encoder) == Codec::Hevc
        && matches!(on, Some(Card::Nvidia | Card::Intel))
    {
        settings.push(("profile", Value::Text("main10")));
    }
    settings
}

// HDR recordings (#88).

/// Whether the attempt's recording is HDR10: asked for, of an encoder
/// whose codec can hold it.
pub fn records_hdr(attempt: &Attempt) -> bool {
    attempt.hdr && codec(&attempt.encoder).holds_hdr()
}

/// The colours a picture is recorded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colours {
    /// BT.709, what every player expects of a normal video.
    Normal,
    /// HDR10: BT.2020 colours with the PQ brightness curve.
    Hdr10,
}

/// How OBS's video is set up for a recording, besides its size and frame
/// rate. It is OBS's whole video that is HDR or not, never one encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    /// Ten bits a colour (P010) in place of eight (NV12).
    pub ten_bit: bool,
    pub colours: Colours,
}

impl Picture {
    pub fn of(hdr: bool) -> Self {
        match hdr {
            true => Self {
                ten_bit: true,
                colours: Colours::Hdr10,
            },
            false => Self {
                ten_bit: false,
                colours: Colours::Normal,
            },
        }
    }
}

/// NVIDIA's preset for a game that makes recording fall behind: less work
/// for a picture than `NVIDIA_PRESET`.
pub const NVIDIA_LIGHTER_PRESET: &str = "p3";

/// `settings` with each maker's lighter setting in place: the encoder works
/// less for a picture, for a game that makes recording fall behind. The
/// defaults they take the place of are NVIDIA's `p5`, AMD's `quality`,
/// Intel's `TU4` and x264's `veryfast`.
pub fn lighter(
    mut settings: Vec<(&'static str, Value)>,
    encoder: &str,
) -> Vec<(&'static str, Value)> {
    let (name, value) = match card(encoder) {
        Some(Card::Nvidia) => ("preset", NVIDIA_LIGHTER_PRESET),
        Some(Card::Amd) => ("preset", "speed"),
        Some(Card::Intel) => ("target_usage", "TU7"),
        Some(Card::Processor) | None => ("preset", "superfast"),
    };
    settings.retain(|(setting, _)| *setting != name);
    settings.push((name, Value::Text(value)));
    settings
}

/// How bright the brightest picture an HDR recording says it holds is, in
/// nits. It is written into the file for players; 1000 is what HDR10
/// content is commonly made for, and OBS's own default.
pub const HDR_PEAK_NITS: u32 = 1000;

/// The size of the picture an attempt records, on a screen of
/// `base_width`×`base_height`: the screen's shape at the attempt's height,
/// and never larger than the screen.
pub fn output_size(base_width: u32, base_height: u32, attempt: &Attempt) -> (u32, u32) {
    Screen {
        width: base_width,
        height: base_height,
        refresh: 0,
    }
    .size_at(attempt.height)
}

/// The ways to record when the app named none: a new install's quality on
/// this screen, with the encoders `found`.
pub fn default_plan(base_width: u32, base_height: u32, found: &[String]) -> Vec<Attempt> {
    let screen = Screen {
        width: base_width,
        height: base_height,
        refresh: Screen::ASSUMED.refresh,
    };
    recorder_core::encoders::plan(&Quality::default(), screen, found, |_| false)
}

/// Which of the attempts' encoders failed, given how each attempt in turn
/// ended (`Err` with the reason) up to the one that started. An encoder
/// failed when none of its attempts started; its reason is its last.
pub fn failed_encoders(
    attempts: &[Attempt],
    outcomes: &[Result<(), String>],
) -> Vec<(String, String)> {
    let mut failed: Vec<(String, String)> = Vec::new();
    for (attempt, outcome) in attempts.iter().zip(outcomes) {
        failed.retain(|(encoder, _)| *encoder != attempt.encoder);
        if let Err(reason) = outcome {
            failed.push((attempt.encoder.clone(), reason.clone()));
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(encoder: &str, b_frames: u8) -> Attempt {
        Attempt {
            encoder: encoder.into(),
            height: 1080,
            frames_per_second: 60,
            quality: 30,
            top_kbps: 24_357,
            b_frames,
            hdr: false,
        }
    }

    fn setting(settings: &[(&'static str, Value)], name: &str) -> Option<Value> {
        settings
            .iter()
            .find(|(setting, _)| *setting == name)
            .map(|(_, value)| value.clone())
    }

    // OBS 32.1.0's own names for its encoders.
    const NVIDIA: [&str; 3] = [
        "obs_nvenc_h264_tex",
        "obs_nvenc_hevc_tex",
        "obs_nvenc_av1_tex",
    ];

    #[test]
    fn nvidia_aims_for_the_quality_under_the_top_bitrate() {
        assert_eq!(
            settings(&attempt(NVIDIA[0], 2)),
            [
                ("rate_control", Value::Text("CQVBR")),
                ("target_quality", Value::Number(24)),
                ("max_bitrate", Value::Number(24_357)),
                ("bitrate", Value::Number(24_357)),
                ("preset", Value::Text("p5")),
                ("multipass", Value::Text("disabled")),
                ("lookahead", Value::Flag(false)),
                ("bf", Value::Number(2)),
            ]
        );
    }

    #[test]
    fn nvidia_never_gets_its_two_slowest_presets_or_look_ahead() {
        for encoder in NVIDIA {
            for b_frames in [2, 0] {
                for quality in [12, 22, 34, 45] {
                    let settings = settings(&Attempt {
                        quality,
                        ..attempt(encoder, b_frames)
                    });
                    let preset = setting(&settings, "preset");
                    assert_ne!(preset, Some(Value::Text("p6")), "{encoder}");
                    assert_ne!(preset, Some(Value::Text("p7")), "{encoder}");
                    // Set, and to off: OBS's default is the card's.
                    assert_eq!(
                        setting(&settings, "lookahead"),
                        Some(Value::Flag(false)),
                        "{encoder}"
                    );
                }
            }
        }
    }

    #[test]
    fn each_maker_s_encoder_gets_its_own_names_for_quality_and_b_frames() {
        // (encoder, rate control, the quality's name, the B-frames' name)
        let table = [
            ("obs_nvenc_hevc_tex", "CQVBR", "target_quality", "bf"),
            ("h264_texture_amf", "QVBR", "cqp", "bf"),
            ("av1_texture_amf", "QVBR", "cqp", "bf"),
            ("obs_qsv11_v2", "ICQ", "icq_quality", "bframes"),
            ("obs_qsv11_av1", "ICQ", "icq_quality", "bframes"),
            ("obs_x264", "VBR", "crf", "bf"),
        ];
        for (encoder, rate_control, quality, b_frames) in table {
            let settings = settings(&attempt(encoder, 2));
            assert_eq!(
                setting(&settings, "rate_control"),
                Some(Value::Text(rate_control)),
                "{encoder}"
            );
            assert!(
                matches!(setting(&settings, quality), Some(Value::Number(24 | 30))),
                "{encoder}"
            );
            assert_eq!(
                setting(&settings, b_frames),
                Some(Value::Number(2)),
                "{encoder}"
            );
            assert_eq!(
                setting(&settings, "bitrate"),
                Some(Value::Number(24_357)),
                "{encoder}"
            );
        }
    }

    #[test]
    fn the_quality_value_is_brought_onto_each_encoder_s_own_scale() {
        // The levels' values are on AV1's scale, 0 to 63. H.264, HEVC,
        // Intel's quality mode and x264 count to 51: × 51 ÷ 63, rounded.
        let table = [
            // (encoder, the quality's name, [Ultra, High, Balanced, Light])
            ("obs_nvenc_av1_tex", "target_quality", [22, 26, 30, 34]),
            ("av1_texture_amf", "cqp", [22, 26, 30, 34]),
            ("obs_nvenc_h264_tex", "target_quality", [18, 21, 24, 28]),
            ("obs_nvenc_hevc_tex", "target_quality", [18, 21, 24, 28]),
            ("h264_texture_amf", "cqp", [18, 21, 24, 28]),
            ("h265_texture_amf", "cqp", [18, 21, 24, 28]),
            ("obs_qsv11_v2", "icq_quality", [18, 21, 24, 28]),
            ("obs_qsv11_av1", "icq_quality", [18, 21, 24, 28]),
            ("obs_x264", "crf", [18, 21, 24, 28]),
        ];
        for (encoder, name, expected) in table {
            let sent: Vec<Option<Value>> = [22, 26, 30, 34]
                .into_iter()
                .map(|quality| {
                    let settings = settings(&Attempt {
                        quality,
                        ..attempt(encoder, 2)
                    });
                    setting(&settings, name)
                })
                .collect();
            let expected: Vec<Option<Value>> = expected
                .into_iter()
                .map(|quality| Some(Value::Number(quality)))
                .collect();
            assert_eq!(sent, expected, "{encoder}");
        }
        // Custom's ends, 12 and 45, stay inside every encoder's range.
        let ends = |encoder: &str, name: &str| {
            [12, 45].map(|quality| {
                let settings = settings(&Attempt {
                    quality,
                    ..attempt(encoder, 2)
                });
                setting(&settings, name)
            })
        };
        assert_eq!(
            ends("obs_x264", "crf"),
            [Some(Value::Number(10)), Some(Value::Number(36))]
        );
        assert_eq!(
            ends("obs_nvenc_av1_tex", "target_quality"),
            [Some(Value::Number(12)), Some(Value::Number(45))]
        );
    }

    #[test]
    fn the_retry_asks_for_no_b_frames_and_nothing_else_changes() {
        for encoder in ["obs_nvenc_h264_tex", "h264_texture_amf", "obs_qsv11_v2"] {
            let with = settings(&attempt(encoder, 2));
            let without = settings(&attempt(encoder, 0));
            let differing: Vec<_> = with
                .iter()
                .zip(&without)
                .filter(|(a, b)| a != b)
                .map(|(_, b)| b.clone())
                .collect();
            assert_eq!(differing.len(), 1, "{encoder}");
            assert_eq!(differing[0].1, Value::Number(0), "{encoder}");
        }
    }

    #[test]
    fn amd_s_look_ahead_is_off() {
        let settings = settings(&attempt("h265_texture_amf", 2));
        assert_eq!(setting(&settings, "pre_analysis"), Some(Value::Flag(false)));
    }

    #[test]
    fn intel_s_bitrate_stays_in_what_its_encoder_can_count() {
        let settings = settings(&Attempt {
            top_kbps: 278_069,
            ..attempt("obs_qsv11_hevc", 2)
        });
        assert_eq!(setting(&settings, "bitrate"), Some(Value::Number(65_000)));
        assert_eq!(
            setting(&settings, "max_bitrate"),
            Some(Value::Number(65_000))
        );
    }

    #[test]
    fn the_picture_is_the_screen_s_shape_and_never_larger_than_the_screen() {
        let at = |height| Attempt {
            height,
            ..attempt("obs_x264", 2)
        };
        let table = [
            ((2560, 1440), 1440, (2560, 1440)),
            ((2560, 1440), 1080, (1920, 1080)),
            ((2560, 1440), 2160, (2560, 1440)),
            ((3440, 1440), 1080, (2580, 1080)),
            ((1920, 1080), 720, (1280, 720)),
            ((1366, 768), 768, (1366, 768)),
        ];
        for ((width, height), asked, size) in table {
            assert_eq!(
                output_size(width, height, &at(asked)),
                size,
                "{asked} on {width}×{height}"
            );
        }
    }

    #[test]
    fn with_no_plan_from_the_app_a_new_install_s_is_used() {
        let found = vec!["obs_x264".to_string(), "obs_nvenc_h264_tex".to_string()];
        let plan = default_plan(1920, 1080, &found);
        let tried: Vec<(&str, u8)> = plan
            .iter()
            .map(|attempt| (attempt.encoder.as_str(), attempt.b_frames))
            .collect();
        assert_eq!(
            tried,
            [
                ("obs_nvenc_h264_tex", 2),
                ("obs_nvenc_h264_tex", 0),
                ("obs_x264", 2)
            ]
        );
        assert_eq!((plan[0].height, plan[0].frames_per_second), (1080, 60));
    }

    #[test]
    fn an_encoder_failed_when_none_of_its_attempts_started() {
        let attempts = [
            attempt("obs_nvenc_hevc_tex", 2),
            attempt("obs_nvenc_hevc_tex", 0),
            attempt("obs_nvenc_h264_tex", 2),
            attempt("obs_nvenc_h264_tex", 0),
            attempt("obs_x264", 2),
        ];
        let no = |reason: &str| Err(reason.to_string());

        // HEVC failed both ways; H.264 started without B-frames.
        assert_eq!(
            failed_encoders(
                &attempts,
                &[no("no session"), no("still none"), no("b-frames"), Ok(())]
            ),
            [("obs_nvenc_hevc_tex".to_string(), "still none".to_string())]
        );
        // Everything failed.
        let all = [no("a"), no("b"), no("c"), no("d"), no("e")];
        let failed: Vec<String> = failed_encoders(&attempts, &all)
            .into_iter()
            .map(|(encoder, _)| encoder)
            .collect();
        assert_eq!(
            failed,
            ["obs_nvenc_hevc_tex", "obs_nvenc_h264_tex", "obs_x264"]
        );
        // The first started.
        assert_eq!(failed_encoders(&attempts, &[Ok(())]), []);
    }

    // Recording lighter (#85).

    #[test]
    fn lighter_settings_ask_each_maker_s_encoder_for_less_work() {
        // An encoder, the setting that makes it lighter, and its value.
        let cases = [
            ("obs_nvenc_h264_tex", "preset", "p3"),
            ("obs_nvenc_av1_tex", "preset", "p3"),
            ("h265_texture_amf", "preset", "speed"),
            ("obs_qsv11_v2", "target_usage", "TU7"),
            ("obs_x264", "preset", "superfast"),
        ];
        for (encoder, name, value) in cases {
            let usual = settings(&attempt(encoder, 2));

            let lightened = lighter(usual.clone(), encoder);

            assert_eq!(
                setting(&lightened, name),
                Some(Value::Text(value)),
                "{encoder}"
            );
            // The setting is there once, and nothing else changed.
            let others = |settings: &[(&'static str, Value)]| -> Vec<(&'static str, Value)> {
                settings
                    .iter()
                    .filter(|(setting, _)| *setting != name)
                    .cloned()
                    .collect()
            };
            assert_eq!(others(&lightened).len() + 1, lightened.len(), "{encoder}");
            assert_eq!(others(&lightened), others(&usual), "{encoder}");
        }
    }

    #[test]
    fn nvidia_s_lighter_settings_keep_look_ahead_off() {
        for encoder in NVIDIA {
            let lightened = lighter(settings(&attempt(encoder, 2)), encoder);

            assert_eq!(setting(&lightened, "lookahead"), Some(Value::Flag(false)));
            assert_eq!(
                setting(&lightened, "multipass"),
                Some(Value::Text("disabled"))
            );
        }
    }

    // HDR recordings (#88).

    #[test]
    fn an_hdr_attempt_asks_the_hevc_encoders_with_a_profile_for_ten_bits() {
        let hdr = |encoder: &str| {
            settings(&Attempt {
                hdr: true,
                ..attempt(encoder, 2)
            })
        };
        // NVIDIA's and Intel's HEVC have a ten-bit profile to name. AMD's
        // HEVC and every AV1 encoder go by the picture they are handed.
        let table = [
            ("obs_nvenc_hevc_tex", Some(Value::Text("main10"))),
            ("obs_qsv11_hevc", Some(Value::Text("main10"))),
            ("h265_texture_amf", None),
            ("obs_nvenc_av1_tex", None),
            ("av1_texture_amf", None),
            ("obs_qsv11_av1", None),
        ];
        for (encoder, profile) in table {
            assert_eq!(setting(&hdr(encoder), "profile"), profile, "{encoder}");
            // Without HDR the profile is the encoder's own.
            assert_eq!(
                setting(&settings(&attempt(encoder, 2)), "profile"),
                None,
                "{encoder}"
            );
        }
    }

    #[test]
    fn hdr_changes_nothing_else_an_encoder_is_asked_for() {
        for encoder in ["obs_nvenc_hevc_tex", "obs_nvenc_av1_tex", "obs_qsv11_hevc"] {
            let normal = settings(&attempt(encoder, 2));
            let hdr = settings(&Attempt {
                hdr: true,
                ..attempt(encoder, 2)
            });
            assert_eq!(hdr[..normal.len()], normal[..], "{encoder}");
        }
    }

    #[test]
    fn an_hdr_picture_is_ten_bits_in_hdr10_s_colours_and_a_normal_one_is_not() {
        assert_eq!(
            Picture::of(true),
            Picture {
                ten_bit: true,
                colours: Colours::Hdr10,
            }
        );
        assert_eq!(
            Picture::of(false),
            Picture {
                ten_bit: false,
                colours: Colours::Normal,
            }
        );
    }

    #[test]
    fn only_a_codec_that_holds_hdr_is_recorded_as_hdr() {
        let hdr = |encoder: &str| {
            records_hdr(&Attempt {
                hdr: true,
                ..attempt(encoder, 2)
            })
        };
        assert!(hdr("obs_nvenc_hevc_tex"));
        assert!(hdr("av1_texture_amf"));
        // The app never asks; a plan that did would get a normal picture.
        assert!(!hdr("obs_nvenc_h264_tex"));
        assert!(!hdr("obs_x264"));
        assert!(!records_hdr(&attempt("obs_nvenc_hevc_tex", 2)));
    }
}
