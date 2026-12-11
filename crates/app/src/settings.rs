//! The settings in use, and the one way to change them.
//!
//! [`SettingsStore`] lives in an entity for the life of the app. Saving
//! checks the window's draft with the core, writes the app's settings file
//! and hands the new settings to the engine thread, which takes them into
//! use before its next step. Anything that shows a setting observes the
//! entity.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;

use gpui_kit::Context;
use recorder_core::game::GameIdentity;
use recorder_core::hotkeys::Hotkeys;
use recorder_core::quality::Screen;
use recorder_core::settings::{Draft, Refusal, Settings};
use recorder_core::start_with_windows::StartWithWindows;

use crate::engine::EngineRequest;

pub struct SettingsStore {
    /// The settings as last loaded or saved: what the engine runs with.
    pub saved: Settings,
    /// The app's settings file. `None` when the OS gave the app no config
    /// folder; nothing can be saved then.
    pub path: Option<PathBuf>,
    /// Where saved settings go to reach the running engine.
    pub engine: Option<Sender<EngineRequest>>,
    /// The size in bytes of the disk holding a folder.
    pub disk_total: fn(&Path) -> Option<u64>,
    /// Held by Windows, not by the settings file.
    pub start_with_windows: Rc<dyn StartWithWindows>,
    /// The main screen, for what the Quality page offers. `None` when it
    /// cannot be read.
    pub screen: fn() -> Option<Screen>,
}

/// Why a draft was not saved.
#[derive(Debug, PartialEq)]
pub enum SaveError {
    /// The core refused values; each refusal names its field.
    Refused(Vec<Refusal>),
    /// The values were fine and could not be stored. A sentence for the
    /// user.
    Failed(String),
}

impl SettingsStore {
    pub fn recordings_folder(&self) -> Option<PathBuf> {
        self.saved.recordings_folder.clone().map(PathBuf::from)
    }

    /// Saves what the window holds. On a refusal or a failed write nothing
    /// changes: not the file, not the engine, not `saved`.
    pub fn save(&mut self, draft: &Draft, cx: &mut Context<Self>) -> Result<(), SaveError> {
        let settings = draft
            .check(&self.saved, self.disk_total)
            .map_err(SaveError::Refused)?;
        self.keep(settings, cx)
    }

    /// Saves changed hotkeys, leaving every other setting as it is saved.
    /// The Hotkeys page checks a key before it gets here.
    pub fn save_hotkeys(
        &mut self,
        hotkeys: Hotkeys,
        cx: &mut Context<Self>,
    ) -> Result<(), SaveError> {
        let settings = Settings {
            hotkeys,
            ..self.saved.clone()
        };
        self.keep(settings, cx)
    }

    /// Writes `settings` to the file and takes them into use.
    fn keep(&mut self, settings: Settings, cx: &mut Context<Self>) -> Result<(), SaveError> {
        let path = self.path.as_deref().ok_or_else(|| {
            SaveError::Failed("The app has no folder to keep its settings in.".into())
        })?;
        settings
            .save(path)
            .map_err(|e| SaveError::Failed(format!("Could not save the settings: {e}")))?;
        log::info!("settings saved");
        if let Some(engine) = &self.engine {
            let _ = engine.send(EngineRequest::ApplySettings(settings.clone()));
        }
        self.saved = settings;
        cx.notify();
        Ok(())
    }

    /// Changes settings that are not part of the settings page's draft and
    /// apply the moment they are flipped: writes the file and hands the
    /// result to the engine. On a failed write nothing changes, and the
    /// error is a sentence for the user.
    pub fn change(
        &mut self,
        change: impl FnOnce(&mut Settings),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut settings = self.saved.clone();
        change(&mut settings);
        if settings == self.saved {
            return Ok(());
        }
        let path = self
            .path
            .as_deref()
            .ok_or("The app has no folder to keep its settings in.")?;
        settings
            .save(path)
            .map_err(|e| format!("Could not save the settings: {e}"))?;
        if let Some(engine) = &self.engine {
            let _ = engine.send(EngineRequest::ApplySettings(settings.clone()));
        }
        self.saved = settings;
        cx.notify();
        Ok(())
    }

    /// Lists a game the engine has just followed for the first time, so it
    /// can be switched off on the Games page.
    pub fn game_seen(&mut self, game: &GameIdentity, cx: &mut Context<Self>) {
        let listed = self.change(
            |settings| {
                settings.add_game(game);
            },
            cx,
        );
        if let Err(e) = listed {
            log::warn!("{} could not be listed under Games: {e}", game.name);
        }
    }
}

// Screenshots (#83).
impl SettingsStore {
    /// Asks the engine to do what a hotkey would, for a button in the
    /// window. Nothing happens without an engine, as in most tests.
    pub fn act(&self, action: recorder_core::hotkeys::Action) {
        if let Some(engine) = &self.engine {
            // The engine thread is gone only while the app quits.
            let _ = engine.send(EngineRequest::Act(action));
        }
    }
}

// Controller buttons (#87).
impl SettingsStore {
    /// Saves changed controller combinations, leaving every other setting
    /// as it is saved. The Hotkeys page checks one before it gets here.
    pub fn save_controller_buttons(
        &mut self,
        controller_buttons: recorder_core::controller::Combinations,
        cx: &mut Context<Self>,
    ) -> Result<(), SaveError> {
        let settings = Settings {
            controller_buttons,
            ..self.saved.clone()
        };
        self.keep(settings, cx)
    }
}

#[cfg(test)]
pub mod testing {
    use std::cell::RefCell;

    use super::*;

    /// A "Start with Windows" held in memory. `fails` makes every change
    /// fail with that message, leaving the state as it was.
    #[derive(Default)]
    pub struct FakeStartWithWindows {
        pub enabled: RefCell<bool>,
        pub fails: RefCell<Option<String>>,
    }

    impl StartWithWindows for FakeStartWithWindows {
        fn is_enabled(&self) -> Result<bool, String> {
            Ok(*self.enabled.borrow())
        }

        fn set_enabled(&self, enabled: bool) -> Result<bool, String> {
            if let Some(message) = self.fails.borrow().clone() {
                return Err(message);
            }
            *self.enabled.borrow_mut() = enabled;
            Ok(enabled)
        }
    }

    impl SettingsStore {
        /// A store with no file and no engine, for tests of other pages.
        pub fn detached(saved: Settings) -> Self {
            Self {
                saved,
                path: None,
                engine: None,
                disk_total: |_| None,
                start_with_windows: Rc::new(FakeStartWithWindows::default()),
                screen: || None,
            }
        }
    }
}
