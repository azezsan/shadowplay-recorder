//! How recordings look and how big they are: the quality settings, and the
//! pure rules that turn them into numbers for an encoder.
//!
//! Rules it enforces:
//! - A level is a quality value and a top bitrate. The encoder aims for the
//!   quality and never goes over the bitrate. Quality values are on AV1's
//!   scale, 0 to 63; the recorder process brings one onto the scale of the
//!   encoder that gets it.
//! - The top bitrates are for AV1 at 2560×1440 and 60 frames a second. Any
//!   other picture scales them by (pixels × frames a second ÷ that)^0.75,
//!   then ×1.15 for HEVC or ×1.5 for H.264, held between 4 and 300 Mbps.
//! - Custom's quality and top bitrate are used as typed, not scaled.
//! - A recording is never larger than the screen: a resolution above the
//!   screen's is the screen's.
//! - HDR is off until chosen, and only HEVC and AV1 can hold it.
//!
//! Which encoder gets these numbers, and what is tried when one does not
//! start, is in `encoders`.

use serde::{Deserialize, Serialize};

/// The frame rates offered, in frames a second.
pub const FRAME_RATES: [u32; 7] = [30, 60, 90, 120, 144, 165, 240];
/// The range of Custom's quality value. Lower is sharper and bigger.
pub const CUSTOM_QUALITY: std::ops::RangeInclusive<u8> = 12..=45;
/// The range of Custom's top bitrate, in Mbps.
pub const CUSTOM_TOP_MBPS: std::ops::RangeInclusive<u32> = 5..=200;

/// The picture the level table is written for.
const REFERENCE_PIXELS_A_SECOND: f64 = 2560.0 * 1440.0 * 60.0;
/// The bounds of a scaled top bitrate, in kilobits a second.
const LEAST_TOP_KBPS: f64 = 4_000.0;
const MOST_TOP_KBPS: f64 = 300_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    Light,
    Balanced,
    High,
    Ultra,
    /// The user's own quality value and top bitrate.
    Custom,
}

impl Level {
    pub const ALL: [Level; 5] = [
        Level::Light,
        Level::Balanced,
        Level::High,
        Level::Ultra,
        Level::Custom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Level::Light => "Light",
            Level::Balanced => "Balanced",
            Level::High => "High",
            Level::Ultra => "Ultra",
            Level::Custom => "Custom",
        }
    }

    /// The level's quality value and its top bitrate in kilobits a second
    /// for the reference picture. `None` for Custom, which has the user's.
    fn table(self) -> Option<(u8, u32)> {
        match self {
            Level::Ultra => Some((22, 60_000)),
            Level::High => Some((26, 40_000)),
            Level::Balanced => Some((30, 25_000)),
            Level::Light => Some((34, 15_000)),
            Level::Custom => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Codec {
    /// Plays everywhere; the biggest files.
    H264,
    Hevc,
    /// The smallest files; needs a recent graphics card.
    Av1,
}

impl Codec {
    pub const ALL: [Codec; 3] = [Codec::H264, Codec::Hevc, Codec::Av1];

    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }

    /// How much more bitrate the codec needs than AV1 for the same picture.
    fn bitrate_factor(self) -> f64 {
        match self {
            Codec::Av1 => 1.0,
            Codec::Hevc => 1.15,
            Codec::H264 => 1.5,
        }
    }

    /// Whether a recording in this codec can be HDR10. H.264 cannot: no
    /// graphics card encodes it in ten bits for players to read.
    pub fn holds_hdr(self) -> bool {
        self != Codec::H264
    }
}

/// The height recordings are made at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Resolution {
    /// The screen's own size.
    Native,
    P2160,
    P1440,
    P1080,
    P720,
}

impl Resolution {
    pub const ALL: [Resolution; 5] = [
        Resolution::Native,
        Resolution::P2160,
        Resolution::P1440,
        Resolution::P1080,
        Resolution::P720,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Resolution::Native => "Native",
            Resolution::P2160 => "2160p",
            Resolution::P1440 => "1440p",
            Resolution::P1080 => "1080p",
            Resolution::P720 => "720p",
        }
    }

    /// The height in pixels. `None` for Native.
    fn lines(self) -> Option<u32> {
        match self {
            Resolution::Native => None,
            Resolution::P2160 => Some(2160),
            Resolution::P1440 => Some(1440),
            Resolution::P1080 => Some(1080),
            Resolution::P720 => Some(720),
        }
    }

    /// The height a recording gets on `screen`: never more than the
    /// screen's.
    pub fn height_on(self, screen: Screen) -> u32 {
        self.lines()
            .map_or(screen.height, |lines| lines.min(screen.height))
    }

    /// The resolutions to offer on `screen`: Native, and each one below the
    /// screen's height. Every one when the screen is not known.
    pub fn choices(screen: Option<Screen>) -> Vec<Resolution> {
        Self::ALL
            .into_iter()
            .filter(|resolution| match (resolution.lines(), screen) {
                (Some(lines), Some(screen)) => lines < screen.height,
                _ => true,
            })
            .collect()
    }
}

/// The main screen: its size in real pixels and how many pictures a second
/// it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
}

impl Screen {
    /// What is taken for the screen when Windows does not say.
    pub const ASSUMED: Screen = Screen {
        width: 1920,
        height: 1080,
        refresh: 60,
    };

    /// The size of a recording of this screen that is `height` high: the
    /// screen's shape, in even numbers, as encoders need.
    pub fn size_at(self, height: u32) -> (u32, u32) {
        let height = height.min(self.height).max(2);
        let width = u64::from(self.width) * u64::from(height) / u64::from(self.height.max(1));
        let even = |n: u32| (n.max(2) / 2) * 2;
        (even(u32::try_from(width).unwrap_or(u32::MAX)), even(height))
    }
}

/// Whether recording `frames_per_second` records pictures `screen` never
/// shows, which makes files bigger for nothing.
pub fn above_refresh_rate(frames_per_second: u32, screen: Option<Screen>) -> bool {
    screen.is_some_and(|screen| frames_per_second > screen.refresh)
}

/// The quality settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Quality {
    pub level: Level,
    pub codec: Codec,
    pub resolution: Resolution,
    pub frames_per_second: u32,
    /// Custom's quality value. Kept while another level is in use.
    pub custom_quality: u8,
    /// Custom's top bitrate, in Mbps. Kept while another level is in use.
    pub custom_top_mbps: u32,

    // HDR recordings (#88).
    /// Keep the game's brightness: while the screen is in Windows HDR,
    /// recordings are HDR10. Only HEVC and AV1 can hold it.
    pub hdr: bool,
}

impl Default for Quality {
    /// A new install records what the owner's comparison with ShadowPlay
    /// used (2026-12-10): H.264 at the screen's size and 60 frames a
    /// second, which at 1080p averaged about 16 Mbps. Balanced tops out at
    /// 24 Mbps there, so that average fits under it.
    fn default() -> Self {
        Self {
            level: Level::Balanced,
            codec: Codec::H264,
            resolution: Resolution::Native,
            frames_per_second: 60,
            custom_quality: 22,
            custom_top_mbps: 40,
            hdr: false,
        }
    }
}

/// What an encoder is asked for: aim for `quality`, never go over
/// `top_kbps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// On AV1's scale, 0 to 63. Lower is sharper and bigger.
    pub quality: u8,
    /// In kilobits a second.
    pub top_kbps: u32,
}

impl Quality {
    /// Brings values from a hand-edited file into what the app honours.
    pub fn normalized(mut self) -> Self {
        if !FRAME_RATES.contains(&self.frames_per_second) {
            self.frames_per_second = Self::default().frames_per_second;
        }
        self.custom_quality = self
            .custom_quality
            .clamp(*CUSTOM_QUALITY.start(), *CUSTOM_QUALITY.end());
        self.custom_top_mbps = self
            .custom_top_mbps
            .clamp(*CUSTOM_TOP_MBPS.start(), *CUSTOM_TOP_MBPS.end());
        self
    }

    /// The rate for a picture of `width`×`height` at `frames_per_second`
    /// encoded as `codec`. The codec and the frame rate are given because
    /// the ones recorded can differ from the ones chosen: a card may lack
    /// the codec, and the processor records fewer pictures.
    pub fn rate(&self, (width, height): (u32, u32), frames_per_second: u32, codec: Codec) -> Rate {
        let Some((quality, reference_kbps)) = self.level.table() else {
            return Rate {
                quality: self.custom_quality,
                top_kbps: self.custom_top_mbps * 1000,
            };
        };
        let pixels_a_second = f64::from(width) * f64::from(height) * f64::from(frames_per_second);
        let scaled = f64::from(reference_kbps)
            * (pixels_a_second / REFERENCE_PIXELS_A_SECOND).powf(0.75)
            * codec.bitrate_factor();
        Rate {
            quality,
            // Held between the bounds, so the cast cannot lose anything.
            top_kbps: scaled.clamp(LEAST_TOP_KBPS, MOST_TOP_KBPS).round() as u32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(level: Level) -> Quality {
        Quality {
            level,
            ..Quality::default()
        }
    }

    const QHD: (u32, u32) = (2560, 1440);
    const FULL_HD: (u32, u32) = (1920, 1080);
    const UHD: (u32, u32) = (3840, 2160);

    #[test]
    fn the_levels_are_the_table_s_for_av1_at_1440p60() {
        let table = [
            (Level::Ultra, 22, 60_000),
            (Level::High, 26, 40_000),
            (Level::Balanced, 30, 25_000),
            (Level::Light, 34, 15_000),
        ];
        for (level, quality, top_kbps) in table {
            assert_eq!(
                at(level).rate(QHD, 60, Codec::Av1),
                Rate { quality, top_kbps },
                "{level:?}"
            );
        }
    }

    #[test]
    fn the_top_bitrate_scales_with_the_picture_the_frame_rate_and_the_codec() {
        // Worked by hand: table × (pixels × fps ÷ (2560×1440×60))^0.75 ×
        // 1 for AV1, 1.15 for HEVC, 1.5 for H.264.
        let table = [
            (Level::High, QHD, 60, Codec::H264, 60_000),
            (Level::High, QHD, 60, Codec::Hevc, 46_000),
            (Level::Balanced, FULL_HD, 60, Codec::H264, 24_357),
            (Level::Light, FULL_HD, 60, Codec::H264, 14_614),
            (Level::High, FULL_HD, 60, Codec::H264, 38_971),
            (Level::Balanced, FULL_HD, 30, Codec::H264, 14_483),
            (Level::Ultra, UHD, 120, Codec::H264, 278_069),
            (Level::High, (3440, 1440), 144, Codec::Hevc, 110_702),
        ];
        for (level, size, fps, codec, top_kbps) in table {
            assert_eq!(
                at(level).rate(size, fps, codec).top_kbps,
                top_kbps,
                "{level:?} {size:?} at {fps} as {codec:?}"
            );
        }
    }

    #[test]
    fn the_top_bitrate_is_held_between_4_and_300_mbps() {
        // 467 Mbps and 3.2 Mbps before the bounds.
        assert_eq!(
            at(Level::Ultra).rate(UHD, 240, Codec::H264).top_kbps,
            300_000
        );
        assert_eq!(
            at(Level::Light).rate((1280, 720), 30, Codec::Av1).top_kbps,
            4_000
        );
    }

    #[test]
    fn the_quality_value_does_not_change_with_the_picture() {
        assert_eq!(at(Level::High).rate(FULL_HD, 30, Codec::H264).quality, 26);
        assert_eq!(at(Level::High).rate(UHD, 240, Codec::Av1).quality, 26);
    }

    #[test]
    fn custom_is_used_as_typed() {
        let custom = Quality {
            level: Level::Custom,
            custom_quality: 18,
            custom_top_mbps: 75,
            ..Quality::default()
        };
        let rate = Rate {
            quality: 18,
            top_kbps: 75_000,
        };
        assert_eq!(custom.rate(FULL_HD, 60, Codec::H264), rate);
        assert_eq!(custom.rate(UHD, 240, Codec::Av1), rate);
    }

    #[test]
    fn a_new_install_records_about_what_the_comparison_used_at_1080p60() {
        let new = Quality::default();
        assert_eq!(new.codec, Codec::H264);
        assert_eq!(new.frames_per_second, 60);
        assert_eq!(new.resolution, Resolution::Native);
        // The comparison averaged about 16 Mbps. The top bitrate must leave
        // room for that and not allow much more than half as much again.
        let top = new.rate(FULL_HD, 60, new.codec).top_kbps;
        assert!((16_000..=25_000).contains(&top), "{top}");
    }

    #[test]
    fn custom_starts_at_the_reference_s_values() {
        let new = Quality::default();
        assert_eq!((new.custom_quality, new.custom_top_mbps), (22, 40));
    }

    #[test]
    fn a_recording_is_never_higher_than_the_screen() {
        let screen = |height| Screen {
            width: height * 16 / 9,
            height,
            refresh: 60,
        };
        let table = [
            (Resolution::Native, 1440, 1440),
            (Resolution::P1080, 1440, 1080),
            (Resolution::P720, 1440, 720),
            (Resolution::P2160, 1440, 1440),
            (Resolution::P1440, 1080, 1080),
            (Resolution::P1080, 1080, 1080),
            (Resolution::Native, 2160, 2160),
        ];
        for (resolution, screen_height, height) in table {
            assert_eq!(
                resolution.height_on(screen(screen_height)),
                height,
                "{resolution:?} on a {screen_height} screen"
            );
        }
    }

    #[test]
    fn the_resolutions_offered_are_native_and_those_below_the_screen() {
        use Resolution::{Native, P720, P1080, P1440, P2160};
        let screen = |height| {
            Some(Screen {
                width: 0,
                height,
                refresh: 60,
            })
        };
        assert_eq!(Resolution::choices(screen(1080)), [Native, P720]);
        assert_eq!(Resolution::choices(screen(1440)), [Native, P1080, P720]);
        assert_eq!(
            Resolution::choices(screen(2160)),
            [Native, P1440, P1080, P720]
        );
        assert_eq!(Resolution::choices(screen(720)), [Native]);
        assert_eq!(
            Resolution::choices(None),
            [Native, P2160, P1440, P1080, P720]
        );
    }

    #[test]
    fn a_smaller_recording_keeps_the_screen_s_shape_in_even_numbers() {
        let wide = Screen {
            width: 3440,
            height: 1440,
            refresh: 144,
        };
        assert_eq!(wide.size_at(1440), (3440, 1440));
        assert_eq!(wide.size_at(1080), (2580, 1080));
        assert_eq!(wide.size_at(720), (1720, 720));
        assert_eq!(wide.size_at(2160), (3440, 1440));
        let odd = Screen {
            width: 1366,
            height: 768,
            refresh: 60,
        };
        assert_eq!(odd.size_at(720), (1280, 720));
    }

    #[test]
    fn only_a_frame_rate_above_the_screen_s_is_warned_about() {
        let screen = Some(Screen {
            width: 1920,
            height: 1080,
            refresh: 144,
        });
        assert!(!above_refresh_rate(120, screen));
        assert!(!above_refresh_rate(144, screen));
        assert!(above_refresh_rate(165, screen));
        assert!(!above_refresh_rate(240, None));
    }

    #[test]
    fn a_hand_edited_file_is_brought_into_range() {
        let edited = Quality {
            frames_per_second: 75,
            custom_quality: 3,
            custom_top_mbps: 900,
            ..Quality::default()
        }
        .normalized();
        assert_eq!(edited.frames_per_second, 60);
        assert_eq!(edited.custom_quality, 12);
        assert_eq!(edited.custom_top_mbps, 200);
    }

    #[test]
    fn the_settings_are_stored_by_name() {
        let quality = Quality {
            level: Level::Custom,
            codec: Codec::Av1,
            resolution: Resolution::P1080,
            frames_per_second: 120,
            ..Quality::default()
        };
        let json = serde_json::to_string(&quality).unwrap();
        assert_eq!(
            json,
            "{\"level\":\"custom\",\"codec\":\"av1\",\"resolution\":\"p1080\",\
             \"framesPerSecond\":120,\"customQuality\":22,\"customTopMbps\":40,\
             \"hdr\":false}"
        );
        assert_eq!(serde_json::from_str::<Quality>(&json).unwrap(), quality);
        // A file from before a value existed gets that value's default.
        assert_eq!(
            serde_json::from_str::<Quality>("{\"codec\":\"hevc\"}").unwrap(),
            Quality {
                codec: Codec::Hevc,
                ..Quality::default()
            }
        );
    }

    // HDR recordings (#88).
    #[test]
    fn hdr_is_off_until_chosen_and_stored_by_name() {
        assert!(!Quality::default().hdr);
        let chosen = Quality {
            hdr: true,
            ..Quality::default()
        };
        let json = serde_json::to_string(&chosen).unwrap();
        assert!(json.ends_with(",\"hdr\":true}"), "{json}");
        assert_eq!(serde_json::from_str::<Quality>(&json).unwrap(), chosen);
    }

    #[test]
    fn only_hevc_and_av1_can_hold_hdr() {
        assert!(!Codec::H264.holds_hdr());
        assert!(Codec::Hevc.holds_hdr());
        assert!(Codec::Av1.holds_hdr());
    }
}
