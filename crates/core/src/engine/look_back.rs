//! Look back (#89): the engine's part of the look-back window.
//!
//! The look-back key comes in through `Engine::act` like every other. The
//! engine decides what the window shows by the rules of
//! `crate::look_back`, and hands the app what to do with
//! [`Engine::take_look_back_news`]:
//!
//! - While a recording runs, the window is given the recording's own file
//!   to read while it grows. The recorder is asked nothing but whether
//!   the app's sounds are being recorded: the recording is not stopped,
//!   paused or touched.
//! - With no recording and instant replay on, what instant replay holds is
//!   saved to a file in the look-back folder, outside the recordings
//!   folder, and the window is given that file once it is whole. The
//!   guards of a clip apply.
//! - With neither, the window says nothing is being kept.
//! - Over a game in exclusive full screen no window can show, so none is
//!   opened and the player is told what to change.
//!
//! A second press closes the window. A window the player closed by itself
//! is told with [`Engine::look_back_closed`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Engine, Host};
use crate::instant_replay::{self, Facts, Refusal};
use crate::look_back::{self, News, Shown, Source};
use crate::recorder::Recorder;
use crate::session::{GameWindow, Phase};

/// What the engine knows of the look-back window.
#[derive(Default)]
pub(super) struct LookBack {
    /// What the window shows; `None` while it is closed.
    open: Option<Open>,
    news: Vec<News>,
    /// Where what instant replay holds is fetched to.
    folder: Option<PathBuf>,
    /// Says whether the game in front is in exclusive full screen.
    full_screen: Option<Box<dyn Fn() -> bool>>,
    /// A fetch the window no longer waits for: the file is deleted once
    /// the recorder has written it.
    unwanted: bool,
    /// Fetched files no window shows any more, deleted when they can be.
    stale: Vec<PathBuf>,
    fetched: u32,
}

enum Open {
    /// The recording in progress at this file.
    Recording(PathBuf),
    /// What instant replay holds is being written.
    Fetching,
    /// What instant replay held, at this file.
    Replay(PathBuf),
    Nothing,
}

impl LookBack {
    /// Whether the recorder is writing what instant replay holds for the
    /// window.
    pub(super) fn is_fetching(&self) -> bool {
        self.unwanted || matches!(self.open, Some(Open::Fetching))
    }
}

impl<R: Recorder, W: GameWindow, H: Host> Engine<R, W, H> {
    /// Fetches what instant replay holds into `folder` when the window
    /// asks for it. It must not be the recordings folder: the files are
    /// the window's own and are deleted after it closes. Without this the
    /// system's temporary folder is used.
    pub fn look_back_in(&mut self, folder: PathBuf) {
        self.look_back.folder = Some(folder);
    }

    /// Asks `exclusive` whether the game in front fills the screen in
    /// exclusive full screen, each time the look-back key is pressed.
    /// Without this it is taken not to.
    pub fn look_back_over(&mut self, exclusive: impl Fn() -> bool + 'static) {
        self.look_back.full_screen = Some(Box::new(exclusive));
    }

    /// What the app is to do with the look-back window, oldest first,
    /// since the last call.
    pub fn take_look_back_news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.look_back.news)
    }

    /// Whether the window waits for what instant replay holds. The app
    /// steps the engine faster meanwhile.
    pub fn is_fetching_look_back(&self) -> bool {
        matches!(self.look_back.open, Some(Open::Fetching))
    }

    /// Whether the look-back window is open as far as the engine knows.
    pub fn is_looking_back(&self) -> bool {
        self.look_back.open.is_some()
    }

    /// The player closed the window by itself. No news follows.
    pub fn look_back_closed(&mut self) {
        match self.look_back.open.take() {
            Some(Open::Replay(file)) => self.look_back.stale.push(file),
            Some(Open::Fetching) => self.look_back.unwanted = true,
            _ => {}
        }
    }

    /// The look-back key: opens the window, or closes it.
    pub(super) fn toggle_look_back(&mut self, now: Duration) {
        if self.look_back.open.is_some() {
            self.look_back_closed();
            self.look_back.news.push(News::Close);
            return;
        }
        let exclusive = self.look_back.full_screen.as_ref().is_some_and(|ask| ask());
        if exclusive {
            log::warn!("{}", look_back::NEEDS_BORDERLESS);
            let why = look_back::NEEDS_BORDERLESS.to_string();
            self.look_back.news.push(News::CannotShow { why });
            return;
        }
        let recording = self.recording_looked_at();
        let replay =
            self.settings.instant_replay.on && self.recorder().capabilities().instant_replay;
        let shown = match (look_back::source(recording.is_some(), replay), recording) {
            (Source::Recording, Some(file)) => {
                log::info!("looking back at the recording in progress");
                self.look_back.open = Some(Open::Recording(file.clone()));
                let heard = !self.session.recorder_mut().hears_the_app();
                Shown::Recording { file, heard }
            }
            (Source::Recording | Source::InstantReplay, _) => self.fetch_replay(now),
            (Source::Nothing, _) => {
                self.look_back.open = Some(Open::Nothing);
                Shown::Nothing {
                    why: look_back::NOTHING_KEPT.into(),
                }
            }
        };
        self.look_back.news.push(News::Show(shown));
    }

    /// The file of the recording in progress, if one runs and its file
    /// can be read while it grows.
    fn recording_looked_at(&self) -> Option<PathBuf> {
        (self.session.phase() == Phase::Recording)
            .then(|| self.recorder().recording_file())
            .flatten()
    }

    /// Asks the recorder to write what instant replay holds for the
    /// window, or says why it cannot.
    fn fetch_replay(&mut self, now: Duration) -> Shown {
        let nothing = |why: &str| Shown::Nothing { why: why.into() };
        self.look_back.open = Some(Open::Nothing);
        let replay = self.settings.instant_replay;
        let folder = self.look_back_folder();
        let folder_ok = std::fs::create_dir_all(&folder).is_ok();
        let facts = Facts {
            on: true,
            paused: self.replay_paused || self.session.is_paused(),
            in_a_game: self.in_a_game,
            state: self.recorder().replay_state(),
            now,
            saving: self.clip.is_some() || self.look_back.is_fetching(),
            folder_ok,
            free: folder_ok
                .then(|| self.host.disk_space(&folder))
                .flatten()
                .map(|space| space.free),
            seconds: replay.seconds,
        };
        match instant_replay::refusal(&facts) {
            None => {}
            Some(Refusal::FolderBlocked) => {
                return nothing("Look-back has no folder to fetch instant replay into.");
            }
            Some(Refusal::Disk) => {
                return nothing("The disk has no room to fetch what instant replay holds.");
            }
            Some(refusal) => return nothing(refusal.sentence()),
        }
        self.sweep_look_back();
        self.look_back.fetched += 1;
        let name = format!(
            "look-back-{}-{}.mp4",
            std::process::id(),
            self.look_back.fetched
        );
        let file = folder.join(name);
        let _ = std::fs::remove_file(&file);
        match self.session.recorder_mut().save_replay(&file, false) {
            Ok(()) => {
                log::info!("looking back: fetching what instant replay holds");
                self.look_back.open = Some(Open::Fetching);
                Shown::Fetching
            }
            Err(why) => nothing(&why),
        }
    }

    fn look_back_folder(&self) -> PathBuf {
        let folder = self.look_back.folder.clone();
        folder.unwrap_or_else(|| std::env::temp_dir().join("recorder-app-look-back"))
    }

    /// Called on every step: takes what instant replay held once it is
    /// written, notices that the recording looked at has ended, and
    /// deletes fetched files nobody shows.
    pub(super) fn follow_look_back(&mut self) {
        if self.look_back.is_fetching()
            && let Some(saved) = self.session.recorder_mut().saved_replay()
        {
            self.fetched_replay(saved);
        }
        if let Some(Open::Recording(file)) = &self.look_back.open
            && self.recording_looked_at().as_ref() != Some(file)
        {
            log::info!("looking back: the recording has ended");
            self.look_back.open = Some(Open::Nothing);
            self.look_back.news.push(News::Show(Shown::Nothing {
                why: look_back::RECORDING_ENDED.into(),
            }));
        }
        self.sweep_look_back();
    }

    fn fetched_replay(&mut self, saved: Result<PathBuf, String>) {
        if std::mem::take(&mut self.look_back.unwanted) {
            // The window closed while this was written.
            self.look_back.stale.extend(saved.ok());
            return;
        }
        let whole = saved.and_then(|file| match size_of(&file) {
            0 => {
                self.look_back.stale.push(file);
                Err("What instant replay holds came out empty.".to_string())
            }
            _ => Ok(file),
        });
        let shown = match whole {
            Ok(file) => {
                self.look_back.open = Some(Open::Replay(file.clone()));
                let heard = !self.session.recorder_mut().hears_the_app();
                Shown::InstantReplay { file, heard }
            }
            Err(why) => {
                log::warn!("looking back: nothing fetched: {why}");
                self.look_back.open = Some(Open::Nothing);
                Shown::Nothing { why }
            }
        };
        self.look_back.news.push(News::Show(shown));
    }

    /// Deletes the fetched files no window shows. One that is still open
    /// in the window as it closes is tried again at the next step.
    fn sweep_look_back(&mut self) {
        self.look_back
            .stale
            .retain(|file| std::fs::remove_file(file).is_err() && file.exists());
    }

    /// On the way out: the window goes with the app, and so do its files.
    pub(super) fn end_look_back(&mut self) {
        if self.look_back.open.is_some() {
            self.look_back_closed();
            self.look_back.news.push(News::Close);
        }
        self.sweep_look_back();
    }
}

fn size_of(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |facts| facts.len())
}
