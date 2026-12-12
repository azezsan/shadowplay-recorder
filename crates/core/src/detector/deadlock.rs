//! Deadlock's detector: reads match events out of the console log.
//!
//! Deadlock writes the console log only when launched with
//! [`ConsoleLog::launch_option`]. The log is found through the manual
//! override in the settings, else through the Steam install.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use super::{Detector, GameEvent, Signals};
use crate::game::GameIdentity;
use crate::settings::Settings;
use crate::steam;
use crate::tail::Tailer;

/// Where a Steam game writes its console log, and what makes it write one.
pub struct ConsoleLog {
    /// Folder name under `steamapps/common`.
    pub install_dir: &'static str,
    /// Console log path inside the install folder.
    pub path: &'static str,
    /// Steam launch option that makes the game write its console log.
    pub launch_option: &'static str,
}

pub const CONSOLE_LOG: ConsoleLog = ConsoleLog {
    install_dir: "Deadlock",
    path: "game/citadel/console.log",
    launch_option: "-condebug",
};

/// Maps that mean a real match. Bot, sandbox and custom maps are absent.
const RECORDABLE_MAPS: &[&str] = &["start"];

const MISSING_LOG_WARNING_AFTER: Duration = Duration::from_secs(30);

static MATCH_STARTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Lobby\s+\d+\s+for\s+Match\s+(\d+)\s+created").unwrap());
static MATCH_ENDED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Lobby\s+\d+\s+for\s+Match\s+\d+\s+destroyed").unwrap());
static MAP_LOADED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\[Client\]\s+Map:\s+"([^"]+)""#).unwrap());

fn parse_line(line: &str) -> Option<GameEvent> {
    if let Some(c) = MATCH_STARTED.captures(line) {
        return Some(GameEvent::MatchStarted {
            match_id: c[1].to_string(),
        });
    }
    if MATCH_ENDED.is_match(line) {
        return Some(GameEvent::MatchEnded);
    }
    MAP_LOADED.captures(line).map(|c| GameEvent::MapLoaded {
        recordable: RECORDABLE_MAPS.contains(&&c[1]),
        map: c[1].to_string(),
    })
}

/// The console log to follow: the manual override, else the Steam install.
pub fn console_log_path(
    settings: &Settings,
    game: &GameIdentity,
    steam_root: Option<&Path>,
) -> Option<PathBuf> {
    settings
        .console_log
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| steam::console_log_path(steam_root?, game, &CONSOLE_LOG))
}

/// Makes Deadlock's detector.
pub fn detector() -> Box<dyn Detector> {
    Box::new(DeadlockDetector::default())
}

#[derive(Default)]
struct DeadlockDetector {
    tailer: Option<Tailer>,
    /// The manual override the tailer was found with.
    console_log_setting: Option<String>,
    log_missing_since: Option<Duration>,
    warned_log_missing: bool,
}

impl Detector for DeadlockDetector {
    fn poll(&mut self, signals: &Signals<'_>, now: Duration) -> Vec<GameEvent> {
        if self.console_log_setting != signals.settings.console_log {
            self.console_log_setting = signals.settings.console_log.clone();
            self.tailer = None;
        }
        if self.tailer.is_none() {
            let steam_root = (signals.steam_root)();
            self.tailer = console_log_path(signals.settings, signals.game, steam_root.as_deref())
                .inspect(|path| log::info!("following {path:?}"))
                .map(Tailer::new);
        }
        let Some(result) = self.tailer.as_mut().and_then(Tailer::poll) else {
            let since = *self.log_missing_since.get_or_insert(now);
            if !self.warned_log_missing && now - since >= MISSING_LOG_WARNING_AFTER {
                self.warned_log_missing = true;
                log::warn!(
                    "{} is running but writes no console log; add {} to its Steam launch options",
                    signals.game.name,
                    CONSOLE_LOG.launch_option
                );
            }
            return Vec::new();
        };
        self.log_missing_since = None;
        self.warned_log_missing = false;
        if result.truncated {
            log::info!("the console log was restarted; reading it from the beginning");
        }
        result
            .lines
            .iter()
            .filter_map(|line| parse_line(line))
            .collect()
    }

    fn game_closed(&mut self) {
        self.tailer = None;
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    use super::*;
    use crate::game::DEADLOCK;

    #[test]
    fn parses_match_events() {
        let parse = parse_line;
        assert_eq!(
            parse("Lobby 5 for Match 81038409 created"),
            Some(GameEvent::MatchStarted {
                match_id: "81038409".into()
            })
        );
        assert_eq!(
            parse("Lobby 5 for Match 81038409 destroyed"),
            Some(GameEvent::MatchEnded)
        );
        assert_eq!(
            parse(r#"[Client] Map: "start""#),
            Some(GameEvent::MapLoaded {
                map: "start".into(),
                recordable: true
            })
        );
        assert_eq!(parse("some unrelated line"), None);
        assert_eq!(parse("[Client] Players: 12 (0 bots) / 12 humans"), None);
    }

    #[test]
    fn only_listed_maps_are_recordable() {
        assert_eq!(
            parse_line(r#"[Client] Map: "sandbox""#),
            Some(GameEvent::MapLoaded {
                map: "sandbox".into(),
                recordable: false
            })
        );
    }

    #[test]
    fn turns_console_log_lines_into_match_events() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("console.log");
        fs::write(&log, "Lobby 1 for Match 7 created\n").unwrap();
        let settings = Settings {
            console_log: Some(log.to_string_lossy().into()),
            ..Settings::default()
        };
        let signals = Signals {
            game: &DEADLOCK,
            settings: &settings,
            steam_root: &|| None,
        };
        let mut detector = detector();
        let second = Duration::from_secs(1);
        assert_eq!(detector.poll(&signals, second), [], "old lines are skipped");

        let mut file = OpenOptions::new().append(true).open(&log).unwrap();
        file.write_all(
            b"Lobby 5 for Match 81038409 created\nnoise\n[Client] Map: \"start\"\nLobby 5 for Match 81038409 destroyed\n",
        )
        .unwrap();
        assert_eq!(
            detector.poll(&signals, second * 2),
            [
                GameEvent::MatchStarted {
                    match_id: "81038409".into()
                },
                GameEvent::MapLoaded {
                    map: "start".into(),
                    recordable: true
                },
                GameEvent::MatchEnded,
            ]
        );
        assert_eq!(detector.poll(&signals, second * 3), []);
    }
}
