//! Which video encoder a recording uses and how it is set up. Pure rules
//! over the names OBS gives its encoders; `capture` applies them.

use recorder_core::recorder_process::protocol::VideoSettings;

/// NVIDIA's preset for the encoder, from P1 (fastest) to P7 (best picture).
/// P5 is what the owner's comparison with ShadowPlay used. The two slowest
/// are never used: they force look-ahead.
pub const NVIDIA_PRESET: &str = "p5";

/// Whether an encoder runs on a graphics card, by OBS's name for it. OBS's
/// processor encoders are x264 and the ones named "soft".
pub fn is_hardware(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    !id.contains("soft") && ["nvenc", "amf", "qsv"].iter().any(|card| id.contains(card))
}

/// The encoders to try, first to last: NVIDIA's, AMD's, Intel's, then the
/// processor's with x264 first. A PC has the encoders of the cards in it, so
/// this picks whichever card it has.
pub fn in_order(mut ids: Vec<String>) -> Vec<String> {
    ids.sort_by_key(|id| (rank(id), id.clone()));
    ids
}

fn rank(id: &str) -> u8 {
    let id = id.to_ascii_lowercase();
    match () {
        () if !is_hardware(&id) && id.contains("x264") => 3,
        () if !is_hardware(&id) => 4,
        () if id.contains("nvenc") => 0,
        () if id.contains("amf") => 1,
        () => 2,
    }
}

/// A value for one of an encoder's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(&'static str),
    Number(i64),
    Flag(bool),
}

/// The settings to give the encoder `id`, by OBS's names for them. An
/// encoder ignores the names it does not have.
///
/// Every encoder gets a constant bitrate. NVIDIA's also gets the preset, a
/// single pass and no look-ahead, which the comparison used; look-ahead
/// makes some cards skip most frames.
pub fn settings(id: &str, video: VideoSettings) -> Vec<(&'static str, Value)> {
    let mut settings = vec![
        ("rate_control", Value::Text("CBR")),
        ("bitrate", Value::Number(i64::from(video.bitrate_kbps))),
    ];
    if id.to_ascii_lowercase().contains("nvenc") {
        settings.extend([
            ("preset", Value::Text(NVIDIA_PRESET)),
            ("multipass", Value::Text("disabled")),
            ("lookahead", Value::Flag(false)),
        ]);
    }
    settings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn nvidia_comes_before_amd_before_intel_before_the_processor() {
        // OBS 32's own names for its H.264 encoders.
        let found = ids(&[
            "h264_texture_amf",
            "obs_qsv11_v2",
            "obs_x264",
            "obs_nvenc_h264_tex",
        ]);

        assert_eq!(
            in_order(found),
            ids(&[
                "obs_nvenc_h264_tex",
                "h264_texture_amf",
                "obs_qsv11_v2",
                "obs_x264"
            ])
        );
    }

    #[test]
    fn a_pc_with_no_card_encoder_uses_the_processor() {
        let found = ids(&["obs_qsv11_soft_v2", "obs_x264"]);

        assert_eq!(in_order(found), ids(&["obs_x264", "obs_qsv11_soft_v2"]));
        assert!(!is_hardware("obs_x264"));
        assert!(!is_hardware("obs_qsv11_soft_v2"));
        assert!(is_hardware("obs_qsv11_v2"));
    }

    #[test]
    fn nvidia_gets_the_comparison_s_settings() {
        let settings = settings("obs_nvenc_h264_tex", VideoSettings::default());

        assert_eq!(
            settings,
            [
                ("rate_control", Value::Text("CBR")),
                ("bitrate", Value::Number(16_000)),
                ("preset", Value::Text("p5")),
                ("multipass", Value::Text("disabled")),
                ("lookahead", Value::Flag(false)),
            ]
        );
    }

    #[test]
    fn the_other_encoders_get_the_bitrate_alone() {
        let video = VideoSettings {
            frames_per_second: 30,
            bitrate_kbps: 8_000,
        };

        assert_eq!(
            settings("obs_x264", video),
            [
                ("rate_control", Value::Text("CBR")),
                ("bitrate", Value::Number(8_000)),
            ]
        );
    }
}
