//! Instant replay's rules: how long it keeps, how much memory that may
//! take, when it runs, when a save is refused, and what a clip is called.
//! All pure; the engine applies them (`Engine::act`, `Engine::step`) and
//! the recorder does the keeping.
//!
//! Rules it holds:
//! - Instant replay keeps one of [`LENGTHS`], 5 minutes unless changed. The
//!   shorter save keeps one of [`QUICK_LENGTHS`], 30 s unless changed.
//! - It is kept in memory. What it may take is the most the encoder can
//!   produce in that time, plus a quarter, plus 64 MB, and never more than
//!   a quarter of the PC's memory or half of what is free.
//! - It runs only while a game is in front, and for [`GRACE`] after the
//!   game left, unless the setting that says so is off.
//! - A save is refused, with its reason, when instant replay is off, when
//!   it or the recording it shares its pictures with is paused, when no
//!   game is in front, before it ran [`RUN_AT_LEAST`], when no new picture
//!   comes, while another save runs, when the folder cannot be written to,
//!   and when the disk has less room than the clip plus 300 MB.
//! - A saved clip that is empty, or that left under 64 MB free, failed.
//! - A clip is named after the game and the moment it was saved, and goes
//!   into the game's folder: the game in front, or the one that was within
//!   the clip's length, or else "Desktop".

use std::time::Duration;

use crate::platform::LocalTime;
use crate::recorder::ReplayState;

/// The lengths instant replay can keep, in seconds.
pub const LENGTHS: [u32; 12] = [15, 30, 60, 90, 120, 180, 240, 300, 420, 600, 900, 1200];
/// The length it keeps until the player chooses another.
pub const DEFAULT_LENGTH: u32 = 300;
/// The lengths the shorter save can keep, in seconds.
pub const QUICK_LENGTHS: [u32; 6] = [10, 15, 20, 30, 45, 60];
pub const DEFAULT_QUICK_LENGTH: u32 = 30;
/// How long instant replay goes on after the game left the front.
pub const GRACE: Duration = Duration::from_secs(15);
/// Instant replay must have run this long before a save.
pub const RUN_AT_LEAST: Duration = Duration::from_secs(2);
/// The folder a clip goes to when no game was in front.
pub const DESKTOP: &str = "Desktop";

const MIB: u64 = 1024 * 1024;
/// Memory allowed on top of the worst case and its quarter.
const MEMORY_ON_TOP: u64 = 64 * MIB;
/// Room the disk must have besides the clip.
const ROOM_BESIDES_THE_CLIP: u64 = 300 * MIB;
/// A save that leaves less than this free failed.
const LEAST_LEFT_AFTER: u64 = 64 * MIB;
/// The sound's bitrate, in kilobits a second.
const SOUND_KBPS: u64 = 192;

/// The length in `choices` nearest to `seconds`, for a settings file that
/// holds another.
pub fn nearest(choices: &[u32], seconds: u32) -> u32 {
    choices
        .iter()
        .copied()
        .min_by_key(|choice| choice.abs_diff(seconds))
        .unwrap_or(seconds)
}

/// The PC's memory, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub free: u64,
}

/// The most `seconds` of video at `kbps`, with its sound, can take: bytes.
pub fn worst_case(kbps: u32, seconds: u32) -> u64 {
    (u64::from(kbps) + SOUND_KBPS) * 1000 / 8 * u64::from(seconds)
}

/// The memory instant replay may take to keep `seconds` at `kbps`, in
/// bytes. A PC whose memory cannot be read is held to the worst case only.
pub fn memory_cap(kbps: u32, seconds: u32, memory: Option<Memory>) -> u64 {
    let worst = worst_case(kbps, seconds);
    let cap = worst + worst / 4 + MEMORY_ON_TOP;
    match memory {
        Some(memory) => cap.min(memory.total / 4).min(memory.free / 2),
        None => cap,
    }
}

/// How many seconds at `kbps` fit in `cap` bytes at the worst, when that is
/// less than the `seconds` asked for.
pub fn shortened_to(cap: u64, kbps: u32, seconds: u32) -> Option<u32> {
    let a_second = worst_case(kbps, 1).max(1);
    let fit = u32::try_from(cap / a_second).unwrap_or(u32::MAX);
    (fit < seconds).then_some(fit)
}

/// Why a save is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Off,
    Paused,
    Waiting,
    Starting,
    Behind,
    Busy,
    FolderBlocked,
    Disk,
}

impl Refusal {
    /// The reason as a sentence, for the confirmation and the activity.
    pub fn sentence(self) -> &'static str {
        match self {
            Refusal::Off => "Instant replay is off.",
            Refusal::Paused => "Instant replay is paused.",
            Refusal::Waiting => "Instant replay is waiting for a game.",
            Refusal::Starting => "Instant replay is still starting.",
            Refusal::Behind => "The recorder is behind: no new picture is coming.",
            Refusal::Busy => "Still saving the previous clip.",
            Refusal::FolderBlocked => "The recordings folder cannot be written to.",
            Refusal::Disk => "The disk has no room for the clip.",
        }
    }
}

/// What a save is judged by.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    /// The setting, and a recorder that can keep one.
    pub on: bool,
    /// The player paused it, or the recording it shares its pictures with
    /// is paused.
    pub paused: bool,
    /// A game is in front, or was within the grace, or need not be.
    pub in_a_game: bool,
    pub state: ReplayState,
    pub now: Duration,
    /// A save is still being written.
    pub saving: bool,
    /// The clip's folder exists and can be written to.
    pub folder_ok: bool,
    /// Free bytes on the clip's disk; `None` when they cannot be read,
    /// which is taken as room.
    pub free: Option<u64>,
    /// How many seconds the save is of.
    pub seconds: u32,
}

/// Why a save cannot work now, or `None` when it can.
pub fn refusal(facts: &Facts) -> Option<Refusal> {
    if !facts.on {
        return Some(Refusal::Off);
    }
    if facts.paused {
        return Some(Refusal::Paused);
    }
    if !facts.in_a_game {
        return Some(Refusal::Waiting);
    }
    let kbps = match facts.state {
        ReplayState::Off | ReplayState::Starting => return Some(Refusal::Starting),
        ReplayState::Behind => return Some(Refusal::Behind),
        ReplayState::Keeping { since, .. } if facts.now.saturating_sub(since) < RUN_AT_LEAST => {
            return Some(Refusal::Starting);
        }
        ReplayState::Keeping { kbps, .. } => kbps,
    };
    if facts.saving {
        return Some(Refusal::Busy);
    }
    if !facts.folder_ok {
        return Some(Refusal::FolderBlocked);
    }
    let needed = worst_case(kbps, facts.seconds) + ROOM_BESIDES_THE_CLIP;
    if facts.free.is_some_and(|free| free < needed) {
        return Some(Refusal::Disk);
    }
    None
}

/// Why a clip that was written does not count as saved, if it does not.
/// `size` is the file's; `free` is what the disk has left.
pub fn failed_after_all(size: u64, free: Option<u64>) -> Option<&'static str> {
    if size == 0 {
        return Some("The clip came out empty.");
    }
    if free.is_some_and(|free| free < LEAST_LEFT_AFTER) {
        return Some("The disk filled up while the clip was saved.");
    }
    None
}

/// Whether instant replay runs, by whether a game is in front.
#[derive(Debug, Default)]
pub struct Gate {
    /// When a game was last in front.
    last_in_front: Option<Duration>,
}

impl Gate {
    /// Whether instant replay runs at `now`: a game is in front, or was
    /// within the grace.
    pub fn is_open(&mut self, in_front: bool, now: Duration) -> bool {
        if in_front {
            self.last_in_front = Some(now);
        }
        self.last_in_front
            .is_some_and(|at| now.saturating_sub(at) <= GRACE)
    }
}

/// The game whose folder a clip goes to: the one in front or, failing
/// that, the last one that was, if that is no longer ago than the clip is
/// long.
#[derive(Debug, Default)]
pub struct LastGame {
    game: Option<(String, Duration)>,
}

impl LastGame {
    /// Notes that `game` is in front at `now`.
    pub fn in_front(&mut self, game: &str, now: Duration) {
        match &mut self.game {
            Some((name, at)) if name == game => *at = now,
            _ => self.game = Some((game.to_string(), now)),
        }
    }

    /// The folder for a clip of `seconds` saved at `now`.
    pub fn folder_for(&self, seconds: u32, now: Duration) -> &str {
        match &self.game {
            Some((name, at))
                if now.saturating_sub(*at) <= Duration::from_secs(seconds.into())
                    && !name.is_empty() =>
            {
                name
            }
            _ => DESKTOP,
        }
    }
}

/// A clip's file name without its extension: `Deadlock 2026-12-10
/// 21-05-00`.
pub fn clip_name(game: &str, at: LocalTime) -> String {
    let LocalTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = at;
    format!("{game} {year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;

    fn keeping(since: u64) -> ReplayState {
        ReplayState::Keeping {
            since: Duration::from_secs(since),
            kbps: 16_000,
        }
    }

    /// A save that works: five minutes kept for a minute, plenty of disk.
    fn facts() -> Facts {
        Facts {
            on: true,
            paused: false,
            in_a_game: true,
            state: keeping(0),
            now: Duration::from_secs(60),
            saving: false,
            folder_ok: true,
            free: Some(100 * GIB),
            seconds: 300,
        }
    }

    #[test]
    fn the_lengths_run_from_fifteen_seconds_to_twenty_minutes_with_five_by_default() {
        assert_eq!(LENGTHS.first(), Some(&15));
        assert_eq!(LENGTHS.last(), Some(&1200));
        assert!(LENGTHS.contains(&DEFAULT_LENGTH));
        assert_eq!(DEFAULT_LENGTH, 300);
        assert!(QUICK_LENGTHS.contains(&DEFAULT_QUICK_LENGTH));
        assert_eq!((QUICK_LENGTHS[0], QUICK_LENGTHS[5]), (10, 60));
    }

    #[test]
    fn a_length_that_is_no_choice_becomes_the_nearest_one() {
        assert_eq!(nearest(&LENGTHS, 300), 300);
        assert_eq!(nearest(&LENGTHS, 100), 90);
        assert_eq!(nearest(&LENGTHS, 0), 15);
        assert_eq!(nearest(&LENGTHS, 99_999), 1200);
        assert_eq!(nearest(&QUICK_LENGTHS, 300), 60);
    }

    #[test]
    fn memory_is_the_worst_case_plus_a_quarter_plus_64_mb() {
        // 16 Mbps of video and 192 kbps of sound for 300 s: 607.2 MB.
        let worst = 16_192 * 1000 / 8 * 300;
        assert_eq!(worst_case(16_000, 300), worst);

        let cap = memory_cap(16_000, 300, None);

        assert_eq!(cap, worst + worst / 4 + 64 * MIB);
        let plenty = Memory {
            total: 64 * GIB,
            free: 40 * GIB,
        };
        assert_eq!(memory_cap(16_000, 300, Some(plenty)), cap);
    }

    #[test]
    fn memory_is_never_over_a_quarter_of_the_pc_s_or_half_of_what_is_free() {
        let small = Memory {
            total: 2 * GIB,
            free: 2 * GIB,
        };
        assert_eq!(memory_cap(16_000, 300, Some(small)), GIB / 2);

        let full = Memory {
            total: 64 * GIB,
            free: 400 * MIB,
        };
        assert_eq!(memory_cap(16_000, 300, Some(full)), 200 * MIB);
    }

    #[test]
    fn a_cap_too_small_for_the_length_says_how_much_fits() {
        // 200 MB at 2.024 MB a second.
        assert_eq!(shortened_to(200 * MIB, 16_000, 300), Some(103));
        assert_eq!(
            shortened_to(memory_cap(16_000, 300, None), 16_000, 300),
            None
        );
    }

    #[test]
    fn a_save_that_can_work_is_not_refused() {
        assert_eq!(refusal(&facts()), None);
    }

    #[test]
    fn every_refusal_names_its_reason() {
        let cases = [
            (
                Facts {
                    on: false,
                    ..facts()
                },
                Refusal::Off,
            ),
            (
                Facts {
                    paused: true,
                    ..facts()
                },
                Refusal::Paused,
            ),
            (
                Facts {
                    in_a_game: false,
                    ..facts()
                },
                Refusal::Waiting,
            ),
            (
                Facts {
                    state: ReplayState::Starting,
                    ..facts()
                },
                Refusal::Starting,
            ),
            (
                Facts {
                    state: ReplayState::Off,
                    ..facts()
                },
                Refusal::Starting,
            ),
            (
                Facts {
                    state: ReplayState::Behind,
                    ..facts()
                },
                Refusal::Behind,
            ),
            (
                Facts {
                    saving: true,
                    ..facts()
                },
                Refusal::Busy,
            ),
            (
                Facts {
                    folder_ok: false,
                    ..facts()
                },
                Refusal::FolderBlocked,
            ),
            (
                Facts {
                    free: Some(800 * MIB),
                    ..facts()
                },
                Refusal::Disk,
            ),
        ];
        for (facts, expected) in cases {
            assert_eq!(refusal(&facts), Some(expected));
        }
        assert_eq!(Refusal::Busy.sentence(), "Still saving the previous clip.");
    }

    #[test]
    fn instant_replay_must_have_run_two_seconds() {
        let at = |seconds| Facts {
            state: keeping(58),
            now: Duration::from_secs(seconds),
            ..facts()
        };

        assert_eq!(refusal(&at(59)), Some(Refusal::Starting));
        assert_eq!(refusal(&at(60)), None);
    }

    #[test]
    fn the_disk_needs_the_clip_and_300_mb_more() {
        // 30 s at the worst is 60.72 MB.
        let clip = worst_case(16_000, 30);
        let with = |free| Facts {
            seconds: 30,
            free,
            ..facts()
        };

        assert_eq!(refusal(&with(Some(clip + 300 * MIB))), None);
        assert_eq!(
            refusal(&with(Some(clip + 300 * MIB - 1))),
            Some(Refusal::Disk)
        );
        // A disk that cannot be read is taken to have room.
        assert_eq!(refusal(&with(None)), None);
    }

    #[test]
    fn an_empty_clip_or_a_disk_left_under_64_mb_is_a_failed_save() {
        assert_eq!(failed_after_all(1, Some(64 * MIB)), None);
        assert_eq!(failed_after_all(1, None), None);
        assert!(failed_after_all(0, Some(GIB)).is_some());
        assert!(failed_after_all(1, Some(64 * MIB - 1)).is_some());
    }

    #[test]
    fn instant_replay_runs_while_a_game_is_in_front_and_fifteen_seconds_after() {
        let mut gate = Gate::default();
        let at = Duration::from_secs;

        assert!(!gate.is_open(false, at(0)));
        assert!(gate.is_open(true, at(10)));
        assert!(gate.is_open(false, at(25)));
        assert!(!gate.is_open(false, at(26)));
        assert!(gate.is_open(true, at(40)));
    }

    #[test]
    fn a_clip_goes_to_the_game_that_was_in_front_within_its_length() {
        let mut last = LastGame::default();
        let at = Duration::from_secs;
        assert_eq!(last.folder_for(300, at(5)), "Desktop");

        last.in_front("Deadlock", at(100));

        assert_eq!(last.folder_for(300, at(400)), "Deadlock");
        assert_eq!(last.folder_for(300, at(401)), "Desktop");
        assert_eq!(last.folder_for(30, at(131)), "Desktop");
    }

    #[test]
    fn a_clip_is_named_after_the_game_and_the_moment() {
        let at = LocalTime {
            year: 2026,
            month: 12,
            day: 10,
            hour: 21,
            minute: 5,
            second: 0,
        };

        assert_eq!(clip_name("Deadlock", at), "Deadlock 2026-12-10 21-05-00");
    }
}
