//! Notices: what the Status page says when something is wrong with
//! recording. Only one shows at a time, the most important.
//!
//! **To add a notice**, add a variant to [`Notice`] at its place in the
//! order of importance and its sentence to [`Notice::text`]. Then make
//! whoever knows the cause list it: the built-in recorder's are listed by
//! `BuiltInRecorder::notices`. Nothing else needs to change; the app shows
//! [`most_important`] of everything listed.
//!
//! Other recorders running on the PC are a notice too, with rules of their
//! own ([`OtherRecorders`]): each is told once ever, and never while a game
//! runs.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use crate::platform;

/// Something wrong with recording, for the Status page. The variants are in
/// order of importance, the most important first: that order is the one the
/// page follows, so a new notice goes where it belongs, not at the end.
///
/// The order is the recorder reference's ("Status, notices and the
/// report"), with the two notices that are this app's own at its ends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Notice {
    /// The recorder process is not running, so nothing can be recorded.
    /// `why` is a sentence.
    RecorderDown { why: String },
    /// The graphics driver is older than the recorder's encoder needs.
    DriverTooOld,
    /// Windows refused the recorder a sound device.
    SoundDeviceRefused,
    /// The PC cannot keep up: pictures are being skipped, and no lighter
    /// step is left for the game, or the last one did not help.
    FallingBehind,
    /// The game could not be captured directly, so the screen is recorded.
    /// `why` is the recorder process's reason, without a full stop.
    CaptureFallback { why: String },
    /// No chosen app gives a picture, so the screen is recorded. `why` is
    /// the built-in recorder's sentence.
    AppsFallback { why: String },
    /// No picture comes out of the encoder, or no encoder would start.
    /// `why` is a sentence.
    EncoderFailed { why: String },
    /// The processor encodes because no graphics card encoder started.
    EncoderFallback,
    /// HDR is chosen and the recording is made without it. `why` says
    /// what is in the way.
    NoHdr { why: NoHdr },
    /// Instant replay is held in memory because its file could not be used.
    InstantReplayInMemory,
    /// Another program on the PC is recording too. `name` is its name.
    OtherRecorder { name: String },
}

impl Notice {
    /// The notice in words, for the Status page.
    pub fn text(&self) -> String {
        match self {
            Self::RecorderDown { why } => {
                format!("Nothing can be recorded right now. {why}")
            }
            Self::DriverTooOld => {
                "The graphics driver is too old for the recorder. Update it to record with the \
                 graphics card."
                    .into()
            }
            Self::SoundDeviceRefused => {
                "Windows refused the recorder a sound device, so a recording may be silent.".into()
            }
            Self::FallingBehind => {
                "The PC is not keeping up with the recording, so pictures are being skipped. \
                 Recording this game lighter did not fix it; lower graphics settings in the \
                 game may."
                    .into()
            }
            Self::CaptureFallback { why } => {
                format!("The screen is recorded instead of the game itself: {why}.")
            }
            Self::AppsFallback { why } => why.clone(),
            Self::EncoderFailed { why } => format!("Recording is not working. {why}"),
            Self::EncoderFallback => {
                "The graphics card's encoder did not start, so the processor encodes the \
                 recording. The game may run slower."
                    .into()
            }
            Self::NoHdr { why } => match why {
                NoHdr::H264 => "HDR is on, and recordings are made without it: H.264 cannot \
                                hold HDR. Choose HEVC or AV1 on the Quality page."
                    .into(),
                NoHdr::Screen => "HDR is on, and the recording is made without it: the screen \
                                  is not in Windows HDR."
                    .into(),
                NoHdr::Encoder => "HDR is on, and the recording is made without it: the \
                                   encoder would not record HDR."
                    .into(),
            },
            Self::InstantReplayInMemory => {
                "Instant replay is kept in memory, because its file could not be used.".into()
            }
            Self::OtherRecorder { name } => format!(
                "{name} is recording too. Two recorders at once can slow the game and each \
                 other; switch one off."
            ),
        }
    }
}

/// What keeps a recording from being HDR while HDR is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NoHdr {
    /// The codec chosen is H.264, which cannot hold HDR.
    H264,
    /// The screen is not in Windows HDR, so there is none to keep.
    Screen,
    /// No encoder that was tried would record HDR.
    Encoder,
}

/// The one notice to show out of all that hold now.
pub fn most_important(notices: impl IntoIterator<Item = Notice>) -> Option<Notice> {
    notices.into_iter().min()
}

/// How another recorder is known to be running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    /// One of these processes exists.
    Process(&'static [&'static str]),
    /// Game Bar is set to record in the background.
    GameBarBackground,
    /// ShadowPlay's Instant Replay is switched on.
    ShadowPlayInstantReplay,
}

/// Another program that records games.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OtherRecorder {
    /// What it is remembered by once told. Never change one.
    pub id: &'static str,
    pub name: &'static str,
    pub sign: Sign,
}

/// The other recorders the app looks for. OBS is left out on purpose: it
/// records only when its user tells it to.
pub const OTHER_RECORDERS: &[OtherRecorder] = &[
    OtherRecorder {
        id: "shadowplay-instant-replay",
        name: "ShadowPlay's Instant Replay",
        sign: Sign::ShadowPlayInstantReplay,
    },
    OtherRecorder {
        id: "game-bar-background",
        name: "Game Bar's background recording",
        sign: Sign::GameBarBackground,
    },
    OtherRecorder {
        id: "medal",
        name: "Medal",
        sign: Sign::Process(&["Medal.exe", "MedalEncoder.exe"]),
    },
    OtherRecorder {
        id: "steelseries-moments",
        name: "SteelSeries Moments",
        sign: Sign::Process(&["SteelSeriesCaptureSvc.exe"]),
    },
];

/// The other recorders of [`OTHER_RECORDERS`] running now, by `shows`,
/// which answers for one sign.
pub fn running(shows: impl Fn(Sign) -> bool) -> Vec<OtherRecorder> {
    OTHER_RECORDERS
        .iter()
        .copied()
        .filter(|recorder| shows(recorder.sign))
        .collect()
}

/// The other recorders running on this PC now.
pub fn running_on_this_pc() -> Vec<OtherRecorder> {
    running(|sign| match sign {
        Sign::Process(processes) => processes
            .iter()
            .any(|process| platform::is_process_running(process)),
        Sign::GameBarBackground => platform::game_bar_records_in_background(),
        Sign::ShadowPlayInstantReplay => platform::shadowplay_instant_replay_is_on(),
    })
}

/// Which other recorders the user was told about, and which of them the
/// Status page shows now.
///
/// Each is told once ever: the first time it is seen while no game runs,
/// the activity says so and the Status page shows it for as long as it
/// keeps running, until the app closes. After that it is never mentioned
/// again, in this run or a later one. One first seen while a game runs
/// waits for the game to close.
#[derive(Debug, Default)]
pub struct OtherRecorders {
    /// The ids told in any run.
    told: BTreeSet<String>,
    /// Those told in this run, which the page may still show.
    told_now: Vec<OtherRecorder>,
    /// Those of `told_now` running at the last look.
    showing: Vec<OtherRecorder>,
}

impl OtherRecorders {
    /// Starts from the ids told in earlier runs.
    pub fn new(told: impl IntoIterator<Item = String>) -> Self {
        Self {
            told: told.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Reads what [`OtherRecorders::save`] wrote. A file that is missing or
    /// cannot be read means nobody was told yet.
    pub fn load(file: &Path) -> Self {
        let told = fs::read_to_string(file).unwrap_or_default();
        Self::new(
            told.lines()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string),
        )
    }

    /// Writes the ids told so far, one a line.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let lines: String = self.told.iter().map(|id| format!("{id}\n")).collect();
        fs::write(file, lines)
    }

    /// Takes in the other recorders `found` running now. Returns true when
    /// someone was told for the first time, which is when to save.
    pub fn look(&mut self, found: &[OtherRecorder], game_running: bool) -> bool {
        let mut told_someone = false;
        if !game_running {
            for recorder in found {
                if self.told.insert(recorder.id.to_string()) {
                    log::warn!(
                        "{} is recording too; two recorders at once can slow the game and each \
                         other",
                        recorder.name
                    );
                    self.told_now.push(*recorder);
                    told_someone = true;
                }
            }
        }
        self.showing = self
            .told_now
            .iter()
            .copied()
            .filter(|told| found.contains(told))
            .collect();
        told_someone
    }

    /// The notices for the Status page.
    pub fn notices(&self) -> Vec<Notice> {
        self.showing
            .iter()
            .map(|recorder| Notice::OtherRecorder {
                name: recorder.name.to_string(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn why() -> String {
        "It is tried again in 5 minutes.".to_string()
    }

    #[test]
    fn the_most_important_notice_is_the_one_shown() {
        // The reference's order, between this app's own first and last.
        let in_order = [
            Notice::RecorderDown { why: why() },
            Notice::DriverTooOld,
            Notice::SoundDeviceRefused,
            Notice::FallingBehind,
            Notice::CaptureFallback {
                why: "the game cannot be opened".into(),
            },
            Notice::AppsFallback { why: why() },
            Notice::EncoderFailed { why: why() },
            Notice::EncoderFallback,
            Notice::NoHdr { why: NoHdr::H264 },
            Notice::NoHdr { why: NoHdr::Screen },
            Notice::NoHdr {
                why: NoHdr::Encoder,
            },
            Notice::InstantReplayInMemory,
            Notice::OtherRecorder {
                name: "Medal".into(),
            },
        ];

        for (place, notice) in in_order.iter().enumerate() {
            // Whatever order they are listed in.
            let mut holding: Vec<Notice> = in_order[place..].to_vec();
            holding.reverse();
            assert_eq!(most_important(holding).as_ref(), Some(notice));
        }
        assert_eq!(most_important([]), None);
    }

    #[test]
    fn every_notice_is_a_sentence_of_its_own() {
        let texts: BTreeSet<String> = [
            Notice::RecorderDown { why: why() },
            Notice::DriverTooOld,
            Notice::SoundDeviceRefused,
            Notice::FallingBehind,
            Notice::CaptureFallback {
                why: "the game cannot be opened".into(),
            },
            Notice::AppsFallback { why: why() },
            Notice::EncoderFailed { why: why() },
            Notice::EncoderFallback,
            Notice::NoHdr { why: NoHdr::H264 },
            Notice::NoHdr { why: NoHdr::Screen },
            Notice::NoHdr {
                why: NoHdr::Encoder,
            },
            Notice::InstantReplayInMemory,
            Notice::OtherRecorder {
                name: "Medal".into(),
            },
        ]
        .iter()
        .map(Notice::text)
        .collect();

        assert_eq!(texts.len(), 13);
        assert!(texts.iter().all(|text| text.ends_with('.')));
        assert_eq!(
            Notice::EncoderFailed { why: why() }.text(),
            "Recording is not working. It is tried again in 5 minutes."
        );
    }

    fn found(ids: &[&str]) -> Vec<OtherRecorder> {
        running(|sign| {
            OTHER_RECORDERS
                .iter()
                .any(|recorder| recorder.sign == sign && ids.contains(&recorder.id))
        })
    }

    fn names(others: &OtherRecorders) -> Vec<String> {
        others.notices().iter().map(Notice::text).collect()
    }

    #[test]
    fn shadowplay_s_instant_replay_and_game_bar_s_background_recording_are_looked_for() {
        let both = running(|sign| {
            matches!(
                sign,
                Sign::ShadowPlayInstantReplay | Sign::GameBarBackground
            )
        });

        let names: Vec<_> = both.iter().map(|recorder| recorder.name).collect();
        assert_eq!(
            names,
            [
                "ShadowPlay's Instant Replay",
                "Game Bar's background recording"
            ]
        );
    }

    #[test]
    fn another_recorder_is_told_once_and_shown_while_it_runs() {
        let mut others = OtherRecorders::default();

        assert!(others.look(&found(&["medal"]), false));
        assert_eq!(names(&others).len(), 1);
        assert!(names(&others)[0].starts_with("Medal is recording too."));

        assert!(!others.look(&found(&["medal"]), false), "told only once");
        assert_eq!(names(&others).len(), 1, "and still shown");

        others.look(&found(&[]), false);
        assert!(names(&others).is_empty(), "gone once it stopped");
    }

    #[test]
    fn each_recorder_is_told_by_itself() {
        let mut others = OtherRecorders::default();
        others.look(&found(&["medal"]), false);

        assert!(others.look(&found(&["medal", "game-bar-background"]), false));

        assert_eq!(names(&others).len(), 2);
    }

    #[test]
    fn another_recorder_is_never_told_while_a_game_runs() {
        let mut others = OtherRecorders::default();

        assert!(!others.look(&found(&["medal"]), true));
        assert!(names(&others).is_empty());

        assert!(
            others.look(&found(&["medal"]), false),
            "told after the game"
        );
        assert_eq!(names(&others).len(), 1);
    }

    #[test]
    fn a_recorder_told_in_an_earlier_run_is_never_told_again() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("data").join("told.txt");
        let mut others = OtherRecorders::load(&file);
        others.look(&found(&["medal"]), false);
        others.save(&file).unwrap();

        let mut later = OtherRecorders::load(&file);

        assert!(!later.look(&found(&["medal"]), false));
        assert!(names(&later).is_empty());
        assert!(later.look(&found(&["steelseries-moments"]), false));
    }
}
