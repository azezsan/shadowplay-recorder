//! The games page: whether games without a detector are recorded at all,
//! and the games seen so far, each with its switch for automatic recording.
//!
//! Nothing here waits for a Save button. A game is listed by the engine the
//! first time it is followed, so the list changes by itself, and a switch
//! is one whole choice: it is saved and reaches the engine as it is
//! flipped.

use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, SharedString, Subscription, Window, div};
use recorder_core::settings::Settings;

use crate::settings::SettingsStore;

/// Shown on the page's tab.
pub const PAGE: &str = "Games";

// Element ids.
pub const RECORD_PLAY_SESSIONS: &str = "record-play-sessions";
/// Shown while no game has been seen.
pub const NO_GAMES: &str = "no-games";
/// Why the last flip was not saved.
pub const ERROR: &str = "games-error";

pub const NO_GAMES_YET: &str = "No game has been seen yet. A game is listed here the first time \
                                it runs.";

/// The element id of the switch of the game with this process.
pub fn game_switch(process: &str) -> ElementId {
    ElementId::Name(format!("record-game-{}", process.to_lowercase()).into())
}

pub struct GamesPage {
    store: Entity<SettingsStore>,
    /// Why the last flip was not saved.
    error: Option<SharedString>,
    _settings_changed: Subscription,
}

impl GamesPage {
    pub fn new(store: Entity<SettingsStore>, cx: &mut Context<Self>) -> Self {
        let _settings_changed = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            error: None,
            _settings_changed,
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let changed = self.store.update(cx, |store, cx| store.change(change, cx));
        self.error = changed.err().map(SharedString::from);
        cx.notify();
    }
}

impl Render for GamesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = self.store.read(cx).saved.clone();
        let muted = cx.theme().muted_foreground;

        let play_sessions = v_flex()
            .gap_1()
            .child(
                Switch::new(RECORD_PLAY_SESSIONS)
                    .label("Record games that have no match detection")
                    .checked(saved.record_play_sessions)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(|settings| settings.record_play_sessions = checked, cx);
                    })),
            )
            .child(div().text_sm().text_color(muted).child(
                "Such a game gets one recording per play session, from the moment it is in \
                 front until it closes. Off, only matches are recorded.",
            ));

        let games = v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child("Record automatically"))
            .when(saved.games.is_empty(), |list| {
                list.child(
                    Label::new(NO_GAMES_YET)
                        .id(NO_GAMES)
                        .text_sm()
                        .text_color(muted),
                )
            })
            .children(saved.games.iter().map(|game| {
                let process = game.process.clone();
                Switch::new(game_switch(&game.process))
                    .label(game.name.clone())
                    .checked(game.record)
                    .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(
                            |settings| {
                                for game in &mut settings.games {
                                    if game.process == process {
                                        game.record = checked;
                                    }
                                }
                            },
                            cx,
                        );
                    }))
            }));

        div().id("games").size_full().overflow_y_scroll().child(
            v_flex()
                .gap_5()
                .p_6()
                .child(play_sessions)
                .child(games)
                .children(self.error.clone().map(|message| {
                    Label::new(message)
                        .id(ERROR)
                        .text_sm()
                        .text_color(cx.theme().danger)
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::mpsc::{self, Receiver};

    use async_channel::Sender;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use recorder_core::engine::Status;
    use recorder_core::game::{DEADLOCK, GameIdentity};
    use recorder_core::report::ReportSource;

    use super::*;
    use crate::app::{self, AppEvent};
    use crate::engine::EngineRequest;
    use crate::pages::activity::Report;
    use crate::settings::testing::FakeStartWithWindows;
    use crate::window::PAGES;

    /// The games page in the app's window, over a settings file in a
    /// temporary folder. `events` stands in for the engine thread.
    struct Fixture {
        path: PathBuf,
        engine: Receiver<EngineRequest>,
        events: Sender<AppEvent>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new(saved: Settings, cx: &mut TestAppContext) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            saved.save(&path).unwrap();
            let (requests, engine) = mpsc::channel();
            let (events, received) = async_channel::unbounded();
            let store = SettingsStore {
                saved,
                path: Some(path.clone()),
                engine: Some(requests),
                disk_total: |_| None,
                start_with_windows: Rc::new(FakeStartWithWindows::default()),
            };
            cx.update(|cx| {
                gpui_kit::init(cx);
                let source = ReportSource {
                    log_folder: dir.path().join("logs"),
                    settings_file: path.clone(),
                    app_version: "1.2.3".into(),
                    system_version: "a test".into(),
                    profile_folder: None,
                };
                let report = Report::new(source, None);
                app::start(Status::idle(), received, None, store, report, false, cx);
            });
            cx.run_until_parked();
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let mut tabs = window.within(PAGES);
                let tab = tabs.find_by_label(PAGE);
                let id = tab.path().last().unwrap().clone();
                tabs.click(id, cx);
            })
            .unwrap();
            cx.run_until_parked();
            Self {
                path,
                engine,
                events,
                _dir: dir,
            }
        }

        /// The engine follows `game` for the first time.
        fn see(&self, game: &GameIdentity, cx: &mut TestAppContext) {
            app::tests::send(&self.events, AppEvent::GamesSeen(vec![game.clone()]), cx);
        }

        fn checked(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find(id).checked().unwrap()
            })
            .unwrap()
        }

        fn file(&self) -> Settings {
            Settings::load(&self.path)
        }

        /// The settings the engine thread was handed, oldest first.
        fn applied(&self) -> Vec<Settings> {
            self.engine
                .try_iter()
                .filter_map(|request| match request {
                    EngineRequest::ApplySettings(settings) => Some(settings),
                    EngineRequest::Quit | EngineRequest::TestRecording(_) => None,
                })
                .collect()
        }
    }

    fn mole() -> GameIdentity {
        GameIdentity {
            name: "Hollow Mole".into(),
            process: "mole.exe".into(),
            steam_app_id: None,
        }
    }

    #[gpui_kit::test]
    fn before_any_game_was_seen_the_page_says_so(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        assert_eq!(app::tests::shown(NO_GAMES, cx), NO_GAMES_YET);
        assert!(f.checked(RECORD_PLAY_SESSIONS, cx), "on by default");
    }

    #[gpui_kit::test]
    fn a_game_the_engine_sees_is_listed_switched_on_and_kept(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        f.see(&mole(), cx);
        f.see(&DEADLOCK, cx);

        assert_eq!(app::tests::try_shown(NO_GAMES, cx), None);
        assert!(f.checked(game_switch("mole.exe"), cx));
        assert!(f.checked(game_switch("deadlock.exe"), cx));
        let names: Vec<_> = f.file().games.into_iter().map(|game| game.name).collect();
        assert_eq!(names, ["Hollow Mole", "Deadlock"]);
        assert_eq!(f.applied().len(), 2, "the engine learns it is listed");
    }

    #[gpui_kit::test]
    fn a_game_seen_again_keeps_its_switch(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        f.see(&mole(), cx);
        app::tests::click(game_switch("mole.exe"), cx);

        f.see(&mole(), cx);

        assert!(!f.checked(game_switch("mole.exe"), cx));
        assert_eq!(f.file().games.len(), 1);
    }

    #[gpui_kit::test]
    fn switching_a_game_off_is_saved_and_reaches_the_engine_at_once(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        f.see(&mole(), cx);
        f.see(&DEADLOCK, cx);
        f.applied();

        app::tests::click(game_switch("mole.exe"), cx);

        assert!(!f.checked(game_switch("mole.exe"), cx));
        assert!(!f.file().records("mole.exe"));
        assert!(f.file().records("deadlock.exe"));
        let applied = f.applied();
        assert_eq!(applied.len(), 1);
        assert!(!applied[0].records("mole.exe"));

        app::tests::click(game_switch("mole.exe"), cx);
        assert!(f.file().records("mole.exe"));
    }

    #[gpui_kit::test]
    fn turning_play_sessions_off_is_saved_and_reaches_the_engine_at_once(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        app::tests::click(RECORD_PLAY_SESSIONS, cx);

        assert!(!f.checked(RECORD_PLAY_SESSIONS, cx));
        assert!(!f.file().record_play_sessions);
        assert_eq!(
            f.applied()
                .iter()
                .map(|s| s.record_play_sessions)
                .collect::<Vec<_>>(),
            [false]
        );
    }

    #[gpui_kit::test]
    fn a_switch_that_cannot_be_saved_stays_as_it_was_and_says_why(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        // The settings file's place is taken by a folder.
        std::fs::remove_file(&f.path).unwrap();
        std::fs::create_dir(&f.path).unwrap();

        app::tests::click(RECORD_PLAY_SESSIONS, cx);

        assert!(f.checked(RECORD_PLAY_SESSIONS, cx));
        assert!(app::tests::shown(ERROR, cx).starts_with("Could not save the settings"));
        assert!(f.applied().is_empty());
    }
}
