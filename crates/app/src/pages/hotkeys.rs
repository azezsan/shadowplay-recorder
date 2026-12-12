//! The Hotkeys page: every action with its key. Clicking a key's box and
//! pressing a key gives the action that key, saved at once; the core checks
//! it first and the page shows why a key was refused
//! (`recorder_core::hotkeys`). Escape leaves a box without changing its key.
//!
//! Each action also has a box for a controller combination. Clicking it and
//! pressing the buttons together on a controller, then letting go, gives
//! the action that combination. The hotkeys thread takes the buttons down
//! and sends them as [`PressedButtons`]. A single button is taken with a
//! warning (`recorder_core::controller`).
//!
//! While a box has focus the hotkeys are not heard, so pressing a key that
//! is already a hotkey sets it and does not do its action. The page tells
//! the hotkeys thread through [`HotkeyListener`].

use std::sync::mpsc::Sender;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, KeyDownEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, NavigationDirection, SharedString, Subscription, Window, div,
};
use recorder_core::controller::Combination;
use recorder_core::hotkeys::{Action, Code, Control, Key};

use crate::hotkeys::HotkeyListener;
use crate::settings::{SaveError, SettingsStore};

/// The page's name on its tab.
pub const PAGE: &str = "Hotkeys";
/// Shown in the box of an action without a key.
pub const NO_KEY: &str = "None";
/// Shown in a box while it waits for a key.
pub const WAITING: &str = "Press a key…";
const NOT_A_HOTKEY: &str = "That key cannot be a hotkey.";

/// The element id of an action's box, which is clicked to change its key.
pub fn box_id(action: Action) -> SharedString {
    format!("hotkey-{}-box", action.id()).into()
}

/// The element id of the text in an action's box: its key.
pub fn key_id(action: Action) -> SharedString {
    format!("hotkey-{}", action.id()).into()
}

/// The element id of the button that leaves an action without a key.
pub fn clear_id(action: Action) -> SharedString {
    format!("hotkey-{}-clear", action.id()).into()
}

/// The element id of why an action's last key was refused. Absent when it
/// was not.
pub fn refusal_id(action: Action) -> SharedString {
    format!("hotkey-{}-refusal", action.id()).into()
}

// Controller buttons (#87).
/// Shown in a controller box while it waits for buttons.
pub const WAITING_FOR_BUTTONS: &str = "Press the buttons…";

/// The element id of an action's controller box, which is clicked to change
/// its controller combination.
pub fn buttons_box_id(action: Action) -> SharedString {
    format!("controller-{}-box", action.id()).into()
}

/// The element id of the text in an action's controller box: its
/// combination.
pub fn buttons_id(action: Action) -> SharedString {
    format!("controller-{}", action.id()).into()
}

/// The element id of the button that leaves an action without a controller
/// combination.
pub fn buttons_clear_id(action: Action) -> SharedString {
    format!("controller-{}-clear", action.id()).into()
}

/// The element id of why an action's last combination was refused. Absent
/// when it was not.
pub fn buttons_refusal_id(action: Action) -> SharedString {
    format!("controller-{}-refusal", action.id()).into()
}

/// The element id of what is said against an action's combination. Absent
/// when nothing is.
pub fn buttons_warning_id(action: Action) -> SharedString {
    format!("controller-{}-warning", action.id()).into()
}

/// The combination last pressed on a controller while the hotkeys were not
/// heard. Set when the hotkeys thread reports one; the page gives it to
/// the action whose controller box waits.
pub struct PressedButtons(pub Option<Combination>);

impl gpui_kit::Global for PressedButtons {}

pub struct HotkeysPage {
    store: Entity<SettingsStore>,
    /// One box an action, each with the focus that makes it wait for a key.
    boxes: Vec<(Action, FocusHandle)>,
    /// Why the last key pressed was not taken, and for which action.
    refused: Option<(Action, SharedString)>,
    /// One controller box an action, as `boxes`.
    button_boxes: Vec<(Action, FocusHandle)>,
    /// Why the last combination pressed was not taken, and for which
    /// action.
    buttons_refused: Option<(Action, SharedString)>,
    /// Whatever hears the hotkeys.
    listener: Option<Sender<Control>>,
    _subscriptions: Vec<Subscription>,
}

impl HotkeysPage {
    pub fn new(store: Entity<SettingsStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let boxes: Vec<_> = Action::ALL
            .into_iter()
            .map(|action| (action, cx.focus_handle()))
            .collect();
        let mut subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        for (_, focus) in &boxes {
            subscriptions.push(cx.on_focus(focus, window, |page, window, cx| {
                page.refused = None;
                page.focus_changed(window, cx);
            }));
            subscriptions.push(cx.on_blur(focus, window, Self::focus_changed));
        }
        let button_boxes: Vec<_> = Action::ALL
            .into_iter()
            .map(|action| (action, cx.focus_handle()))
            .collect();
        for (_, focus) in &button_boxes {
            subscriptions.push(cx.on_focus(focus, window, |page, window, cx| {
                page.buttons_refused = None;
                page.focus_changed(window, cx);
            }));
            subscriptions.push(cx.on_blur(focus, window, Self::focus_changed));
        }
        subscriptions.push(
            cx.observe_global_in::<PressedButtons>(window, |page, window, cx| {
                let pressed = cx.try_global::<PressedButtons>().and_then(|p| p.0);
                if let (Some(action), Some(pressed)) = (page.waiting_for_buttons(window), pressed) {
                    page.give_buttons(action, Some(pressed), window, cx);
                }
            }),
        );
        // A box must not keep the hotkeys off while the player is in a game.
        subscriptions.push(cx.observe_window_activation(window, |page, window, cx| {
            if !window.is_window_active() && page.any_waiting(window) {
                window.blur(cx);
            }
        }));
        Self {
            store,
            boxes,
            refused: None,
            button_boxes,
            buttons_refused: None,
            listener: cx.try_global::<HotkeyListener>().map(|l| l.0.clone()),
            _subscriptions: subscriptions,
        }
    }

    fn tell(&self, control: Control) {
        if let Some(listener) = &self.listener {
            let _ = listener.send(control);
        }
    }

    /// The action whose box waits for a key.
    fn waiting(&self, window: &Window) -> Option<Action> {
        let waiting = self
            .boxes
            .iter()
            .find(|(_, focus)| focus.is_focused(window));
        waiting.map(|(action, _)| *action)
    }

    /// The action whose controller box waits for buttons.
    fn waiting_for_buttons(&self, window: &Window) -> Option<Action> {
        let waiting = self
            .button_boxes
            .iter()
            .find(|(_, focus)| focus.is_focused(window));
        waiting.map(|(action, _)| *action)
    }

    fn any_waiting(&self, window: &Window) -> bool {
        self.waiting(window).is_some() || self.waiting_for_buttons(window).is_some()
    }

    /// The hotkeys are heard exactly while no box has focus.
    fn focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tell(Control::Suspend(self.any_waiting(window)));
        cx.notify();
    }

    /// Gives `action` the controller combination, or none, if the core
    /// takes it, and saves.
    fn give_buttons(
        &mut self,
        action: Action,
        combination: Option<Combination>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut combinations = self.store.read(cx).saved.controller_buttons.clone();
        let saved = match combinations.set(action, combination) {
            Ok(()) => self.store.update(cx, |store, cx| {
                store.save_controller_buttons(combinations.clone(), cx)
            }),
            Err(refusal) => Err(SaveError::Failed(refusal.message())),
        };
        match saved {
            Ok(()) => {
                self.buttons_refused = None;
                self.tell(Control::BindButtons(combinations));
                if self.waiting_for_buttons(window).is_some() {
                    window.blur(cx);
                }
            }
            Err(SaveError::Failed(message)) => {
                self.buttons_refused = Some((action, message.into()));
            }
            // The settings page's fields are not part of this save.
            Err(SaveError::Refused(_)) => {}
        }
        cx.notify();
    }

    /// The line under an action's key: its controller box, and what is said
    /// about its combination.
    fn buttons_row(
        &self,
        action: Action,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let waiting = focus.is_focused(window);
        let combination = self
            .store
            .read(cx)
            .saved
            .controller_buttons
            .combination(action);
        let shown: SharedString = match (waiting, combination) {
            (true, _) => WAITING_FOR_BUTTONS.into(),
            (false, Some(combination)) => combination.to_string().into(),
            (false, None) => NO_KEY.into(),
        };
        let refusal = self.buttons_refused.clone().filter(|(of, _)| *of == action);
        let warning = combination.and_then(|combination| combination.warning());
        let theme = cx.theme();
        let (muted, danger, warning_color) = (theme.muted_foreground, theme.danger, theme.warning);
        let border = if waiting { theme.primary } else { theme.border };
        let focus_on_click = focus.clone();
        let buttons_box = div()
            .id(buttons_box_id(action))
            .test_support()
            .track_focus(focus)
            .min_w_40()
            .px_3()
            .py_1()
            .border_1()
            .border_color(border)
            .rounded_md()
            .cursor_pointer()
            .on_click(move |_, window, cx| window.focus(&focus_on_click, cx))
            // The box takes buttons, not keys. Escape leaves it.
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                cx.stop_propagation();
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    window.blur(cx);
                }
            }))
            .child(Label::new(shown).id(buttons_id(action)));
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new("On a controller").text_sm().text_color(muted)),
                    )
                    .child(buttons_box)
                    .child(
                        Button::new(buttons_clear_id(action))
                            .ghost()
                            .label("Clear")
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.give_buttons(action, None, window, cx);
                            })),
                    ),
            )
            .children(refusal.map(|(_, message)| {
                Label::new(message)
                    .id(buttons_refusal_id(action))
                    .text_sm()
                    .text_color(danger)
            }))
            .children(warning.map(|message| {
                Label::new(message)
                    .id(buttons_warning_id(action))
                    .text_sm()
                    .text_color(warning_color)
            }))
    }

    fn pressed(
        &mut self,
        action: Action,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            return window.blur(cx);
        }
        match Code::from_name(&keystroke.key) {
            Some(code) => self.give(action, Some(key(keystroke.modifiers, code)), window, cx),
            None => {
                self.refused = Some((action, NOT_A_HOTKEY.into()));
                cx.notify();
            }
        }
    }

    /// Gives `action` the key, or none, if the core takes it, and saves.
    fn give(
        &mut self,
        action: Action,
        key: Option<Key>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut hotkeys = self.store.read(cx).saved.hotkeys.clone();
        let saved = match hotkeys.set(action, key) {
            Ok(()) => self
                .store
                .update(cx, |store, cx| store.save_hotkeys(hotkeys.clone(), cx)),
            Err(refusal) => Err(SaveError::Failed(refusal.message())),
        };
        match saved {
            Ok(()) => {
                self.refused = None;
                self.tell(Control::Bind(hotkeys));
                if self.waiting(window).is_some() {
                    window.blur(cx);
                }
            }
            Err(SaveError::Failed(message)) => self.refused = Some((action, message.into())),
            // The settings page's fields are not part of this save.
            Err(SaveError::Refused(_)) => {}
        }
        cx.notify();
    }

    /// What a spare mouse button does over an action's box: it is the
    /// action's key, if the box waits for one.
    fn button_pressed(
        action: Action,
        code: Code,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |page, event: &MouseDownEvent, window, cx| {
            if page.waiting(window) == Some(action) {
                cx.stop_propagation();
                page.give(action, Some(key(event.modifiers, code)), window, cx);
            }
        })
    }

    fn row(
        &self,
        action: Action,
        focus: &FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let waiting = focus.is_focused(window);
        let key = self.store.read(cx).saved.hotkeys.key(action);
        let shown: SharedString = match (waiting, key) {
            (true, _) => WAITING.into(),
            (false, Some(key)) => key.to_string().into(),
            (false, None) => NO_KEY.into(),
        };
        let refusal = self.refused.clone().filter(|(of, _)| *of == action);
        let theme = cx.theme();
        let (border, danger) = (theme.border, theme.danger);
        let border = if waiting { theme.primary } else { border };
        let middle = Self::button_pressed(action, Code::MouseMiddle, cx);
        let back = Self::button_pressed(action, Code::MouseBack, cx);
        let forward = Self::button_pressed(action, Code::MouseForward, cx);
        let focus_on_click = focus.clone();
        let key_box = div()
            .id(box_id(action))
            .test_support()
            .track_focus(focus)
            .min_w_40()
            .px_3()
            .py_1()
            .border_1()
            .border_color(border)
            .rounded_md()
            .cursor_pointer()
            .on_click(move |_, window, cx| window.focus(&focus_on_click, cx))
            .on_key_down(cx.listener(move |page, event: &KeyDownEvent, window, cx| {
                page.pressed(action, &event.keystroke, window, cx);
            }))
            .on_mouse_down(MouseButton::Middle, middle)
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), back)
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), forward)
            .child(Label::new(shown).id(key_id(action)));
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(Label::new(action.name())))
                    .child(key_box)
                    .child(
                        Button::new(clear_id(action))
                            .ghost()
                            .label("Clear")
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.give(action, None, window, cx);
                            })),
                    ),
            )
            .children(refusal.map(|(_, message)| {
                Label::new(message)
                    .id(refusal_id(action))
                    .text_sm()
                    .text_color(danger)
            }))
    }
}

/// The key a keystroke's modifiers and a code make. GPUI calls the Windows
/// key the platform key.
fn key(modifiers: Modifiers, code: Code) -> Key {
    Key {
        ctrl: modifiers.control,
        alt: modifiers.alt,
        shift: modifiers.shift,
        win: modifiers.platform,
        code,
    }
}

impl Drop for HotkeysPage {
    /// The window closing takes a waiting box with it: hear the hotkeys
    /// again.
    fn drop(&mut self) {
        self.tell(Control::Suspend(false));
    }
}

impl Render for HotkeysPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let boxes = self.boxes.clone();
        let button_boxes = self.button_boxes.clone();
        let rows: Vec<_> = boxes
            .iter()
            .zip(&button_boxes)
            .map(|((action, focus), (_, buttons_focus))| {
                v_flex()
                    .gap_1()
                    .child(self.row(*action, focus, window, cx))
                    .child(self.buttons_row(*action, buttons_focus, window, cx))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("hotkeys")
            .size_full()
            .overflow_y_scroll()
            .gap_4()
            .p_6()
            .child(
                Label::new(
                    "Click a key, then press the new one. For a controller, click its box, \
                     press the buttons together and let go. Both work while a game is in \
                     front.",
                )
                .text_sm()
                .text_color(muted),
            )
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver};

    use gpui_kit::TestAppContext;
    use gpui_kit::test::{ClickOptions, TestWindowExt};
    use recorder_core::controller::Combinations;
    use recorder_core::engine::Status;
    use recorder_core::hotkeys::Hotkeys;
    use recorder_core::report::ReportSource;
    use recorder_core::settings::Settings;

    use super::*;
    use crate::app::{self, AppEvent};
    use crate::engine::EngineRequest;
    use crate::pages::activity::Report;
    use crate::pages::settings as settings_page;
    use crate::settings::testing::FakeStartWithWindows;

    fn key(text: &str) -> Key {
        text.parse().unwrap()
    }

    /// The app with a settings file, on the Hotkeys page.
    struct Fixture {
        path: PathBuf,
        engine: Receiver<EngineRequest>,
        /// What the hotkeys thread would be told.
        told: Receiver<Control>,
        events: async_channel::Sender<AppEvent>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new(cx: &mut TestAppContext) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            let saved = Settings::default();
            saved.save(&path).unwrap();
            let (requests, engine) = mpsc::channel();
            let (control, told) = mpsc::channel();
            let (events, received) = async_channel::unbounded();
            let store = SettingsStore {
                saved,
                path: Some(path.clone()),
                engine: Some(requests),
                disk_total: |_| None,
                start_with_windows: std::rc::Rc::new(FakeStartWithWindows::default()),
                screen: || None,
            };
            let source = ReportSource {
                log_folder: dir.path().join("logs"),
                settings_file: path.clone(),
                app_version: "1.2.3".into(),
                system_version: "a test".into(),
                profile_folder: None,
            };
            cx.update(|cx| {
                gpui_kit::init(cx);
                cx.set_global(HotkeyListener(control));
                let report = Report::new(source, None);
                let library = crate::library::LibraryFiles::in_memory();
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
            // GPUI reports focus only in the window that is in front.
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, _| window.activate_window())
                .unwrap();
            cx.run_until_parked();
            let fixture = Self {
                path,
                engine,
                told,
                events,
                _dir: dir,
            };
            fixture.open(PAGE, cx);
            fixture
        }

        fn in_window<R>(
            &self,
            cx: &mut TestAppContext,
            act: impl FnOnce(&mut Window, &mut App) -> R,
        ) -> R {
            let window = cx.windows()[0];
            let result = cx
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    let result = act(window, cx);
                    window.render_frame(cx);
                    result
                })
                .unwrap();
            cx.run_until_parked();
            result
        }

        /// Clicks the sidebar's entry named `page`.
        fn open(&self, page: &str, cx: &mut TestAppContext) {
            self.in_window(cx, |window, cx| {
                crate::window::testing::open_page(page, window, cx);
            });
        }

        fn click(&self, id: SharedString, cx: &mut TestAppContext) {
            self.in_window(cx, |window, cx| window.click(id, cx));
        }

        /// Clicks an action's box and presses `keys` on the keyboard.
        fn press(&self, action: Action, keys: &str, cx: &mut TestAppContext) {
            self.click(box_id(action), cx);
            self.in_window(cx, |window, cx| window.press(keys, cx));
        }

        fn shown(&self, id: SharedString, cx: &mut TestAppContext) -> Option<String> {
            self.in_window(cx, |window, _| {
                let element = window.try_find(id)?;
                Some(element.value().unwrap_or_default().to_string())
            })
        }

        /// The key an action's box shows.
        fn key_shown(&self, action: Action, cx: &mut TestAppContext) -> String {
            self.shown(key_id(action), cx).unwrap()
        }

        /// The hotkeys in the settings file.
        fn file(&self) -> Hotkeys {
            Settings::load(&self.path).hotkeys
        }

        /// What the hotkeys thread was told since the last call.
        fn told(&self) -> Vec<Control> {
            self.told.try_iter().collect()
        }
    }

    #[gpui_kit::test]
    fn the_page_lists_every_action_with_its_key(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        let shown: Vec<String> = Action::ALL
            .into_iter()
            .map(|action| f.key_shown(action, cx))
            .collect();

        assert_eq!(
            shown,
            [
                "Alt+F8",
                "Alt+F6",
                "Alt+F7",
                "Alt+Shift+F7",
                "Alt+F12",
                NO_KEY,
                NO_KEY,
                // Look back (#89).
                "Alt+F9"
            ]
        );
    }

    #[gpui_kit::test]
    fn a_key_pressed_in_a_box_becomes_the_action_s_key_and_is_saved(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        f.press(Action::Mark, "ctrl-f9", cx);

        assert_eq!(f.key_shown(Action::Mark, cx), "Ctrl+F9");
        assert_eq!(f.file().key(Action::Mark), Some(key("Ctrl+F9")));
        let applied = f.engine.try_iter().find_map(|request| match request {
            EngineRequest::ApplySettings(settings) => Some(settings.hotkeys),
            _ => None,
        });
        assert_eq!(applied, Some(f.file()), "the engine has them too");
        assert!(
            f.told().contains(&Control::Bind(f.file())),
            "the new key is heard from now on"
        );
    }

    #[gpui_kit::test]
    fn a_key_a_game_uses_by_itself_is_refused_with_advice(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        f.press(Action::Record, "shift-w", cx);

        assert_eq!(
            f.shown(refusal_id(Action::Record), cx).as_deref(),
            Some("Games use Shift+W by itself. Add Alt or Ctrl.")
        );
        assert_eq!(f.file(), Hotkeys::default(), "nothing was saved");

        // The box still waits: the advice can be followed at once.
        f.in_window(cx, |window, cx| window.press("ctrl-shift-w", cx));
        assert_eq!(f.key_shown(Action::Record, cx), "Ctrl+Shift+W");
        assert_eq!(f.shown(refusal_id(Action::Record), cx), None);
    }

    #[gpui_kit::test]
    fn a_key_another_action_has_is_refused_naming_it(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        f.press(Action::Mark, "alt-f8", cx);

        assert_eq!(
            f.shown(refusal_id(Action::Mark), cx).as_deref(),
            Some("Already used for \"Save clip\".")
        );
        assert_eq!(f.file(), Hotkeys::default());
        f.in_window(cx, |window, cx| window.press("escape", cx));
        assert_eq!(f.key_shown(Action::Mark, cx), NO_KEY);
        assert_eq!(f.key_shown(Action::SaveClip, cx), "Alt+F8");
    }

    #[gpui_kit::test]
    fn the_middle_mouse_button_can_be_a_key_and_the_left_one_cannot(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);
        let mark = box_id(Action::Mark);

        // The left button only chooses the box, however often.
        f.click(mark.clone(), cx);
        f.click(mark.clone(), cx);
        assert_eq!(f.key_shown(Action::Mark, cx), WAITING);

        f.in_window(cx, |window, cx| {
            let middle = ClickOptions::new().with_button(MouseButton::Middle);
            window.click_with_options(mark, middle, cx);
        });

        assert_eq!(f.key_shown(Action::Mark, cx), "Mouse middle");
        assert_eq!(f.file().key(Action::Mark), Some(key("Mouse middle")));
    }

    #[gpui_kit::test]
    fn hotkeys_are_not_heard_while_a_box_waits_for_a_key(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);
        assert_eq!(f.told(), []);

        f.click(box_id(Action::Record), cx);
        assert_eq!(f.key_shown(Action::Record, cx), WAITING);
        assert_eq!(f.told(), [Control::Suspend(true)]);

        // Escape leaves the box and the key as it was.
        f.in_window(cx, |window, cx| window.press("escape", cx));
        assert_eq!(f.told(), [Control::Suspend(false)]);
        assert_eq!(f.key_shown(Action::Record, cx), "Alt+F7");
        assert_eq!(f.file(), Hotkeys::default());
    }

    #[gpui_kit::test]
    fn hotkeys_are_heard_again_once_a_key_was_given(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        f.press(Action::Record, "ctrl-f10", cx);

        assert_eq!(f.told().last(), Some(&Control::Suspend(false)));
    }

    #[gpui_kit::test]
    fn hotkeys_are_heard_again_when_the_page_is_left_with_a_box_waiting(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);
        f.click(box_id(Action::Record), cx);
        assert_eq!(f.told(), [Control::Suspend(true)]);

        f.open(settings_page::PAGE, cx);

        assert_eq!(f.told().last(), Some(&Control::Suspend(false)));
    }

    #[gpui_kit::test]
    fn hotkeys_are_heard_again_when_the_window_closes_with_a_box_waiting(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);
        f.click(box_id(Action::Record), cx);
        f.told();

        let window = cx.windows()[0];
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        assert_eq!(f.told().last(), Some(&Control::Suspend(false)));
    }

    #[gpui_kit::test]
    fn clear_leaves_an_action_without_a_key(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        f.click(clear_id(Action::SaveClip), cx);

        assert_eq!(f.key_shown(Action::SaveClip, cx), NO_KEY);
        assert_eq!(f.file().key(Action::SaveClip), None);
        // Its old key is free for another action.
        f.press(Action::Mark, "alt-f8", cx);
        assert_eq!(f.key_shown(Action::Mark, cx), "Alt+F8");
    }

    // Controller buttons (#87).
    fn combination(text: &str) -> Combination {
        text.parse().unwrap()
    }

    impl Fixture {
        /// Presses and lets go of `buttons` on a controller, as the hotkeys
        /// thread reports it while a box waits.
        fn press_buttons(&self, buttons: &str, cx: &mut TestAppContext) {
            self.events
                .send_blocking(AppEvent::ControllerButtons(combination(buttons)))
                .unwrap();
            cx.run_until_parked();
        }

        /// The combination an action's controller box shows.
        fn buttons_shown(&self, action: Action, cx: &mut TestAppContext) -> String {
            self.shown(buttons_id(action), cx).unwrap()
        }

        /// The controller combinations in the settings file.
        fn buttons_file(&self) -> Combinations {
            Settings::load(&self.path).controller_buttons
        }
    }

    #[gpui_kit::test]
    fn every_action_has_a_box_for_controller_buttons_empty_at_first(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        for action in Action::ALL {
            assert_eq!(f.buttons_shown(action, cx), NO_KEY, "{}", action.name());
        }
    }

    #[gpui_kit::test]
    fn buttons_pressed_while_a_controller_box_waits_become_the_action_s_and_are_saved(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(cx);

        f.click(buttons_box_id(Action::Mark), cx);
        assert_eq!(f.buttons_shown(Action::Mark, cx), WAITING_FOR_BUTTONS);
        assert_eq!(
            f.told(),
            [Control::Suspend(true)],
            "no action is done meanwhile"
        );
        f.press_buttons("LB+RB", cx);

        assert_eq!(f.buttons_shown(Action::Mark, cx), "LB+RB");
        assert_eq!(
            f.buttons_file().combination(Action::Mark),
            Some(combination("LB+RB"))
        );
        assert_eq!(f.file(), Hotkeys::default(), "the keys are as they were");
        assert_eq!(f.key_shown(Action::Mark, cx), NO_KEY);
        let applied = f.engine.try_iter().find_map(|request| match request {
            EngineRequest::ApplySettings(settings) => Some(settings.controller_buttons),
            _ => None,
        });
        assert_eq!(applied, Some(f.buttons_file()));
        let told = f.told();
        assert!(
            told.contains(&Control::BindButtons(f.buttons_file())),
            "the combination is heard from now on"
        );
        assert_eq!(told.last(), Some(&Control::Suspend(false)));
        assert_eq!(f.shown(buttons_warning_id(Action::Mark), cx), None);
    }

    #[gpui_kit::test]
    fn a_single_controller_button_is_taken_and_warned_against(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        f.click(buttons_box_id(Action::Screenshot), cx);
        f.press_buttons("Y", cx);

        assert_eq!(f.buttons_shown(Action::Screenshot, cx), "Y");
        assert_eq!(
            f.shown(buttons_warning_id(Action::Screenshot), cx)
                .as_deref(),
            Some("Games use Y by itself. Add another button.")
        );
        assert_eq!(
            f.buttons_file().combination(Action::Screenshot),
            Some(combination("Y"))
        );

        // Following the advice takes the warning away.
        f.click(buttons_box_id(Action::Screenshot), cx);
        f.press_buttons("View+Y", cx);
        assert_eq!(f.buttons_shown(Action::Screenshot, cx), "View+Y");
        assert_eq!(f.shown(buttons_warning_id(Action::Screenshot), cx), None);
    }

    #[gpui_kit::test]
    fn controller_buttons_another_action_has_are_refused_naming_it(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);
        f.click(buttons_box_id(Action::SaveClip), cx);
        f.press_buttons("LB+RB", cx);

        f.click(buttons_box_id(Action::Mark), cx);
        f.press_buttons("LB+RB", cx);

        assert_eq!(
            f.shown(buttons_refusal_id(Action::Mark), cx).as_deref(),
            Some("Already used for \"Save clip\".")
        );
        assert_eq!(f.buttons_file().combination(Action::Mark), None);
        // The box still waits: other buttons can be pressed at once.
        f.press_buttons("LB+RB+A", cx);
        assert_eq!(f.buttons_shown(Action::Mark, cx), "LB+RB+A");
        assert_eq!(f.shown(buttons_refusal_id(Action::Mark), cx), None);
        assert_eq!(f.buttons_shown(Action::SaveClip, cx), "LB+RB");
    }

    #[gpui_kit::test]
    fn controller_buttons_change_nothing_unless_a_controller_box_waits(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);

        // No box waits.
        f.press_buttons("LB+RB", cx);
        // A hotkey box waits: it takes keys, not buttons.
        f.click(box_id(Action::Mark), cx);
        f.press_buttons("View+Menu", cx);

        assert_eq!(f.buttons_file(), Combinations::none());
        assert_eq!(f.key_shown(Action::Mark, cx), WAITING);
    }

    #[gpui_kit::test]
    fn escape_leaves_a_controller_box_as_it_was_and_a_key_is_not_taken_for_it(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(cx);
        f.click(buttons_box_id(Action::Record), cx);
        f.told();

        f.in_window(cx, |window, cx| window.press("ctrl-f9", cx));
        assert_eq!(f.buttons_shown(Action::Record, cx), WAITING_FOR_BUTTONS);
        f.in_window(cx, |window, cx| window.press("escape", cx));

        assert_eq!(f.buttons_shown(Action::Record, cx), NO_KEY);
        assert_eq!(f.key_shown(Action::Record, cx), "Alt+F7");
        assert_eq!(f.told(), [Control::Suspend(false)]);
        // Buttons pressed after that are nobody's.
        f.press_buttons("LB+RB", cx);
        assert_eq!(f.buttons_file(), Combinations::none());
    }

    #[gpui_kit::test]
    fn clear_leaves_an_action_without_controller_buttons(cx: &mut TestAppContext) {
        let f = Fixture::new(cx);
        f.click(buttons_box_id(Action::SaveClip), cx);
        f.press_buttons("LB+RB", cx);

        f.click(buttons_clear_id(Action::SaveClip), cx);

        assert_eq!(f.buttons_shown(Action::SaveClip, cx), NO_KEY);
        assert_eq!(f.buttons_file(), Combinations::none());
        assert_eq!(f.key_shown(Action::SaveClip, cx), "Alt+F8", "its key stays");
        assert!(
            f.told()
                .contains(&Control::BindButtons(Combinations::none()))
        );
    }
}
