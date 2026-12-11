//! Which video encoder makes a recording, what is tried when one does not
//! start, and how long an encoder that failed is left alone. Pure rules over
//! the names OBS gives its encoders; the recorder process only walks the
//! list [`plan`] makes.
//!
//! Rules it enforces:
//! - Encoders are tried card by card: NVIDIA's, then AMD's, then Intel's,
//!   and the processor's last. A PC has the encoders of the cards in it.
//! - On a card the chosen codec is tried first, then H.264, HEVC and AV1.
//!   So a codec the card lacks becomes H.264.
//! - A card's encoder is tried with 2 B-frames, then with none, before the
//!   next encoder.
//! - With HDR chosen, a screen in Windows HDR and HEVC or AV1 chosen, a
//!   card's HEVC and AV1 encoders are tried before its H.264, each as HDR
//!   with 2 B-frames, as HDR with none, then without HDR. H.264 and the
//!   processor are never asked for HDR.
//! - The processor records at 1080p and 30 frames a second at most.
//! - An encoder that failed is left out for 30 minutes, then an hour, and
//!   so on doubling up to a day, for as long as the app runs.
//! - Only an encoder that failed in two runs of the app is remembered: it
//!   is left out for a week, or until the graphics driver changes, the PC
//!   is restarted or the user chooses a quality again.
//! - With every encoder left out, all are tried: a try that may fail is
//!   better than no recording.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::quality::{Codec, Quality, Screen};
use crate::recorder_process::protocol::Attempt;

/// How many B-frames in a row an encoder is first asked for.
pub const B_FRAMES: u8 = 2;
/// The most the processor is asked to encode.
pub const PROCESSOR_MAX_HEIGHT: u32 = 1080;
pub const PROCESSOR_MAX_FRAMES_PER_SECOND: u32 = 30;
/// How long an encoder is left out after its first failure of a run. Each
/// further failure doubles it, up to `LONGEST_WAIT`.
pub const FIRST_WAIT: Duration = Duration::from_secs(30 * 60);
pub const LONGEST_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
/// An encoder is remembered once it failed in this many runs of the app.
pub const RUNS_BEFORE_REMEMBERED: u32 = 2;
/// How long a remembered encoder is left out, in seconds.
pub const REMEMBERED_FOR: u64 = 7 * 24 * 60 * 60;
/// Two readings of when the PC started that differ by less than this many
/// seconds are the same start.
const SAME_START_WITHIN: u64 = 120;

/// What encodes: a graphics card's maker, or the processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Card {
    Nvidia,
    Amd,
    Intel,
    Processor,
}

/// The cards in the order their encoders are tried. The processor is last.
const CARDS: [Card; 3] = [Card::Nvidia, Card::Amd, Card::Intel];
/// OBS's encoder on the processor.
const PROCESSOR_ENCODER: &str = "obs_x264";

/// What runs the encoder OBS calls `id`. `None` for an encoder the app does
/// not use: OBS's other processor encoders.
pub fn card(id: &str) -> Option<Card> {
    let id = id.to_ascii_lowercase();
    match () {
        () if id.contains("nvenc") => Some(Card::Nvidia),
        () if id.contains("amf") => Some(Card::Amd),
        // Intel's encoder also comes as one that runs on the processor.
        () if id.contains("qsv") && !id.contains("soft") => Some(Card::Intel),
        () if id == PROCESSOR_ENCODER => Some(Card::Processor),
        () => None,
    }
}

/// Whether the encoder OBS calls `id` runs on a graphics card.
pub fn is_hardware(id: &str) -> bool {
    card(id).is_some_and(|card| card != Card::Processor)
}

/// The codec the encoder OBS calls `id` writes. OBS names the codec in the
/// id, except for the first of each maker, which is H.264.
pub fn codec(id: &str) -> Codec {
    let id = id.to_ascii_lowercase();
    if id.contains("av1") {
        Codec::Av1
    } else if id.contains("hevc") || id.contains("h265") {
        Codec::Hevc
    } else {
        Codec::H264
    }
}

/// The encoders the app uses, in the order of their cards and then H.264,
/// HEVC, AV1. For showing what the PC has.
pub fn in_order(ids: &[String]) -> Vec<String> {
    let mut known: Vec<&String> = ids.iter().filter(|id| card(id).is_some()).collect();
    known.sort_by_key(|id| (card(id), codec_rank(codec(id)), (*id).clone()));
    known.dedup();
    known.into_iter().cloned().collect()
}

fn codec_rank(codec: Codec) -> u8 {
    match codec {
        Codec::H264 => 0,
        Codec::Hevc => 1,
        Codec::Av1 => 2,
    }
}

/// The ways to make a recording on a PC that has the encoders `found`,
/// first to last, on a screen that is not in Windows HDR. `left_out` says
/// which encoders failed lately.
pub fn plan(
    quality: &Quality,
    screen: Screen,
    found: &[String],
    left_out: impl Fn(&str) -> bool,
) -> Vec<Attempt> {
    plan_for(quality, screen, false, found, left_out)
}

/// [`plan`], on a screen that is in Windows HDR or not (`in_hdr`). Only a
/// screen in HDR with HDR chosen and a codec that can hold it gets HDR
/// attempts.
pub fn plan_for(
    quality: &Quality,
    screen: Screen,
    in_hdr: bool,
    found: &[String],
    left_out: impl Fn(&str) -> bool,
) -> Vec<Attempt> {
    let hdr = records_hdr(quality, in_hdr);
    let attempts = plan_with(quality, screen, hdr, found, &left_out);
    if attempts.is_empty() {
        return plan_with(quality, screen, hdr, found, &|_| false);
    }
    attempts
}

/// Whether recordings of this quality are to be HDR10 on a screen that is
/// in Windows HDR or not.
pub fn records_hdr(quality: &Quality, in_hdr: bool) -> bool {
    quality.hdr && in_hdr && quality.codec.holds_hdr()
}

fn plan_with(
    quality: &Quality,
    screen: Screen,
    hdr: bool,
    found: &[String],
    left_out: &dyn Fn(&str) -> bool,
) -> Vec<Attempt> {
    let height = quality.resolution.height_on(screen);
    let frames_per_second = quality.frames_per_second;
    let attempt = |encoder: &str, height: u32, frames_per_second: u32, b_frames: u8, hdr: bool| {
        let rate = quality.rate(screen.size_at(height), frames_per_second, codec(encoder));
        Attempt {
            encoder: encoder.to_string(),
            height,
            frames_per_second,
            quality: rate.quality,
            top_kbps: rate.top_kbps,
            b_frames,
            hdr,
        }
    };
    let usable = |on: Card, writes: Codec| {
        found
            .iter()
            .find(|id| card(id) == Some(on) && codec(id) == writes && !left_out(id))
    };

    let mut attempts = Vec::new();
    let mut codecs = vec![quality.codec];
    for other in Codec::ALL {
        if !codecs.contains(&other) {
            codecs.push(other);
        }
    }
    if hdr {
        // The codecs that keep the brightness come before H.264. The sort
        // keeps the order within each kind.
        codecs.sort_by_key(|codec| !codec.holds_hdr());
    }
    for on in CARDS {
        for writes in &codecs {
            if let Some(encoder) = usable(on, *writes) {
                if hdr && writes.holds_hdr() {
                    attempts.push(attempt(encoder, height, frames_per_second, B_FRAMES, true));
                    attempts.push(attempt(encoder, height, frames_per_second, 0, true));
                    attempts.push(attempt(encoder, height, frames_per_second, 0, false));
                    continue;
                }
                attempts.push(attempt(encoder, height, frames_per_second, B_FRAMES, false));
                attempts.push(attempt(encoder, height, frames_per_second, 0, false));
            }
        }
    }
    if let Some(encoder) = usable(Card::Processor, Codec::H264) {
        attempts.push(attempt(
            encoder,
            height.min(PROCESSOR_MAX_HEIGHT),
            frames_per_second.min(PROCESSOR_MAX_FRAMES_PER_SECOND),
            B_FRAMES,
            false,
        ));
    }
    attempts
}

/// What is kept between runs of the app about encoders that failed. Stored
/// as a JSON file beside the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Remembered {
    /// The graphics drivers when this was written.
    pub driver: String,
    /// When the PC started, in seconds since 1970, when this was written.
    pub pc_started: u64,
    pub encoders: BTreeMap<String, Trouble>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Trouble {
    /// In how many runs of the app the encoder failed, with no run between
    /// in which it worked.
    pub failed_runs: u32,
    /// Left out until this time, in seconds since 1970.
    pub left_out_until: Option<u64>,
}

/// What the PC says that can make an encoder work again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcFacts {
    /// The graphics drivers and their versions, as one text.
    pub driver: String,
    /// When the PC started, in seconds since 1970.
    pub started: u64,
}

/// How long an encoder that just failed is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOutFor {
    /// For this long, in this run of the app only.
    Run(Duration),
    /// For a week, across runs: it failed in two.
    Week,
}

/// One encoder's failures in this run of the app.
struct ThisRun {
    failures: u32,
    /// The run's time until which it is left out.
    until: Duration,
}

/// Which encoders are left out, and for how long.
#[derive(Default)]
pub struct LeftOut {
    remembered: Remembered,
    this_run: HashMap<String, ThisRun>,
}

impl LeftOut {
    /// Starts a run of the app from what the last runs remembered. A new
    /// graphics driver forgets everything. A restarted PC, or a week gone
    /// by, lets a remembered encoder be tried again.
    pub fn new(mut remembered: Remembered, pc: &PcFacts, wall: u64) -> Self {
        if remembered.driver != pc.driver {
            remembered.encoders.clear();
        }
        let restarted = remembered.pc_started.abs_diff(pc.started) > SAME_START_WITHIN;
        for trouble in remembered.encoders.values_mut() {
            if restarted || trouble.left_out_until.is_some_and(|until| until <= wall) {
                trouble.left_out_until = None;
            }
        }
        remembered.driver = pc.driver.clone();
        remembered.pc_started = pc.started;
        Self {
            remembered,
            this_run: HashMap::new(),
        }
    }

    /// What to keep for the next run.
    pub fn remembered(&self) -> &Remembered {
        &self.remembered
    }

    /// Notes that `encoder` would not start at `now`, the run's time, and
    /// `wall`, in seconds since 1970.
    pub fn failed(&mut self, encoder: &str, now: Duration, wall: u64) -> LeftOutFor {
        let run = self.this_run.entry(encoder.to_string()).or_insert(ThisRun {
            failures: 0,
            until: Duration::ZERO,
        });
        run.failures += 1;
        let doublings = (run.failures - 1).min(16);
        let wait = FIRST_WAIT.saturating_mul(1 << doublings).min(LONGEST_WAIT);
        run.until = now + wait;
        let trouble = self
            .remembered
            .encoders
            .entry(encoder.to_string())
            .or_default();
        if run.failures == 1 {
            trouble.failed_runs += 1;
        }
        if trouble.failed_runs >= RUNS_BEFORE_REMEMBERED {
            trouble.left_out_until = Some(wall + REMEMBERED_FOR);
            return LeftOutFor::Week;
        }
        LeftOutFor::Run(wait)
    }

    /// Notes that `encoder` recorded. Whatever it did before is forgotten.
    /// Returns whether there was anything to forget.
    pub fn worked(&mut self, encoder: &str) -> bool {
        let in_run = self.this_run.remove(encoder).is_some();
        self.remembered.encoders.remove(encoder).is_some() || in_run
    }

    /// The user chose a quality again: every encoder gets a new try.
    pub fn fresh_choice(&mut self) {
        self.this_run.clear();
        self.remembered.encoders.clear();
    }

    pub fn is_left_out(&self, encoder: &str, now: Duration, wall: u64) -> bool {
        let in_run = self
            .this_run
            .get(encoder)
            .is_some_and(|run| now < run.until);
        let remembered = self
            .remembered
            .encoders
            .get(encoder)
            .and_then(|trouble| trouble.left_out_until)
            .is_some_and(|until| wall < until);
        in_run || remembered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::{Level, Resolution};

    // OBS 32.1.0's own names for its encoders.
    const NVIDIA: [&str; 3] = [
        "obs_nvenc_h264_tex",
        "obs_nvenc_hevc_tex",
        "obs_nvenc_av1_tex",
    ];
    const AMD: [&str; 3] = ["h264_texture_amf", "h265_texture_amf", "av1_texture_amf"];
    const INTEL: [&str; 3] = ["obs_qsv11_v2", "obs_qsv11_hevc", "obs_qsv11_av1"];
    const X264: &str = "obs_x264";

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    const FULL_HD: Screen = Screen {
        width: 1920,
        height: 1080,
        refresh: 60,
    };
    const QHD: Screen = Screen {
        width: 2560,
        height: 1440,
        refresh: 165,
    };

    /// The plan as (encoder, B-frames) pairs.
    fn tried(quality: &Quality, found: &[&str], left_out: &[&str]) -> Vec<(String, u8)> {
        plan(quality, QHD, &ids(found), |id| left_out.contains(&id))
            .into_iter()
            .map(|attempt| (attempt.encoder, attempt.b_frames))
            .collect()
    }

    fn pairs(pairs: &[(&str, u8)]) -> Vec<(String, u8)> {
        pairs.iter().map(|(id, b)| (id.to_string(), *b)).collect()
    }

    fn with(codec: Codec) -> Quality {
        Quality {
            codec,
            ..Quality::default()
        }
    }

    #[test]
    fn each_of_obs_s_encoders_has_its_card_and_codec() {
        let table = [
            ("obs_nvenc_h264_tex", Some(Card::Nvidia), Codec::H264),
            ("obs_nvenc_hevc_tex", Some(Card::Nvidia), Codec::Hevc),
            ("obs_nvenc_av1_tex", Some(Card::Nvidia), Codec::Av1),
            ("h264_texture_amf", Some(Card::Amd), Codec::H264),
            ("h265_texture_amf", Some(Card::Amd), Codec::Hevc),
            ("av1_texture_amf", Some(Card::Amd), Codec::Av1),
            ("obs_qsv11_v2", Some(Card::Intel), Codec::H264),
            ("obs_qsv11_hevc", Some(Card::Intel), Codec::Hevc),
            ("obs_qsv11_av1", Some(Card::Intel), Codec::Av1),
            ("obs_x264", Some(Card::Processor), Codec::H264),
            // Intel's encoder run on the processor, and OBS's other
            // processor encoders, are not used.
            ("obs_qsv11_soft_v2", None, Codec::H264),
            ("ffmpeg_svt_av1", None, Codec::Av1),
            ("ffmpeg_aom_av1", None, Codec::Av1),
        ];
        for (id, on, writes) in table {
            assert_eq!(card(id), on, "{id}");
            assert_eq!(codec(id), writes, "{id}");
        }
        assert!(is_hardware("obs_nvenc_h264_tex"));
        assert!(!is_hardware("obs_x264"));
        assert!(!is_hardware("obs_qsv11_soft_v2"));
    }

    #[test]
    fn encoders_are_tried_nvidia_amd_intel_then_the_processor() {
        // A PC with every card, found in OBS's order (by name).
        let found = [
            AMD[0], NVIDIA[0], INTEL[0], X264, AMD[1], NVIDIA[1], INTEL[1],
        ];
        let order: Vec<String> = tried(&with(Codec::H264), &found, &[])
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let mut cards: Vec<Card> = order.iter().filter_map(|id| card(id)).collect();
        cards.dedup();
        assert_eq!(
            cards,
            [Card::Nvidia, Card::Amd, Card::Intel, Card::Processor]
        );
        assert_eq!(order.first().map(String::as_str), Some(NVIDIA[0]));
        assert_eq!(order.last().map(String::as_str), Some(X264));
    }

    #[test]
    fn a_card_tries_the_chosen_codec_then_h264_hevc_and_av1() {
        let found = [NVIDIA[0], NVIDIA[1], NVIDIA[2], X264];
        let table = [
            (Codec::H264, [NVIDIA[0], NVIDIA[1], NVIDIA[2]]),
            (Codec::Hevc, [NVIDIA[1], NVIDIA[0], NVIDIA[2]]),
            (Codec::Av1, [NVIDIA[2], NVIDIA[0], NVIDIA[1]]),
        ];
        for (chosen, order) in table {
            assert_eq!(
                tried(&with(chosen), &found, &[]),
                pairs(&[
                    (order[0], 2),
                    (order[0], 0),
                    (order[1], 2),
                    (order[1], 0),
                    (order[2], 2),
                    (order[2], 0),
                    (X264, 2),
                ]),
                "{chosen:?}"
            );
        }
    }

    #[test]
    fn a_codec_the_card_lacks_becomes_h264() {
        // An older NVIDIA card: no AV1.
        let found = [NVIDIA[0], NVIDIA[1], X264];
        let plan = tried(&with(Codec::Av1), &found, &[]);
        assert_eq!(plan[0], (NVIDIA[0].to_string(), 2));
        // The first card's H.264 comes before the next card's AV1.
        let found = [NVIDIA[0], INTEL[2], X264];
        assert_eq!(
            tried(&with(Codec::Av1), &found, &[]),
            pairs(&[
                (NVIDIA[0], 2),
                (NVIDIA[0], 0),
                (INTEL[2], 2),
                (INTEL[2], 0),
                (X264, 2)
            ])
        );
    }

    #[test]
    fn an_encoder_is_tried_without_b_frames_before_the_next_one() {
        assert_eq!(
            tried(&with(Codec::H264), &[AMD[0], X264], &[]),
            pairs(&[(AMD[0], 2), (AMD[0], 0), (X264, 2)])
        );
    }

    #[test]
    fn a_pc_with_no_card_encoder_uses_the_processor() {
        assert_eq!(
            tried(
                &with(Codec::Hevc),
                &["obs_qsv11_soft_v2", X264, "ffmpeg_svt_av1"],
                &[]
            ),
            pairs(&[(X264, 2)])
        );
        assert_eq!(tried(&with(Codec::H264), &[], &[]), []);
    }

    #[test]
    fn the_processor_is_held_to_1080p_and_30_frames_a_second() {
        let quality = Quality {
            frames_per_second: 120,
            ..Quality::default()
        };
        let attempts = plan(&quality, QHD, &ids(&[NVIDIA[0], X264]), |_| false);
        let card = &attempts[0];
        assert_eq!((card.height, card.frames_per_second), (1440, 120));
        let processor = attempts.last().unwrap();
        assert_eq!(processor.encoder, X264);
        assert_eq!((processor.height, processor.frames_per_second), (1080, 30));

        // Under the limits already, nothing changes.
        let small = Quality {
            resolution: Resolution::P720,
            frames_per_second: 30,
            ..Quality::default()
        };
        let processor = &plan(&small, QHD, &ids(&[X264]), |_| false)[0];
        assert_eq!((processor.height, processor.frames_per_second), (720, 30));
    }

    #[test]
    fn each_attempt_gets_the_rate_for_what_it_really_records() {
        let quality = Quality {
            level: Level::High,
            codec: Codec::Hevc,
            frames_per_second: 60,
            ..Quality::default()
        };
        let attempts = plan(&quality, QHD, &ids(&[NVIDIA[1], NVIDIA[0], X264]), |_| {
            false
        });
        // HEVC at 1440p60, then H.264 at 1440p60, then H.264 at 1080p30 on
        // the processor: 40 Mbps × 1.15, × 1.5, and × 0.5625^0.75 ×
        // 0.5^0.75 × 1.5.
        let rates: Vec<(u8, u32)> = attempts
            .iter()
            .map(|attempt| (attempt.quality, attempt.top_kbps))
            .collect();
        assert_eq!(
            rates,
            [
                (26, 46_000),
                (26, 46_000),
                (26, 60_000),
                (26, 60_000),
                (26, 23_172)
            ]
        );
    }

    #[test]
    fn a_resolution_above_the_screen_is_the_screen_s() {
        let quality = Quality {
            resolution: Resolution::P2160,
            ..Quality::default()
        };
        let attempts = plan(&quality, FULL_HD, &ids(&[NVIDIA[0]]), |_| false);
        assert_eq!(attempts[0].height, 1080);
        assert_eq!(attempts[0].top_kbps, 24_357);
    }

    #[test]
    fn an_encoder_left_out_is_not_tried() {
        let found = [NVIDIA[1], NVIDIA[0], X264];
        assert_eq!(
            tried(&with(Codec::Hevc), &found, &[NVIDIA[1]]),
            pairs(&[(NVIDIA[0], 2), (NVIDIA[0], 0), (X264, 2)])
        );
    }

    #[test]
    fn with_every_encoder_left_out_all_are_tried() {
        let found = [NVIDIA[0], X264];
        assert_eq!(
            tried(&with(Codec::H264), &found, &[NVIDIA[0], X264]),
            pairs(&[(NVIDIA[0], 2), (NVIDIA[0], 0), (X264, 2)])
        );
    }

    #[test]
    fn the_encoders_found_are_shown_by_card_and_codec() {
        let found = ids(&[
            AMD[2],
            X264,
            NVIDIA[2],
            "ffmpeg_svt_av1",
            NVIDIA[0],
            AMD[0],
            NVIDIA[1],
        ]);
        assert_eq!(
            in_order(&found),
            ids(&[NVIDIA[0], NVIDIA[1], NVIDIA[2], AMD[0], AMD[2], X264])
        );
    }

    const PC: fn() -> PcFacts = || PcFacts {
        driver: "NVIDIA GeForce RTX 3070 32.0.15.6094".into(),
        started: 1_000_000,
    };
    const MINUTE: Duration = Duration::from_secs(60);
    const HOUR: Duration = Duration::from_secs(60 * 60);
    const DAY: u64 = 24 * 60 * 60;
    /// The wall-clock time the tests' runs start at.
    const WALL: u64 = 1_000_600;

    fn fresh() -> LeftOut {
        LeftOut::new(Remembered::default(), &PC(), WALL)
    }

    /// The next run of the app on the same PC, `later` seconds on.
    fn next_run(last: &LeftOut, pc: &PcFacts, later: u64) -> LeftOut {
        LeftOut::new(last.remembered().clone(), pc, WALL + later)
    }

    #[test]
    fn a_failed_encoder_is_left_out_for_thirty_minutes_doubling_to_a_day() {
        let mut left_out = fresh();
        let nvenc = NVIDIA[0];
        assert!(!left_out.is_left_out(nvenc, Duration::ZERO, WALL));

        // Each failure, and how long it leaves the encoder out.
        let table = [
            (1, 30 * MINUTE),
            (2, HOUR),
            (3, 2 * HOUR),
            (4, 4 * HOUR),
            (5, 8 * HOUR),
            (6, 16 * HOUR),
            (7, 24 * HOUR),
            (8, 24 * HOUR),
        ];
        let mut now = Duration::ZERO;
        for (failure, wait) in table {
            assert_eq!(
                left_out.failed(nvenc, now, WALL),
                LeftOutFor::Run(wait),
                "failure {failure}"
            );
            assert!(left_out.is_left_out(nvenc, now + wait - MINUTE, WALL));
            assert!(!left_out.is_left_out(nvenc, now + wait, WALL));
            now += wait;
        }
        // Only the one that failed.
        assert!(!left_out.is_left_out(X264, Duration::ZERO, WALL));
    }

    #[test]
    fn a_failure_in_one_run_is_not_held_against_the_next() {
        let mut first = fresh();
        first.failed(NVIDIA[0], Duration::ZERO, WALL);

        let second = next_run(&first, &PC(), 60);
        assert!(!second.is_left_out(NVIDIA[0], Duration::ZERO, WALL + 60));
    }

    #[test]
    fn an_encoder_that_failed_in_two_runs_is_left_out_for_a_week() {
        let mut first = fresh();
        first.failed(NVIDIA[0], Duration::ZERO, WALL);
        // Failing twice in one run is still one run.
        assert_eq!(first.failed(NVIDIA[0], HOUR, WALL), LeftOutFor::Run(HOUR));

        let mut second = next_run(&first, &PC(), 60);
        assert_eq!(
            second.failed(NVIDIA[0], Duration::ZERO, WALL + 60),
            LeftOutFor::Week
        );

        // The third run, the same day: still left out, from its start.
        let third = next_run(&second, &PC(), DAY / 2);
        assert!(third.is_left_out(NVIDIA[0], Duration::ZERO, WALL + DAY / 2));
        assert!(!third.is_left_out(X264, Duration::ZERO, WALL + DAY / 2));
        // A week on it is tried again.
        let later = next_run(&second, &PC(), 60 + 7 * DAY);
        assert!(!later.is_left_out(NVIDIA[0], Duration::ZERO, WALL + 60 + 7 * DAY));
    }

    /// An encoder remembered as failing, as the run after finds it.
    fn remembered() -> LeftOut {
        let mut first = fresh();
        first.failed(NVIDIA[0], Duration::ZERO, WALL);
        let mut second = next_run(&first, &PC(), 60);
        second.failed(NVIDIA[0], Duration::ZERO, WALL + 60);
        second
    }

    #[test]
    fn a_new_graphics_driver_gives_a_remembered_encoder_a_new_try() {
        let new_driver = PcFacts {
            driver: "NVIDIA GeForce RTX 3070 32.0.15.7000".into(),
            ..PC()
        };
        let mut run = next_run(&remembered(), &new_driver, 3600);
        assert!(!run.is_left_out(NVIDIA[0], Duration::ZERO, WALL + 3600));
        // And its earlier runs are forgotten: one more failure is one run.
        assert_eq!(
            run.failed(NVIDIA[0], Duration::ZERO, WALL + 3600),
            LeftOutFor::Run(30 * MINUTE)
        );
    }

    #[test]
    fn a_restarted_pc_gives_a_remembered_encoder_a_new_try() {
        let restarted = PcFacts {
            started: PC().started + 3000,
            ..PC()
        };
        let mut run = next_run(&remembered(), &restarted, 3600);
        assert!(!run.is_left_out(NVIDIA[0], Duration::ZERO, WALL + 3600));
        // It is still an encoder that fails: once more and it is out again.
        assert_eq!(
            run.failed(NVIDIA[0], Duration::ZERO, WALL + 3600),
            LeftOutFor::Week
        );

        // The PC's start is read a little differently each time.
        let same = PcFacts {
            started: PC().started + 2,
            ..PC()
        };
        let run = next_run(&remembered(), &same, 3600);
        assert!(run.is_left_out(NVIDIA[0], Duration::ZERO, WALL + 3600));
    }

    #[test]
    fn a_fresh_choice_by_the_user_gives_every_encoder_a_new_try() {
        let mut run = remembered();
        run.failed(X264, Duration::ZERO, WALL + 60);
        run.fresh_choice();
        assert!(!run.is_left_out(NVIDIA[0], Duration::ZERO, WALL + 60));
        assert!(!run.is_left_out(X264, Duration::ZERO, WALL + 60));
        assert_eq!(run.remembered().encoders.len(), 0);
    }

    #[test]
    fn an_encoder_that_works_again_is_forgiven() {
        let mut first = fresh();
        first.failed(NVIDIA[0], Duration::ZERO, WALL);
        assert!(first.worked(NVIDIA[0]));
        assert!(!first.worked(NVIDIA[0]));
        assert!(!first.is_left_out(NVIDIA[0], Duration::ZERO, WALL));

        // So a failure in the next run is that run's first.
        let mut second = next_run(&first, &PC(), 60);
        assert_eq!(
            second.failed(NVIDIA[0], Duration::ZERO, WALL + 60),
            LeftOutFor::Run(30 * MINUTE)
        );
    }

    #[test]
    fn what_is_remembered_is_stored_by_name() {
        let json = serde_json::to_string(remembered().remembered()).unwrap();
        assert_eq!(
            json,
            "{\"driver\":\"NVIDIA GeForce RTX 3070 32.0.15.6094\",\"pcStarted\":1000000,\
             \"encoders\":{\"obs_nvenc_h264_tex\":{\"failedRuns\":2,\"leftOutUntil\":1605460}}}"
        );
        assert_eq!(
            serde_json::from_str::<Remembered>("{}").unwrap(),
            Remembered::default()
        );
    }

    // HDR recordings (#88).

    /// The plan on a screen in Windows HDR or not, as (encoder, B-frames,
    /// HDR) triples.
    fn tried_on(quality: &Quality, in_hdr: bool, found: &[&str]) -> Vec<(String, u8, bool)> {
        plan_for(quality, QHD, in_hdr, &ids(found), |_| false)
            .into_iter()
            .map(|attempt| (attempt.encoder, attempt.b_frames, attempt.hdr))
            .collect()
    }

    fn triples(triples: &[(&str, u8, bool)]) -> Vec<(String, u8, bool)> {
        triples
            .iter()
            .map(|(id, b, hdr)| (id.to_string(), *b, *hdr))
            .collect()
    }

    fn hdr(codec: Codec) -> Quality {
        Quality {
            codec,
            hdr: true,
            ..Quality::default()
        }
    }

    #[test]
    fn hdr_is_tried_first_then_without_b_frames_then_without_hdr() {
        assert_eq!(
            tried_on(&hdr(Codec::Hevc), true, &[NVIDIA[1], X264]),
            triples(&[
                (NVIDIA[1], 2, true),
                (NVIDIA[1], 0, true),
                (NVIDIA[1], 0, false),
                (X264, 2, false),
            ])
        );
    }

    #[test]
    fn a_screen_that_is_not_in_hdr_is_recorded_normally() {
        let found = [NVIDIA[0], NVIDIA[1], NVIDIA[2], X264];
        let normal = Quality {
            hdr: false,
            ..hdr(Codec::Hevc)
        };
        let on_a_normal_screen = tried_on(&hdr(Codec::Hevc), false, &found);
        assert_eq!(on_a_normal_screen, tried_on(&normal, true, &found));
        assert!(on_a_normal_screen.iter().all(|(_, _, hdr)| !hdr));
        // And `plan` is the plan for a screen that is not in HDR.
        let attempts = plan(&hdr(Codec::Hevc), QHD, &ids(&found), |_| false);
        assert!(attempts.iter().all(|attempt| !attempt.hdr));
    }

    #[test]
    fn h264_is_never_asked_for_hdr() {
        // Chosen with HDR on: recorded normally, in the usual order.
        let found = [NVIDIA[0], NVIDIA[1], NVIDIA[2], X264];
        assert_eq!(
            tried_on(&hdr(Codec::H264), true, &found),
            triples(&[
                (NVIDIA[0], 2, false),
                (NVIDIA[0], 0, false),
                (NVIDIA[1], 2, false),
                (NVIDIA[1], 0, false),
                (NVIDIA[2], 2, false),
                (NVIDIA[2], 0, false),
                (X264, 2, false),
            ])
        );
        // As a fallback: after the codecs that can hold HDR.
        assert_eq!(
            tried_on(&hdr(Codec::Hevc), true, &found),
            triples(&[
                (NVIDIA[1], 2, true),
                (NVIDIA[1], 0, true),
                (NVIDIA[1], 0, false),
                (NVIDIA[2], 2, true),
                (NVIDIA[2], 0, true),
                (NVIDIA[2], 0, false),
                (NVIDIA[0], 2, false),
                (NVIDIA[0], 0, false),
                (X264, 2, false),
            ])
        );
    }

    #[test]
    fn a_codec_the_card_lacks_becomes_the_other_one_that_holds_hdr() {
        // An older NVIDIA card: no AV1. Its HEVC keeps the brightness; its
        // H.264 would not.
        let plan = tried_on(&hdr(Codec::Av1), true, &[NVIDIA[0], NVIDIA[1], X264]);
        assert_eq!(plan[0], (NVIDIA[1].to_string(), 2, true));
        // The first card is still used up before the next one.
        let plan = tried_on(&hdr(Codec::Av1), true, &[NVIDIA[0], INTEL[2], X264]);
        assert_eq!(plan[0], (NVIDIA[0].to_string(), 2, false));
        assert_eq!(plan[2], (INTEL[2].to_string(), 2, true));
    }
}
