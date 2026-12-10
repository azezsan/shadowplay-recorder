//! The capture page: what a recording is a picture of. Either the full
//! screen, which is the game in front or the main screen, or up to five
//! chosen apps, picked from those that are open.
//!
//! A change is saved the moment it is made, through the [`SettingsStore`],
//! so the recorder takes it up at once. The page also shows the capture
//! notice: why the screen is recorded when apps were chosen.
//!
//! The apps that are open come from an [`OpenApps`] global, which `main`
//! installs. With none installed no app is offered.

use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, SharedString, Subscription, Window, div};
use recorder_core::platform::{self, OpenWindow};
use recorder_core::recorder_process::protocol::MOST_APPS;
use recorder_core::settings::{CaptureMode, Draft};

use crate::settings::{SaveError, SettingsStore};

/// Shown on the page's tab.
pub const PAGE: &str = "Capture";

// Element ids. A row's button and label have the row's place as well.
pub const FULL_SCREEN: &str = "capture-full-screen";
pub const APPS: &str = "capture-apps";
pub const CHOSEN_APP: &str = "chosen-app";
pub const REMOVE_APP: &str = "remove-app";
pub const OPEN_APP: &str = "open-app";
pub const ADD_APP: &str = "add-app";
pub const REFRESH: &str = "refresh-open-apps";
/// The element id of the line under the chosen apps.
pub const CHOSEN_HINT: &str = "chosen-apps-hint";
/// The element id of the capture notice.
pub const NOTICE: &str = "capture-notice";
/// The element id of the line that says a change could not be saved.
pub const MESSAGE: &str = "capture-message";

pub const NO_APP_CHOSEN: &str = "No app is chosen, so the full screen is recorded.";
pub const ALL_CHOSEN: &str = "Five apps are chosen. Remove one to add another.";
pub const NO_APP_OPEN: &str = "No other app is open.";

/// Lists the windows that are open, front one first.
#[derive(Clone)]
pub struct OpenApps(Rc<dyn Fn() -> Vec<OpenWindow>>);

impl Global for OpenApps {}

impl OpenApps {
    pub fn new(list: impl Fn() -> Vec<OpenWindow> + 'static) -> Self {
        Self(Rc::new(list))
    }
}

/// The capture notice: why the screen is recorded in place of the chosen
/// apps, while it is. The engine thread sends it.
#[derive(Default)]
pub struct CaptureNotice(pub Option<String>);

impl Global for CaptureNotice {}

/// Installs the real list of open apps.
pub fn install(cx: &mut App) {
    cx.set_global(OpenApps::new(platform::open_windows));
}

/// An app that is open and can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenApp {
    exe: String,
    /// The title of its window nearest the front.
    title: String,
}

/// The apps among `windows` that are not chosen yet, each once.
fn open_apps(windows: &[OpenWindow], chosen: &[String]) -> Vec<OpenApp> {
    let mut apps: Vec<OpenApp> = Vec::new();
    for window in windows {
        let known = |exe: &String| exe.eq_ignore_ascii_case(&window.exe);
        if !chosen.iter().any(known) && !apps.iter().any(|app| known(&app.exe)) {
            apps.push(OpenApp {
                exe: window.exe.clone(),
                title: window.title.clone(),
            });
        }
    }
    apps
}

pub struct CapturePage {
    store: Entity<SettingsStore>,
    /// The windows that were open when the page last looked.
    windows: Vec<OpenWindow>,
    /// Why the last change was not saved.
    message: Option<SharedString>,
    _changes: [Subscription; 2],
}

impl CapturePage {
    pub fn new(store: Entity<SettingsStore>, cx: &mut Context<Self>) -> Self {
        let _changes = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe_global::<CaptureNotice>(|_, cx| cx.notify()),
        ];
        let mut page = Self {
            store,
            windows: Vec::new(),
            message: None,
            _changes,
        };
        page.look(cx);
        page
    }

    /// Lists the open windows afresh.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.windows = match cx.try_global::<OpenApps>() {
            Some(open) => (open.0)(),
            None => Vec::new(),
        };
        cx.notify();
    }

    /// Makes one change to the saved settings and saves them.
    fn change(&mut self, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        let mut draft = Draft::of(&self.store.read(cx).saved);
        change(&mut draft);
        let saved = self.store.update(cx, |store, cx| store.save(&draft, cx));
        self.message = match saved {
            Ok(()) => None,
            Err(SaveError::Refused(refusals)) => refusals
                .into_iter()
                .next()
                .map(|refusal| refusal.message.into()),
            Err(SaveError::Failed(message)) => Some(message.into()),
        };
        cx.notify();
    }

    fn set_mode(&mut self, mode: CaptureMode, cx: &mut Context<Self>) {
        if mode == CaptureMode::Apps {
            self.look(cx);
        }
        self.change(|draft| draft.capture_mode = mode, cx);
    }

    fn add(&mut self, exe: String, cx: &mut Context<Self>) {
        if self.store.read(cx).saved.chosen_apps.len() >= MOST_APPS {
            return;
        }
        self.change(|draft| draft.chosen_apps.push(exe), cx);
    }

    fn remove(&mut self, exe: &str, cx: &mut Context<Self>) {
        self.change(|draft| draft.chosen_apps.retain(|app| app != exe), cx);
    }
}

/// A title above a group of controls.
fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div().text_sm().font_medium().child(text.into())
}

impl Render for CapturePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = &self.store.read(cx).saved;
        let apps_mode = saved.capture_mode == CaptureMode::Apps;
        let chosen = saved.chosen_apps.clone();
        let full = chosen.len() >= MOST_APPS;
        let open = open_apps(&self.windows, &chosen);
        let notice = cx
            .try_global::<CaptureNotice>()
            .and_then(|notice| notice.0.clone())
            .filter(|_| apps_mode);
        let muted = cx.theme().muted_foreground;

        let mode = v_flex()
            .gap_3()
            .child(title("What is recorded"))
            .child(
                RadioGroup::vertical("capture-mode")
                    .selected_index(Some(usize::from(apps_mode)))
                    .child(Radio::new(FULL_SCREEN).label("Full screen"))
                    .child(Radio::new(APPS).label("Apps"))
                    .on_change(cx.listener(|page, mode: &usize, _, cx| {
                        let mode = match mode {
                            0 => CaptureMode::FullScreen,
                            _ => CaptureMode::Apps,
                        };
                        page.set_mode(mode, cx);
                    })),
            )
            .child(div().text_sm().text_color(muted).child(match apps_mode {
                false => "The game in front, or the whole main screen.",
                true => {
                    "The chosen app in front, or else the last one recorded. \
                     For a windowed program that is not a game."
                }
            }));

        let chosen_hint = match (chosen.is_empty(), full) {
            (true, _) => Some(NO_APP_CHOSEN),
            (false, true) => Some(ALL_CHOSEN),
            (false, false) => None,
        };
        let chosen_apps = v_flex()
            .gap_2()
            .child(title(format!(
                "Chosen apps ({} of {MOST_APPS})",
                chosen.len()
            )))
            .children(chosen.into_iter().enumerate().map(|(place, exe)| {
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(Label::new(exe.clone()).id((CHOSEN_APP, place)).text_sm()),
                    )
                    .child(
                        Button::new((REMOVE_APP, place))
                            .label("Remove")
                            .outline()
                            .on_click(cx.listener(move |page, _, _, cx| page.remove(&exe, cx))),
                    )
            }))
            .children(chosen_hint.map(|hint| {
                Label::new(hint)
                    .id(CHOSEN_HINT)
                    .text_sm()
                    .text_color(muted)
            }));

        let open_apps = v_flex()
            .gap_2()
            .child(
                h_flex().gap_3().child(title("Open apps")).child(
                    Button::new(REFRESH)
                        .label("Refresh")
                        .outline()
                        .on_click(cx.listener(|page, _, _, cx| page.look(cx))),
                ),
            )
            .when(open.is_empty(), |section| {
                section.child(div().text_sm().text_color(muted).child(NO_APP_OPEN))
            })
            .children(open.into_iter().enumerate().map(|(place, app)| {
                let exe = app.exe.clone();
                h_flex()
                    .gap_3()
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            Label::new(format!("{} · {}", app.exe, app.title))
                                .id((OPEN_APP, place))
                                .text_sm(),
                        ),
                    )
                    .child(
                        Button::new((ADD_APP, place))
                            .label("Add")
                            .outline()
                            .disabled(full)
                            .on_click(
                                cx.listener(move |page, _, _, cx| page.add(exe.clone(), cx)),
                            ),
                    )
            }));

        div()
            .id("capture-fields")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .gap_5()
                    .p_6()
                    .child(mode)
                    .children(notice.map(|notice| {
                        Label::new(notice)
                            .id(NOTICE)
                            .text_sm()
                            .text_color(cx.theme().danger)
                    }))
                    .when(apps_mode, |page| page.child(chosen_apps).child(open_apps))
                    .children(self.message.clone().map(|message| {
                        Label::new(message)
                            .id(MESSAGE)
                            .text_sm()
                            .text_color(cx.theme().danger)
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ElementId, TestAppContext, WindowOptions};
    use recorder_core::settings::Settings;

    use super::*;
    use crate::engine::EngineRequest;

    fn window(id: u64, exe: &str, title: &str) -> OpenWindow {
        OpenWindow {
            id,
            pid: 100 + id as u32,
            exe: exe.into(),
            title: title.into(),
            class: "Window".into(),
            minimised: false,
            in_front: id == 1,
        }
    }

    /// The page alone in a window, over a settings file and a list of open
    /// windows the test may change.
    struct Fixture {
        path: PathBuf,
        engine: Receiver<EngineRequest>,
        open: Rc<RefCell<Vec<OpenWindow>>>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        /// Notepad, the editor with two windows, and the browser are open.
        fn new(saved: Settings, cx: &mut TestAppContext) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            saved.save(&path).unwrap();
            let (requests, engine) = mpsc::channel();
            let open = Rc::new(RefCell::new(vec![
                window(1, "notepad.exe", "Notes"),
                window(2, "Code.exe", "main.rs"),
                window(3, "Code.exe", "lib.rs"),
                window(4, "firefox.exe", "A page"),
            ]));
            let store = SettingsStore {
                path: Some(path.clone()),
                engine: Some(requests),
                ..SettingsStore::detached(saved)
            };
            let listed = open.clone();
            cx.update(|cx| {
                gpui_kit::init(cx);
                cx.set_global(OpenApps::new(move || listed.borrow().clone()));
                let store = cx.new(|_| store);
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                    cx.new(|cx| CapturePage::new(store, cx))
                })
                .detach();
            });
            cx.run_until_parked();
            Self {
                path,
                engine,
                open,
                _dir: dir,
            }
        }

        fn in_apps_mode(apps: &[&str], cx: &mut TestAppContext) -> Self {
            Self::new(
                Settings {
                    capture_mode: CaptureMode::Apps,
                    chosen_apps: apps.iter().map(|app| app.to_string()).collect(),
                    ..Settings::default()
                },
                cx,
            )
        }

        fn click(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }

        /// The text of the element `id`, or `None` when it is not shown.
        fn shown(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> Option<String> {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id)?.value().map(str::to_string)
            })
            .unwrap()
        }

        /// The text of every row with the id `rows`, top one first.
        fn rows(&self, rows: &'static str, cx: &mut TestAppContext) -> Vec<String> {
            (0..)
                .map_while(|place: usize| self.shown((rows, place), cx))
                .collect()
        }

        fn checked(&self, id: &'static str, cx: &mut TestAppContext) -> bool {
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
                    _ => None,
                })
                .collect()
        }
    }

    #[gpui_kit::test]
    fn the_page_offers_full_screen_or_apps(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        assert!(f.checked(FULL_SCREEN, cx));
        assert!(!f.checked(APPS, cx));
        // Apps are only offered once apps are what is recorded.
        assert_eq!(f.rows(OPEN_APP, cx), [] as [String; 0]);

        f.click(APPS, cx);

        assert!(f.checked(APPS, cx));
        assert_eq!(f.file().capture_mode, CaptureMode::Apps);
        // The recorder is told at once.
        assert_eq!(
            f.applied().last().map(|settings| settings.capture_mode),
            Some(CaptureMode::Apps)
        );

        f.click(FULL_SCREEN, cx);

        assert!(f.checked(FULL_SCREEN, cx));
        assert_eq!(f.file().capture_mode, CaptureMode::FullScreen);
    }

    #[gpui_kit::test]
    fn the_apps_that_are_open_are_offered_each_once(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&[], cx);

        // The editor has two windows; the one nearer the front names it.
        assert_eq!(
            f.rows(OPEN_APP, cx),
            [
                "notepad.exe · Notes",
                "Code.exe · main.rs",
                "firefox.exe · A page"
            ]
        );
    }

    #[gpui_kit::test]
    fn an_open_app_is_chosen_with_its_button(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&[], cx);

        f.click((ADD_APP, 1usize), cx);

        assert_eq!(f.file().chosen_apps, ["Code.exe"]);
        assert_eq!(f.applied().last().unwrap().apps_to_record(), ["Code.exe"]);
        assert_eq!(f.rows(CHOSEN_APP, cx), ["Code.exe"]);
        // A chosen app is not offered again.
        assert_eq!(
            f.rows(OPEN_APP, cx),
            ["notepad.exe · Notes", "firefox.exe · A page"]
        );
    }

    #[gpui_kit::test]
    fn a_chosen_app_is_removed_with_its_button(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&["notepad.exe", "paint.exe"], cx);
        assert_eq!(f.rows(CHOSEN_APP, cx), ["notepad.exe", "paint.exe"]);

        f.click((REMOVE_APP, 0usize), cx);

        assert_eq!(f.file().chosen_apps, ["paint.exe"]);
        assert_eq!(f.rows(CHOSEN_APP, cx), ["paint.exe"]);
        // It is open, so it is offered again.
        assert_eq!(f.rows(OPEN_APP, cx)[0], "notepad.exe · Notes");
    }

    #[gpui_kit::test]
    fn no_more_than_five_apps_can_be_chosen(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&["a.exe", "b.exe", "c.exe", "d.exe"], cx);
        assert_eq!(f.shown(CHOSEN_HINT, cx), None);

        f.click((ADD_APP, 0usize), cx);
        assert_eq!(f.file().chosen_apps.len(), 5);
        assert_eq!(f.shown(CHOSEN_HINT, cx).as_deref(), Some(ALL_CHOSEN));

        // The others are still listed, and their buttons do nothing.
        f.click((ADD_APP, 0usize), cx);

        assert_eq!(
            f.file().chosen_apps,
            ["a.exe", "b.exe", "c.exe", "d.exe", "notepad.exe"]
        );
    }

    #[gpui_kit::test]
    fn with_no_app_chosen_the_page_says_the_full_screen_is_recorded(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&["notepad.exe"], cx);
        assert_eq!(f.shown(CHOSEN_HINT, cx), None);

        f.click((REMOVE_APP, 0usize), cx);

        assert_eq!(f.shown(CHOSEN_HINT, cx).as_deref(), Some(NO_APP_CHOSEN));
        assert_eq!(
            f.applied().last().unwrap().apps_to_record(),
            [] as [String; 0]
        );
    }

    #[gpui_kit::test]
    fn the_chosen_apps_are_kept_while_the_full_screen_is_recorded(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&["notepad.exe"], cx);

        f.click(FULL_SCREEN, cx);

        assert_eq!(f.file().chosen_apps, ["notepad.exe"]);
        assert_eq!(
            f.applied().last().unwrap().apps_to_record(),
            [] as [String; 0]
        );
        assert_eq!(f.rows(CHOSEN_APP, cx), [] as [String; 0]);
    }

    #[gpui_kit::test]
    fn refresh_lists_the_apps_open_now(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&[], cx);
        f.open.borrow_mut().retain(|window| window.exe == "notepad.exe");
        f.open.borrow_mut().push(window(9, "mspaint.exe", "Untitled"));
        assert_eq!(f.rows(OPEN_APP, cx).len(), 3);

        f.click(REFRESH, cx);

        assert_eq!(
            f.rows(OPEN_APP, cx),
            ["notepad.exe · Notes", "mspaint.exe · Untitled"]
        );
    }

    #[gpui_kit::test]
    fn the_capture_notice_says_why_the_screen_is_recorded(cx: &mut TestAppContext) {
        let f = Fixture::in_apps_mode(&["notepad.exe"], cx);
        assert_eq!(f.shown(NOTICE, cx), None);
        let why = "The screen is recorded instead of the chosen apps: the chosen app gave no \
                   picture for two seconds (notepad.exe).";

        cx.update(|cx| cx.set_global(CaptureNotice(Some(why.into()))));
        cx.run_until_parked();
        assert_eq!(f.shown(NOTICE, cx).as_deref(), Some(why));

        cx.update(|cx| cx.set_global(CaptureNotice(None)));
        cx.run_until_parked();
        assert_eq!(f.shown(NOTICE, cx), None);
    }

    #[gpui_kit::test]
    fn a_change_that_cannot_be_saved_says_so(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        // The settings file's place is taken by a folder.
        std::fs::remove_file(&f.path).unwrap();
        std::fs::create_dir(&f.path).unwrap();

        f.click(APPS, cx);

        assert!(
            f.shown(MESSAGE, cx)
                .unwrap()
                .starts_with("Could not save the settings")
        );
        assert!(f.checked(FULL_SCREEN, cx));
    }
}
