//! The engine's part in instant replay on disk (#82): the journal of the
//! game in front, and the clips recovered from rings a crash left.
//!
//! - While instant replay is on and a game is in front, the engine notes
//!   the game and the time in the journal, every
//!   `replay_disk::JOURNAL_EVERY` seconds.
//! - Each ring the recorder says was left is judged by
//!   `replay_disk::recovers`: if a game was in front within the ring's
//!   kept length before the ring was last written, it becomes a clip in
//!   that game's folder, named after the moment the ring stopped, and the
//!   player is told "Clip recovered". Otherwise it is removed.
//! - A recovered clip is judged like a saved one: an empty file is none.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{ClipNews, Engine, name_clip, working_clip_name};
use crate::engine::Host;
use crate::recorder::{LeftoverReplay, Recorder};
use crate::recording_name;
use crate::replay_disk::{self, Journal};
use crate::session::GameWindow;

/// A leftover ring being turned into a clip.
struct Recovering {
    /// The hidden file it is written to.
    working: PathBuf,
    /// The game's folder it goes in.
    folder: PathBuf,
    /// The name it gets once it is whole, without " (2)" or the extension.
    name: String,
}

#[derive(Default)]
pub(super) struct ReplayOnDisk {
    /// Where the journal is kept. `None` keeps none and recovers nothing.
    journal: Option<PathBuf>,
    /// When the journal was last written, in seconds since 1970.
    written_at: Option<u64>,
    /// Leftover rings waiting to be recovered, with their games.
    waiting: VecDeque<(LeftoverReplay, String)>,
    recovering: Option<Recovering>,
}

fn seconds(wall: SystemTime) -> u64 {
    wall.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl<R: Recorder, W: GameWindow, H: Host> Engine<R, W, H> {
    /// Keeps the journal of the game in front in `file`, and recovers
    /// clips from the instant replay files a crash left.
    pub fn keep_replay_journal_in(&mut self, file: PathBuf) {
        self.replay_on_disk.journal = Some(file);
    }

    /// Called on every step, after instant replay was seen to.
    pub(super) fn look_after_replay_on_disk(&mut self, wall: SystemTime) {
        let Some(journal) = self.replay_on_disk.journal.clone() else {
            return;
        };
        // Before the journal is written: a leftover is judged by what the
        // journal said when its ring stopped.
        self.judge_leftovers(&journal);
        self.write_journal(&journal, seconds(wall));
        self.finish_recovery();
        self.begin_recovery();
    }

    fn write_journal(&mut self, journal: &Path, now: u64) {
        if !(self.in_front && self.settings.instant_replay.on) {
            return;
        }
        let due = self
            .replay_on_disk
            .written_at
            .is_none_or(|at| now.abs_diff(at) >= replay_disk::JOURNAL_EVERY);
        let Some(game) = self.followed().filter(|_| due) else {
            return;
        };
        let entry = Journal {
            game: crate::recognise::clean_name(&game.name),
            at: now,
        };
        self.replay_on_disk.written_at = Some(now);
        if let Err(e) = entry.write(journal) {
            log::warn!("could not note the game in front for instant replay: {e}");
        }
    }

    /// Decides for each ring the recorder says was left whether it becomes
    /// a clip.
    fn judge_leftovers(&mut self, journal: &Path) {
        let leftovers = self.session.recorder_mut().leftover_replays();
        if leftovers.is_empty() {
            return;
        }
        let noted = Journal::read(journal);
        for leftover in leftovers {
            match replay_disk::recovers(noted.as_ref(), leftover.stopped_at, leftover.seconds) {
                Some(game) => {
                    let game = game.to_string();
                    self.replay_on_disk.waiting.push_back((leftover, game));
                }
                None => {
                    log::info!(
                        "instant replay left a file from before, with no game in front near its \
                         end; removed"
                    );
                    self.session.recorder_mut().discard_replay(&leftover);
                }
            }
        }
    }

    /// Whether a leftover ring is being turned into a clip.
    pub(super) fn is_recovering(&self) -> bool {
        self.replay_on_disk.recovering.is_some()
    }

    /// Starts on the next leftover ring, one at a time.
    fn begin_recovery(&mut self) {
        if self.replay_on_disk.recovering.is_some() {
            return;
        }
        self.take_up_folder();
        let Some(root) = self.folder.clone() else {
            // Without a recordings folder there is nowhere for a clip.
            for (leftover, _) in std::mem::take(&mut self.replay_on_disk.waiting) {
                self.session.recorder_mut().discard_replay(&leftover);
            }
            return;
        };
        let Some((leftover, game)) = self.replay_on_disk.waiting.pop_front() else {
            return;
        };
        let game = recording_name::game_folder(&game);
        let folder = Path::new(&root).join(&game);
        if let Err(e) = std::fs::create_dir_all(&folder) {
            log::warn!("no clip recovered: the game's folder could not be made: {e}");
            self.session.recorder_mut().discard_replay(&leftover);
            return;
        }
        let stopped = UNIX_EPOCH + Duration::from_secs(leftover.stopped_at);
        let name = recording_name::stem(&game, stopped, &self.session.config.zone, None);
        log::info!("recovering a clip from the instant replay a crash left");
        let working = working_clip_name(&folder);
        self.session
            .recorder_mut()
            .recover_replay(&leftover, &working);
        self.replay_on_disk.recovering = Some(Recovering {
            working,
            folder,
            name,
        });
    }

    /// Gives a recovered clip its name and tells the player.
    fn finish_recovery(&mut self) {
        if self.replay_on_disk.recovering.is_none() {
            return;
        }
        let Some(recovered) = self.session.recorder_mut().recovered_replay() else {
            return;
        };
        let Some(Recovering {
            working,
            folder,
            name,
        }) = self.replay_on_disk.recovering.take()
        else {
            return;
        };
        let working = match recovered {
            Ok(written) => written,
            Err(why) => {
                let _ = std::fs::remove_file(&working);
                return log::warn!("no clip recovered: {why}");
            }
        };
        if std::fs::metadata(&working).map_or(0, |facts| facts.len()) == 0 {
            let _ = std::fs::remove_file(&working);
            return log::warn!("no clip recovered: it came out empty");
        }
        let file = match name_clip(&working, &folder, &name) {
            Ok(file) => file,
            Err(e) => {
                let _ = std::fs::remove_file(&working);
                return log::warn!("no clip recovered: it could not be named: {e}");
            }
        };
        log::info!("clip recovered: {}", file.display());
        self.clip_news.push(ClipNews::Recovered { file });
    }
}
