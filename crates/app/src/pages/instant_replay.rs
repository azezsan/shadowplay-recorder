//! The instant replay page: whether the last minutes of play are kept, how
//! many, whether only while a game is in front, the quick clip and its
//! length, whether instant replay starts fresh after a save, and whether
//! it is kept on disk or in memory (#82).
//!
//! Nothing here waits for a Save button: a switch or a length is one whole
//! choice, saved and handed to the engine as it is made. The keys that save
//! a clip are on the Hotkeys page.
//!
//! The module also holds the confirmation ([`Confirmation`]): the line the
//! window shows for a few seconds when a clip was saved, or was not.

use std::time::Duration;

use gpui_kit::component::label::Label;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, ElementId, Entity, Global, SharedString, Subscription, Window, div};
use recorder_core::engine::ClipNews;
use recorder_core::instant_replay::{LENGTHS, QUICK_LENGTHS};
use recorder_core::replay_disk::KeptIn;
use recorder_core::settings::Settings;

use crate::settings::SettingsStore;

/// The page's name in the sidebar.
pub const PAGE: &str = "Instant replay";

// Element ids.
pub const ON: &str = "instant-replay-on";
pub const ONLY_IN_A_GAME: &str = "instant-replay-only-in-a-game";
pub const QUICK: &str = "instant-replay-quick";
pub const FRESH_AFTER_SAVE: &str = "instant-replay-fresh-after-save";
/// Why the last change was not saved.
pub const ERROR: &str = "instant-replay-error";
/// The line that says a clip was saved, or why it was not. The window has
/// none while there is nothing to say.
pub const CONFIRMATION: &str = "clip-confirmation";

/// How long the confirmation stays.
pub const CONFIRMATION_STAYS: Duration = Duration::from_secs(5);

/// The element id of the choice to keep `seconds`.
pub fn length(seconds: u32) -> ElementId {
    ElementId::Name(format!("instant-replay-length-{seconds}").into())
}

/// The element id of the choice of a quick clip of `seconds`.
pub fn quick_length(seconds: u32) -> ElementId {
    ElementId::Name(format!("instant-replay-quick-length-{seconds}").into())
}

// On disk (#82).
/// The element id of the choice of where instant replay is kept.
pub fn kept_in(kept_in: KeptIn) -> ElementId {
    ElementId::Name(
        match kept_in {
            KeptIn::Disk => "instant-replay-kept-on-disk",
            KeptIn::Memory => "instant-replay-kept-in-memory",
        }
        .into(),
    )
}

/// A length in words: "30 s", "1.5 min", "5 min".
pub fn in_words(seconds: u32) -> String {
    match seconds {
        s if s < 60 => format!("{s} s"),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{:.1} min", f64::from(s) / 60.),
    }
}

/// What the confirmation says, and whether it is good news.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub text: SharedString,
    pub saved: bool,
}

/// The confirmation the window shows, whether or not a window is open.
#[derive(Clone)]
pub struct Confirmation(Entity<Shown>);

/// What is shown, and which showing it is: a line that was replaced is not
/// taken away by the timer of the one before it.
#[derive(Default)]
pub struct Shown {
    pub said: Option<Said>,
    turn: u64,
}

impl Global for Confirmation {}

impl Confirmation {
    /// The app's one confirmation, made on first use.
    pub fn of(cx: &mut App) -> Entity<Shown> {
        if let Some(confirmation) = cx.try_global::<Self>() {
            return confirmation.0.clone();
        }
        let shown = cx.new(|_| Shown::default());
        cx.set_global(Self(shown.clone()));
        shown
    }

    /// Shows what became of a save for [`CONFIRMATION_STAYS`].
    pub fn show(news: &ClipNews, cx: &mut App) {
        let said = Said {
            text: news.confirmation().into(),
            saved: matches!(news, ClipNews::Saved { .. } | ClipNews::Recovered { .. }),
        };
        Self::put(said, cx);
    }

    /// Look back (#89): shows a sentence about something that could not
    /// be done, in the same line and for as long.
    pub fn say(text: String, cx: &mut App) {
        let said = Said {
            text: text.into(),
            saved: false,
        };
        Self::put(said, cx);
    }

    fn put(said: Said, cx: &mut App) {
        let shown = Self::of(cx);
        let turn = shown.update(cx, |shown, cx| {
            shown.said = Some(said);
            shown.turn += 1;
            cx.notify();
            shown.turn
        });
        cx.spawn(async move |cx| {
            cx.background_executor().timer(CONFIRMATION_STAYS).await;
            cx.update(|cx| {
                shown.update(cx, |shown, cx| {
                    if shown.turn == turn {
                        shown.said = None;
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }
}

pub struct InstantReplayPage {
    store: Entity<SettingsStore>,
    /// Why the last change was not saved.
    error: Option<SharedString>,
    _settings_changed: Subscription,
}

impl InstantReplayPage {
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

impl Render for InstantReplayPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.store.read(cx).saved.instant_replay;
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| div().text_sm().text_color(muted).child(text);
        let title = |text: &'static str| div().text_sm().font_medium().child(text);

        let on = v_flex()
            .gap_1()
            .child(
                Switch::new(ON)
                    .label("Keep the last minutes of play")
                    .checked(chosen.on)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(|settings| settings.instant_replay.on = checked, cx);
                    })),
            )
            .child(note(
                "They are kept until the save key writes them as a clip in the game's folder.",
            ));

        let kept = v_flex().gap_2().child(title("Keep the last")).child(
            RadioGroup::horizontal("instant-replay-length")
                .gap_x_4()
                .gap_y_2()
                .disabled(!chosen.on)
                .selected_index(LENGTHS.iter().position(|&s| s == chosen.seconds))
                .children(
                    LENGTHS
                        .iter()
                        .map(|&seconds| Radio::new(length(seconds)).label(in_words(seconds))),
                )
                .on_change(cx.listener(|this, place: &usize, _, cx| {
                    let seconds = LENGTHS[*place];
                    this.change(|settings| settings.instant_replay.seconds = seconds, cx);
                })),
        );

        let only_in_a_game = v_flex()
            .gap_1()
            .child(
                Switch::new(ONLY_IN_A_GAME)
                    .label("Only while a game is in front")
                    .checked(chosen.only_in_a_game)
                    .disabled(!chosen.on)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(
                            |settings| settings.instant_replay.only_in_a_game = checked,
                            cx,
                        );
                    })),
            )
            .child(note(
                "Instant replay stops a little after the game leaves the front. Off, the desktop \
                 is kept too.",
            ));

        let quick = v_flex()
            .gap_2()
            .child(
                Switch::new(QUICK)
                    .label("Quick clip: a shorter save on its own key")
                    .checked(chosen.quick)
                    .disabled(!chosen.on)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(|settings| settings.instant_replay.quick = checked, cx);
                    })),
            )
            .when(chosen.quick, |section| {
                section.child(
                    RadioGroup::horizontal("instant-replay-quick-length")
                        .gap_x_4()
                        .gap_y_2()
                        .disabled(!chosen.on)
                        .selected_index(
                            QUICK_LENGTHS
                                .iter()
                                .position(|&s| s == chosen.quick_seconds),
                        )
                        .children(QUICK_LENGTHS.iter().map(|&seconds| {
                            Radio::new(quick_length(seconds)).label(in_words(seconds))
                        }))
                        .on_change(cx.listener(|this, place: &usize, _, cx| {
                            let seconds = QUICK_LENGTHS[*place];
                            this.change(
                                |settings| settings.instant_replay.quick_seconds = seconds,
                                cx,
                            );
                        })),
                )
            });

        let fresh = v_flex()
            .gap_1()
            .child(
                Switch::new(FRESH_AFTER_SAVE)
                    .label("Start fresh after each save")
                    .checked(chosen.fresh_after_save)
                    .disabled(!chosen.on)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(
                            |settings| settings.instant_replay.fresh_after_save = checked,
                            cx,
                        );
                    })),
            )
            .child(note("Two clips then never show the same moment."));

        // On disk (#82).
        let where_kept = v_flex()
            .gap_2()
            .child(title("Keep them"))
            .child(
                RadioGroup::horizontal("instant-replay-kept-in")
                    .gap_x_4()
                    .gap_y_2()
                    .disabled(!chosen.on)
                    .selected_index(KeptIn::ALL.iter().position(|&k| k == chosen.kept_in))
                    .children(
                        KeptIn::ALL
                            .iter()
                            .map(|&place| Radio::new(kept_in(place)).label(place.label())),
                    )
                    .on_change(cx.listener(|this, place: &usize, _, cx| {
                        let place = KeptIn::ALL[*place];
                        this.change(|settings| settings.instant_replay.kept_in = place, cx);
                    })),
            )
            .child(note(
                "On disk they take no memory from the game: one file outside the recordings \
                 folder, encrypted so that only your Windows account can read it, and removed \
                 when it is no longer used. A clip is recovered from it after a crash. If the \
                 file cannot be used they are kept in memory instead.",
            ));

        div()
            .id("instant-replay")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .gap_5()
                    .p_6()
                    .child(on)
                    .child(kept)
                    .child(only_in_a_game)
                    .child(quick)
                    .child(fresh)
                    .child(where_kept)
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
    use recorder_core::report::ReportSource;
    use recorder_core::settings::InstantReplay;

    use super::*;
    use crate::app::{self, AppEvent};
    use crate::engine::EngineRequest;
    use crate::library::LibraryFiles;
    use crate::pages::activity::Report;
    use crate::settings::testing::FakeStartWithWindows;

    /// The app's window over a settings file in a temporary folder.
    /// `events` stands in for the engine thread.
    struct Fixture {
        path: PathBuf,
        engine: Receiver<EngineRequest>,
        events: Sender<AppEvent>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        /// With the instant replay page forward.
        fn new(saved: Settings, cx: &mut TestAppContext) -> Self {
            let fixture = Self::on_the_first_page(saved, cx);
            app::tests::open_page(PAGE, cx);
            fixture
        }

        fn on_the_first_page(saved: Settings, cx: &mut TestAppContext) -> Self {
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
                screen: || None,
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
                let library = LibraryFiles::in_memory();
                app::start(
                    Status::idle(),
                    received,
                    None,
                    store,
                    library,
                    report,
                    false,
                    cx,
                );
            });
            cx.run_until_parked();
            Self {
                path,
                engine,
                events,
                _dir: dir,
            }
        }

        fn checked(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find(id).checked().unwrap()
            })
            .unwrap()
        }

        /// What the settings file says of instant replay.
        fn file(&self) -> InstantReplay {
            Settings::load(&self.path).instant_replay
        }

        /// What the engine thread was handed, oldest first.
        fn applied(&self) -> Vec<InstantReplay> {
            self.engine
                .try_iter()
                .filter_map(|request| match request {
                    EngineRequest::ApplySettings(settings) => Some(settings.instant_replay),
                    _ => None,
                })
                .collect()
        }

        fn clip(&self, news: ClipNews, cx: &mut TestAppContext) {
            app::tests::send(&self.events, AppEvent::Clip(news), cx);
        }
    }

    fn saved_clip() -> ClipNews {
        ClipNews::Saved {
            file: PathBuf::from("/videos/Hollow Mole/Hollow Mole 2026-12-10 21-04-09.mp4"),
        }
    }

    #[test]
    fn a_length_is_said_in_seconds_or_minutes() {
        let said: Vec<_> = [15, 60, 90, 300, 1200].map(in_words).into();

        assert_eq!(said, ["15 s", "1 min", "1.5 min", "5 min", "20 min"]);
    }

    #[gpui_kit::test]
    fn the_page_opens_on_the_defaults(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        assert!(f.checked(ON, cx));
        assert!(f.checked(length(300), cx), "five minutes are kept");
        assert!(!f.checked(length(60), cx));
        assert!(f.checked(ONLY_IN_A_GAME, cx));
        assert!(!f.checked(QUICK, cx));
        assert!(!f.checked(FRESH_AFTER_SAVE, cx));
        assert!(f.applied().is_empty(), "nothing is saved by looking");
    }

    #[gpui_kit::test]
    fn turning_instant_replay_off_is_saved_and_reaches_the_engine_at_once(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        app::tests::click(ON, cx);

        assert!(!f.checked(ON, cx));
        assert!(!f.file().on);
        assert_eq!(
            f.applied().iter().map(|r| r.on).collect::<Vec<_>>(),
            [false]
        );
    }

    #[gpui_kit::test]
    fn another_length_is_saved_and_reaches_the_engine_at_once(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        app::tests::click(length(60), cx);

        assert!(f.checked(length(60), cx));
        assert!(!f.checked(length(300), cx));
        assert_eq!(f.file().seconds, 60);
        assert_eq!(
            f.applied().iter().map(|r| r.seconds).collect::<Vec<_>>(),
            [60]
        );
    }

    #[gpui_kit::test]
    fn keeping_the_desktop_too_and_starting_fresh_are_saved(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        app::tests::click(ONLY_IN_A_GAME, cx);
        app::tests::click(FRESH_AFTER_SAVE, cx);

        assert!(!f.checked(ONLY_IN_A_GAME, cx));
        assert!(f.checked(FRESH_AFTER_SAVE, cx));
        let file = f.file();
        assert!(!file.only_in_a_game);
        assert!(file.fresh_after_save);
        assert_eq!(f.applied().len(), 2);
    }

    #[gpui_kit::test]
    fn the_quick_clip_shows_its_lengths_once_it_is_on(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        let has_lengths = |cx: &mut TestAppContext| {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(quick_length(30)).is_some()
            })
            .unwrap()
        };
        assert!(!has_lengths(cx));

        app::tests::click(QUICK, cx);

        assert!(has_lengths(cx));
        assert!(f.checked(quick_length(30), cx), "30 seconds to begin with");
        assert!(f.file().quick);

        app::tests::click(quick_length(10), cx);

        assert!(f.checked(quick_length(10), cx));
        assert_eq!(f.file().quick_seconds, 10);
        let applied = f.applied();
        assert_eq!(applied.last().unwrap().lengths().quick_seconds, Some(10));
    }

    #[gpui_kit::test]
    fn a_change_that_cannot_be_saved_stays_as_it_was_and_says_why(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        // The settings file's place is taken by a folder.
        std::fs::remove_file(&f.path).unwrap();
        std::fs::create_dir(&f.path).unwrap();

        app::tests::click(length(60), cx);

        assert!(f.checked(length(300), cx));
        assert!(app::tests::shown(ERROR, cx).starts_with("Could not save the settings"));
        assert!(f.applied().is_empty());
    }

    #[gpui_kit::test]
    fn a_saved_clip_is_confirmed_on_whatever_page_is_shown(cx: &mut TestAppContext) {
        let f = Fixture::on_the_first_page(Settings::default(), cx);
        assert_eq!(app::tests::try_shown(CONFIRMATION, cx), None);

        f.clip(saved_clip(), cx);

        assert_eq!(
            app::tests::shown(CONFIRMATION, cx),
            "Clip saved: Hollow Mole 2026-12-10 21-04-09"
        );

        app::tests::open_page(PAGE, cx);

        assert!(app::tests::try_shown(CONFIRMATION, cx).is_some());
    }

    #[gpui_kit::test]
    fn the_confirmation_goes_by_itself(cx: &mut TestAppContext) {
        let f = Fixture::on_the_first_page(Settings::default(), cx);
        f.clip(saved_clip(), cx);

        cx.executor().advance_clock(CONFIRMATION_STAYS / 2);
        cx.run_until_parked();
        assert!(app::tests::try_shown(CONFIRMATION, cx).is_some());

        cx.executor().advance_clock(CONFIRMATION_STAYS);
        cx.run_until_parked();
        assert_eq!(app::tests::try_shown(CONFIRMATION, cx), None);
    }

    #[gpui_kit::test]
    fn a_save_that_was_refused_says_why(cx: &mut TestAppContext) {
        let f = Fixture::on_the_first_page(Settings::default(), cx);

        f.clip(
            ClipNews::NotSaved {
                why: "Instant replay is waiting for a game.".into(),
            },
            cx,
        );

        assert_eq!(
            app::tests::shown(CONFIRMATION, cx),
            "No clip saved. Instant replay is waiting for a game."
        );
    }

    #[gpui_kit::test]
    fn a_newer_confirmation_stays_its_own_time(cx: &mut TestAppContext) {
        let f = Fixture::on_the_first_page(Settings::default(), cx);
        f.clip(saved_clip(), cx);
        cx.executor().advance_clock(CONFIRMATION_STAYS * 3 / 4);
        cx.run_until_parked();

        f.clip(
            ClipNews::NotSaved {
                why: "Still saving the previous clip.".into(),
            },
            cx,
        );
        // The first one's time is up; the second one's is not.
        cx.executor().advance_clock(CONFIRMATION_STAYS / 2);
        cx.run_until_parked();

        assert_eq!(
            app::tests::shown(CONFIRMATION, cx),
            "No clip saved. Still saving the previous clip."
        );
    }

    #[gpui_kit::test]
    fn a_clip_saved_while_the_window_is_closed_needs_no_window(cx: &mut TestAppContext) {
        let f = Fixture::on_the_first_page(Settings::default(), cx);
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        f.clip(saved_clip(), cx);

        assert!(cx.windows().is_empty(), "a clip does not open the window");
    }

    // On disk (#82).

    #[gpui_kit::test]
    fn instant_replay_is_kept_on_disk_until_memory_is_chosen(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        assert!(f.checked(kept_in(KeptIn::Disk), cx));
        assert!(!f.checked(kept_in(KeptIn::Memory), cx));

        app::tests::click(kept_in(KeptIn::Memory), cx);

        assert!(f.checked(kept_in(KeptIn::Memory), cx));
        assert_eq!(f.file().kept_in, KeptIn::Memory);
        assert_eq!(
            f.applied().iter().map(|r| r.kept_in).collect::<Vec<_>>(),
            [KeptIn::Memory]
        );
    }

    #[gpui_kit::test]
    fn a_recovered_clip_is_confirmed_by_its_name(cx: &mut TestAppContext) {
        let f = Fixture::on_the_first_page(Settings::default(), cx);

        f.clip(
            ClipNews::Recovered {
                file: PathBuf::from("/videos/Hollow Mole/Hollow Mole 2026-12-10 21-04-09.mp4"),
            },
            cx,
        );

        assert_eq!(
            app::tests::shown(CONFIRMATION, cx),
            "Clip recovered: Hollow Mole 2026-12-10 21-04-09"
        );
    }
}
