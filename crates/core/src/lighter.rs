//! Recording lighter when a game makes recording fall behind: when the
//! engine's frame counters say so, and what is done about it. Pure rules
//! over made-up or real counts; the built-in recorder feeds them and plans
//! each start from what they answer.
//!
//! Rules it enforces:
//! - The engine's counters are sampled every 5 s. A 20 s window in which
//!   over a tenth of the pictures lagged (were not drawn in time) or were
//!   skipped (the encoder did not take them) is a window behind. Three
//!   such windows in a row, a minute, is falling behind.
//! - A game that falls behind is recorded one step lighter: lighter
//!   encoder settings, then 60 frames a second, then 1080p, then 30 frames
//!   a second, then the processor's encoder. Each step keeps the ones
//!   before it. A step that would change nothing for the chosen quality on
//!   this PC is passed over.
//! - Steps are kept per game. Another game is recorded as chosen.
//! - A step that did not help ends the stepping: when the loss after it is
//!   not at least a quarter lower than the loss that led to it, something
//!   else holds the game back and a lighter recording would only look
//!   worse.
//! - A day after the game last fell behind, one step is taken back, and
//!   the stepping may go on again.
//!
//! When a step takes effect is the built-in recorder's rule: at the next
//! start, never in a recording that is running.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::quality::{Quality, Resolution, Screen};
use crate::recorder_process::protocol::FrameCounts;

/// How often the counters are sampled.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(5);
/// The length of one window.
pub const WINDOW: Duration = Duration::from_secs(20);
/// How many windows behind in a row are falling behind: a minute.
pub const WINDOWS_IN_A_ROW: u32 = 3;
/// A window is behind when more than this many pictures in a thousand
/// lagged or were skipped.
pub const BEHIND_ABOVE: u32 = 100;
/// How long after a game last fell behind one step is taken back, in
/// seconds.
pub const QUIET_FOR: u64 = 24 * 60 * 60;
/// A step helped when the loss after it is at most this many quarters of
/// the loss before it.
const HELPED_BELOW_QUARTERS: u32 = 3;
/// The frame rates and the height the steps bring a recording down to.
const FIRST_FRAMES_PER_SECOND: u32 = 60;
const LAST_FRAMES_PER_SECOND: u32 = 30;
const LINES: u32 = 1080;

/// The share of pictures lost between two readings of the counters, in
/// pictures in a thousand: the greater of the lagged share and the skipped
/// share. Nothing when no picture was counted.
fn loss_between(from: FrameCounts, to: FrameCounts) -> u32 {
    let share = |lost: u64, of: u64| match of {
        0 => 0,
        of => u32::try_from(lost.min(of) * 1000 / of).unwrap_or(1000),
    };
    share(to.lagged - from.lagged, to.rendered - from.rendered)
        .max(share(to.skipped - from.skipped, to.encoded - from.encoded))
}

/// Watches one recording's frame counters for falling behind.
#[derive(Debug, Default)]
pub struct Watch {
    /// The last sample taken.
    last: Option<(Duration, FrameCounts)>,
    /// Where the window being filled began.
    window: Option<(Duration, FrameCounts)>,
    /// How many windows in a row were behind, and their losses added up.
    behind: u32,
    lost: u32,
}

impl Watch {
    /// Takes the counters as read at `at`. Readings sooner than 5 s after
    /// the last sample are passed over, so they may come as often as they
    /// like. Returns the loss, in pictures in a thousand, when this
    /// reading ends a minute of falling behind.
    pub fn sample(&mut self, at: Duration, counts: FrameCounts) -> Option<u32> {
        if let Some((last_at, last)) = self.last {
            let went_back = counts.rendered < last.rendered
                || counts.lagged < last.lagged
                || counts.encoded < last.encoded
                || counts.skipped < last.skipped;
            // The engine started counting again: so does the watch.
            if went_back || at < last_at {
                *self = Self::default();
            } else if at - last_at < SAMPLE_EVERY {
                return None;
            }
        }
        self.last = Some((at, counts));
        let Some((began, from)) = self.window else {
            self.window = Some((at, counts));
            return None;
        };
        if at - began < WINDOW {
            return None;
        }
        self.window = Some((at, counts));
        let loss = loss_between(from, counts);
        if loss <= BEHIND_ABOVE {
            self.behind = 0;
            self.lost = 0;
            return None;
        }
        self.behind += 1;
        self.lost += loss;
        if self.behind < WINDOWS_IN_A_ROW {
            return None;
        }
        let mean = self.lost / self.behind;
        self.behind = 0;
        self.lost = 0;
        Some(mean)
    }
}

/// One way of recording lighter. The order is the order they are taken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    /// The encoder is asked to work less for each picture.
    LighterSettings,
    Frames60,
    Lines1080,
    Frames30,
    /// The processor encodes, so the graphics card is left to the game.
    Processor,
}

impl Step {
    pub const ALL: [Step; 5] = [
        Step::LighterSettings,
        Step::Frames60,
        Step::Lines1080,
        Step::Frames30,
        Step::Processor,
    ];

    /// The step in words, for the activity.
    pub fn name(self) -> &'static str {
        match self {
            Step::LighterSettings => "lighter encoder settings",
            Step::Frames60 => "60 frames a second",
            Step::Lines1080 => "1080p",
            Step::Frames30 => "30 frames a second",
            Step::Processor => "the processor's encoder",
        }
    }

    /// Whether taking this step changes a recording of `quality` on
    /// `machine`.
    fn changes(self, quality: &Quality, machine: Machine) -> bool {
        match self {
            Step::LighterSettings => true,
            Step::Frames60 => quality.frames_per_second > FIRST_FRAMES_PER_SECOND,
            Step::Lines1080 => quality.resolution.height_on(machine.screen) > LINES,
            Step::Frames30 => quality.frames_per_second > LAST_FRAMES_PER_SECOND,
            Step::Processor => machine.card && machine.processor,
        }
    }
}

/// What of the PC decides which steps change anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Machine {
    pub screen: Screen,
    /// A graphics card's encoder was found.
    pub card: bool,
    /// The processor's encoder was found.
    pub processor: bool,
}

/// How a recording is made after a game's steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lightened {
    /// The chosen quality with the steps' frame rate and height.
    pub quality: Quality,
    /// Encoders are asked for their lighter settings.
    pub lighter_settings: bool,
    /// Only the processor's encoder is used.
    pub processor: bool,
}

/// What came of a game falling behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The game is recorded this step lighter from the next start.
    Stepped(Step),
    /// The last step did not help, so no further one is taken.
    DidNotHelp(Step),
    /// Every step that changes anything is already taken.
    NoStepLeft,
}

/// One game's steps. Kept between runs of the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Game {
    /// The last step taken; it and every step before it hold. `None` while
    /// the game is recorded as chosen.
    pub step: Option<Step>,
    /// When the game last fell behind or was eased, in seconds since 1970.
    pub since: u64,
    /// The loss that led to the last step, in pictures in a thousand.
    pub loss_before: Option<u32>,
    /// The last step did not help: no further step is taken.
    pub stopped: bool,
}

impl Game {
    /// How `quality` is recorded for this game.
    pub fn lightened(&self, quality: &Quality) -> Lightened {
        let holds = |step: Step| self.step.is_some_and(|taken| taken >= step);
        let mut quality = *quality;
        if holds(Step::Frames60) {
            quality.frames_per_second = quality.frames_per_second.min(FIRST_FRAMES_PER_SECOND);
        }
        if holds(Step::Frames30) {
            quality.frames_per_second = quality.frames_per_second.min(LAST_FRAMES_PER_SECOND);
        }
        // Native on a screen of 1080 lines or fewer stays the screen's own.
        if holds(Step::Lines1080)
            && matches!(
                quality.resolution,
                Resolution::Native | Resolution::P2160 | Resolution::P1440
            )
        {
            quality.resolution = Resolution::P1080;
        }
        Lightened {
            quality,
            lighter_settings: holds(Step::LighterSettings),
            processor: holds(Step::Processor),
        }
    }

    /// A recording of the game, made as [`Game::lightened`] says, fell
    /// behind at `wall`, losing `loss` pictures in a thousand. Call it once
    /// for a recording: the step it takes is not in use before the next.
    pub fn fell_behind(
        &mut self,
        loss: u32,
        wall: u64,
        quality: &Quality,
        machine: Machine,
    ) -> Outcome {
        self.since = wall;
        if let (Some(step), Some(before)) = (self.step, self.loss_before)
            && (self.stopped || loss * 4 > before * HELPED_BELOW_QUARTERS)
        {
            self.stopped = true;
            return Outcome::DidNotHelp(step);
        }
        let next = Step::ALL.into_iter().find(|step| {
            self.step.is_none_or(|taken| *step > taken) && step.changes(quality, machine)
        });
        match next {
            Some(step) => {
                self.step = Some(step);
                self.loss_before = Some(loss);
                Outcome::Stepped(step)
            }
            None => Outcome::NoStepLeft,
        }
    }

    /// Takes one step back when the game last fell behind a day or more
    /// before `wall`. Returns whether it did. Call it before a start.
    pub fn ease(&mut self, wall: u64, quality: &Quality, machine: Machine) -> bool {
        let Some(taken) = self.step else {
            return false;
        };
        if wall.saturating_sub(self.since) < QUIET_FOR {
            return false;
        }
        self.step = Step::ALL
            .into_iter()
            .rev()
            .find(|step| *step < taken && step.changes(quality, machine));
        self.since = wall;
        self.loss_before = None;
        self.stopped = false;
        true
    }
}

/// Every game's steps, by the game's executable name. Stored as a JSON file
/// beside the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Games {
    pub games: BTreeMap<String, Game>,
}

impl Games {
    /// The steps of the game whose executable is `process`.
    pub fn of(&self, process: &str) -> Game {
        self.games
            .get(&process.to_ascii_lowercase())
            .copied()
            .unwrap_or_default()
    }

    /// Keeps `game` as the steps of `process`. A game recorded as chosen is
    /// not kept at all.
    pub fn keep(&mut self, process: &str, game: Game) {
        let process = process.to_ascii_lowercase();
        if game.step.is_none() {
            self.games.remove(&process);
        } else {
            self.games.insert(process, game);
        }
    }

    /// The user chose a quality again: every game is recorded as chosen.
    pub fn fresh_choice(&mut self) {
        self.games.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::{Codec, Level};

    /// Feeds a watch one reading every `every` seconds for `seconds`, with
    /// `lagged` and `skipped` pictures lost out of each 300 drawn and 300
    /// encoded in 5 s. Returns each answer that was not `None`, with the
    /// second it came at.
    fn watched(
        watch: &mut Watch,
        from: u64,
        seconds: u64,
        every: u64,
        lagged: u64,
        skipped: u64,
    ) -> Vec<(u64, u32)> {
        let mut said = Vec::new();
        for second in (from..=from + seconds).step_by(every as usize) {
            let counts = FrameCounts {
                rendered: second * 60,
                lagged: (second - from) * lagged / 5,
                encoded: second * 60,
                skipped: (second - from) * skipped / 5,
            };
            if let Some(loss) = watch.sample(Duration::from_secs(second), counts) {
                said.push((second, loss));
            }
        }
        said
    }

    /// What a watch said: the second, and the loss.
    type Said = [(u64, u32)];

    #[test]
    fn a_minute_of_windows_behind_is_falling_behind() {
        // (lagged, skipped) out of 300 each 5 s, and what a watch says of
        // 70 s of it.
        let cases: [(u64, u64, &Said); 6] = [
            (0, 0, &[]),
            // Exactly a tenth is not over a tenth.
            (30, 0, &[]),
            (0, 30, &[]),
            // 12% lagged: said at the end of the third window.
            (36, 0, &[(60, 120)]),
            // 50% skipped.
            (0, 150, &[(60, 500)]),
            // The greater share counts, not the two added up.
            (24, 27, &[]),
        ];
        for (lagged, skipped, expected) in cases {
            let said = watched(&mut Watch::default(), 0, 70, 5, lagged, skipped);
            assert_eq!(said, expected, "{lagged} lagged, {skipped} skipped");
        }
    }

    #[test]
    fn readings_between_samples_change_nothing() {
        let every_second = watched(&mut Watch::default(), 0, 70, 1, 60, 0);

        assert_eq!(every_second, vec![(60, 200)]);
    }

    #[test]
    fn a_window_that_keeps_up_starts_the_minute_over() {
        let mut watch = Watch::default();
        let mut counts = FrameCounts::default();
        let mut said = Vec::new();
        // Each 20 s window's lagged pictures out of 1200: two behind, one
        // not, then three behind.
        for (window, lagged) in [300, 300, 60, 300, 300, 300].into_iter().enumerate() {
            if window == 0 {
                watch.sample(Duration::ZERO, counts);
            }
            counts.rendered += 1200;
            counts.encoded += 1200;
            counts.lagged += lagged;
            let at = (window as u64 + 1) * 20;
            if let Some(loss) = watch.sample(Duration::from_secs(at), counts) {
                said.push((at, loss));
            }
        }

        assert_eq!(said, vec![(120, 250)]);
    }

    #[test]
    fn counters_that_start_over_start_the_watch_over() {
        let mut watch = Watch::default();
        // 40 s behind, then the engine counts from nothing again.
        assert_eq!(watched(&mut watch, 0, 40, 5, 150, 0), vec![]);

        let said = watched(&mut watch, 100, 70, 5, 150, 0);

        // A full minute after the new beginning, not 20 s after it.
        assert_eq!(said, vec![(160, 500)]);
    }

    #[test]
    fn a_recording_with_no_pictures_counted_is_not_behind() {
        let mut watch = Watch::default();
        for second in (0..=90).step_by(5) {
            let said = watch.sample(Duration::from_secs(second), FrameCounts::default());
            assert_eq!(said, None);
        }
    }

    const QHD_240: Quality = Quality {
        level: Level::Balanced,
        codec: Codec::H264,
        resolution: Resolution::Native,
        frames_per_second: 240,
        custom_quality: 22,
        custom_top_mbps: 40,
        hdr: false,
    };

    const QHD: Machine = Machine {
        screen: Screen {
            width: 2560,
            height: 1440,
            refresh: 240,
        },
        card: true,
        processor: true,
    };

    const FULL_HD: Machine = Machine {
        screen: Screen {
            width: 1920,
            height: 1080,
            refresh: 144,
        },
        card: true,
        processor: true,
    };

    /// What `game` comes to: frames a second, height on the machine's
    /// screen, lighter settings, the processor only.
    fn recorded(game: &Game, quality: &Quality, machine: Machine) -> (u32, u32, bool, bool) {
        let lightened = game.lightened(quality);
        (
            lightened.quality.frames_per_second,
            lightened.quality.resolution.height_on(machine.screen),
            lightened.lighter_settings,
            lightened.processor,
        )
    }

    /// Falls behind again and again, each time with a loss a third lower,
    /// so every step counts as having helped.
    fn steps_down(quality: &Quality, machine: Machine) -> Vec<(Outcome, (u32, u32, bool, bool))> {
        let mut game = Game::default();
        let mut loss = 900;
        let mut came = Vec::new();
        loop {
            let outcome = game.fell_behind(loss, 1_000, quality, machine);
            came.push((outcome, recorded(&game, quality, machine)));
            loss = loss * 2 / 3;
            if !matches!(outcome, Outcome::Stepped(_)) {
                return came;
            }
        }
    }

    #[test]
    fn the_steps_come_in_their_order_and_each_keeps_the_ones_before() {
        assert_eq!(
            recorded(&Game::default(), &QHD_240, QHD),
            (240, 1440, false, false)
        );

        assert_eq!(
            steps_down(&QHD_240, QHD),
            vec![
                (
                    Outcome::Stepped(Step::LighterSettings),
                    (240, 1440, true, false)
                ),
                (Outcome::Stepped(Step::Frames60), (60, 1440, true, false)),
                (Outcome::Stepped(Step::Lines1080), (60, 1080, true, false)),
                (Outcome::Stepped(Step::Frames30), (30, 1080, true, false)),
                (Outcome::Stepped(Step::Processor), (30, 1080, true, true)),
                (Outcome::NoStepLeft, (30, 1080, true, true)),
            ]
        );
    }

    #[test]
    fn a_step_that_would_change_nothing_is_passed_over() {
        // 60 frames a second on a 1080p screen: neither "60 frames a
        // second" nor "1080p" would change the recording.
        let chosen = Quality::default();

        let outcomes: Vec<Outcome> = steps_down(&chosen, FULL_HD)
            .into_iter()
            .map(|(outcome, _)| outcome)
            .collect();

        assert_eq!(
            outcomes,
            vec![
                Outcome::Stepped(Step::LighterSettings),
                Outcome::Stepped(Step::Frames30),
                Outcome::Stepped(Step::Processor),
                Outcome::NoStepLeft,
            ]
        );
    }

    #[test]
    fn the_processor_is_no_step_on_a_pc_without_both_kinds_of_encoder() {
        let chosen = Quality {
            frames_per_second: 30,
            ..Quality::default()
        };
        for (card, processor) in [(true, false), (false, true), (false, false)] {
            let machine = Machine {
                card,
                processor,
                ..FULL_HD
            };

            let outcomes: Vec<Outcome> = steps_down(&chosen, machine)
                .into_iter()
                .map(|(outcome, _)| outcome)
                .collect();

            assert_eq!(
                outcomes,
                vec![Outcome::Stepped(Step::LighterSettings), Outcome::NoStepLeft],
                "card: {card}, processor: {processor}"
            );
        }
    }

    #[test]
    fn a_chosen_resolution_under_1080p_is_kept() {
        let chosen = Quality {
            resolution: Resolution::P720,
            ..QHD_240
        };
        let game = Game {
            step: Some(Step::Processor),
            ..Game::default()
        };

        assert_eq!(recorded(&game, &chosen, QHD), (30, 720, true, true));
    }

    #[test]
    fn stepping_stops_when_a_step_did_not_help() {
        // The loss before a step, the loss after it, and whether the next
        // step is taken.
        let cases = [
            (400, 400, false),
            (400, 500, false),
            // A quarter lower is the least that counts as help.
            (400, 301, false),
            (400, 300, true),
            (400, 120, true),
        ];
        for (before, after, goes_on) in cases {
            let mut game = Game::default();
            assert_eq!(
                game.fell_behind(before, 1_000, &QHD_240, QHD),
                Outcome::Stepped(Step::LighterSettings)
            );

            let outcome = game.fell_behind(after, 2_000, &QHD_240, QHD);

            let expected = match goes_on {
                true => Outcome::Stepped(Step::Frames60),
                false => Outcome::DidNotHelp(Step::LighterSettings),
            };
            assert_eq!(outcome, expected, "{before} then {after}");
            assert_eq!(game.stopped, !goes_on);
        }
    }

    #[test]
    fn once_stopped_no_step_is_taken_however_low_the_loss() {
        let mut game = Game::default();
        game.fell_behind(400, 1_000, &QHD_240, QHD);
        game.fell_behind(400, 2_000, &QHD_240, QHD);

        let outcome = game.fell_behind(110, 3_000, &QHD_240, QHD);

        assert_eq!(outcome, Outcome::DidNotHelp(Step::LighterSettings));
        assert_eq!(game.step, Some(Step::LighterSettings));
    }

    #[test]
    fn a_quiet_day_takes_one_step_back() {
        const DAY: u64 = 24 * 60 * 60;
        let mut game = Game::default();
        game.fell_behind(600, 1_000, &QHD_240, QHD);
        game.fell_behind(400, 2_000, &QHD_240, QHD);
        game.fell_behind(250, 3_000, &QHD_240, QHD);
        assert_eq!(game.step, Some(Step::Lines1080));

        // A second short of a day since it last fell behind.
        assert!(!game.ease(3_000 + DAY - 1, &QHD_240, QHD));
        assert_eq!(game.step, Some(Step::Lines1080));

        assert!(game.ease(3_000 + DAY, &QHD_240, QHD));
        assert_eq!(game.step, Some(Step::Frames60));

        // The next step back needs a day of its own.
        assert!(!game.ease(3_000 + DAY + 60, &QHD_240, QHD));
        assert!(game.ease(3_000 + 2 * DAY, &QHD_240, QHD));
        assert!(game.ease(3_000 + 3 * DAY, &QHD_240, QHD));
        assert_eq!(
            game,
            Game {
                since: 3_000 + 3 * DAY,
                ..Game::default()
            }
        );
        assert!(!game.ease(3_000 + 9 * DAY, &QHD_240, QHD));
    }

    #[test]
    fn easing_goes_back_to_a_step_that_changed_something() {
        // On a 1080p screen at 60, "30 frames a second" came straight
        // after "lighter encoder settings".
        let chosen = Quality::default();
        let mut game = Game {
            step: Some(Step::Frames30),
            since: 0,
            ..Game::default()
        };

        assert!(game.ease(QUIET_FOR, &chosen, FULL_HD));

        assert_eq!(game.step, Some(Step::LighterSettings));
    }

    #[test]
    fn falling_behind_puts_the_quiet_day_off() {
        let mut game = Game::default();
        game.fell_behind(600, 1_000, &QHD_240, QHD);
        game.fell_behind(600, 50_000, &QHD_240, QHD);

        assert!(!game.ease(1_000 + QUIET_FOR, &QHD_240, QHD));
        assert!(game.ease(50_000 + QUIET_FOR, &QHD_240, QHD));
    }

    #[test]
    fn easing_lets_the_stepping_go_on() {
        let mut game = Game::default();
        game.fell_behind(400, 1_000, &QHD_240, QHD);
        game.fell_behind(400, 2_000, &QHD_240, QHD);
        assert!(game.stopped);

        assert!(game.ease(2_000 + QUIET_FOR, &QHD_240, QHD));
        let outcome = game.fell_behind(400, 3_000 + QUIET_FOR, &QHD_240, QHD);

        assert_eq!(outcome, Outcome::Stepped(Step::LighterSettings));
    }

    #[test]
    fn steps_are_kept_for_each_game_by_itself() {
        let mut games = Games::default();
        let mut deadlock = games.of("Deadlock.exe");
        deadlock.fell_behind(400, 1_000, &QHD_240, QHD);
        games.keep("Deadlock.exe", deadlock);

        assert_eq!(games.of("deadlock.exe").step, Some(Step::LighterSettings));
        assert_eq!(games.of("cs2.exe"), Game::default());

        // A game back to what was chosen is no longer kept.
        let mut eased = games.of("deadlock.exe");
        eased.ease(1_000 + QUIET_FOR, &QHD_240, QHD);
        games.keep("deadlock.exe", eased);
        assert_eq!(games, Games::default());
    }

    #[test]
    fn the_steps_survive_the_file_they_are_kept_in() {
        let mut games = Games::default();
        let mut deadlock = Game::default();
        deadlock.fell_behind(400, 1_000, &QHD_240, QHD);
        games.keep("deadlock.exe", deadlock);

        let text = serde_json::to_string(&games).unwrap();

        assert_eq!(
            text,
            "{\"games\":{\"deadlock.exe\":{\"step\":\"lighterSettings\",\"since\":1000,\
             \"lossBefore\":400,\"stopped\":false}}}"
        );
        assert_eq!(serde_json::from_str::<Games>(&text).unwrap(), games);
        assert_eq!(
            serde_json::from_str::<Games>("{}").unwrap(),
            Games::default()
        );
    }
}
