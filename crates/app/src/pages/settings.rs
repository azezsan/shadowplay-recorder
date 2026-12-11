//! The settings page: every setting, edited as a draft and saved with one
//! button. A saved change reaches the running engine at once.
//!
//! The page holds what its controls show. Saving hands that to the
//! [`SettingsStore`] as a core `Draft`; the core's refusals come back with
//! the field each concerns and are shown under that field. "Start with
//! Windows" is not part of the draft: Windows holds it, and it applies the
//! moment it is flipped.
//!
//! To add a setting: give it a field in the core's `Settings` and `Draft`,
//! hold what its control shows here, put it in `draft` and `show`, and
//! render the control with an element id.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, PathPromptOptions, SharedString, Subscription, Window, div, px};
use recorder_core::engine::Status;
use recorder_core::retention::{self, Limit, Usage};
use recorder_core::settings::{Draft, Field, QualityDraft, Refusal, RetentionRule, Settings};

use crate::library::LibraryFiles;
use crate::pages::sound::SoundPage;
use crate::settings::{SaveError, SettingsStore};

/// Shown on the page's tab.
pub const PAGE: &str = "Settings";

// Element ids. A field's refusal is shown in the element `<field>-error`.
pub const FOLDER: &str = "recordings-folder";
pub const CHOOSE_FOLDER: &str = "choose-recordings-folder";
pub const CONSOLE_LOG: &str = "console-log";
pub const CHOOSE_CONSOLE_LOG: &str = "choose-console-log";
pub const CLEAR_CONSOLE_LOG: &str = "clear-console-log";
pub const RULE_SIZE_CAP: &str = "rule-size-cap";
pub const RULE_FILL_DISK: &str = "rule-fill-disk";
pub const SIZE_CAP: &str = "size-cap";
pub const SIZE_CAP_ERROR: &str = "size-cap-error";
pub const STORAGE: &str = "storage";
pub const RESERVE_AUTOMATIC: &str = "reserve-automatic";
pub const RESERVE_MANUAL: &str = "reserve-manual";
pub const RESERVE: &str = "reserve";
pub const RESERVE_ERROR: &str = "reserve-error";
pub const STOP_DELAY: &str = "stop-delay";
pub const STOP_DELAY_ERROR: &str = "stop-delay-error";
pub const FOCUS_ON_MATCH_START: &str = "focus-on-match-start";
pub const START_WITH_WINDOWS: &str = "start-with-windows";
pub const START_WITH_WINDOWS_ERROR: &str = "start-with-windows-error";
pub const SAVE: &str = "save-settings";
/// What the last save came to, beside the save button.
pub const SAVE_MESSAGE: &str = "save-message";

/// The library's size and how much of it is kept.
pub const USAGE: &str = "library-usage";
/// What the saved retention rule counts and where its limit is.
pub const LIMIT: &str = "retention-limit";

pub const NO_FOLDER: &str = "Not set. Nothing is recorded until one is chosen.";
pub const NO_CONSOLE_LOG: &str = "Found through Steam.";
pub const SAVED: &str = "Saved.";

pub struct SettingsPage {
    store: Entity<SettingsStore>,
    status: Entity<Status>,
    // What the controls show. Together they are the draft.
    recordings_folder: Option<String>,
    console_log: Option<String>,
    retention_rule: RetentionRule,
    manual_reserve: bool,
    focus_on_match_start: bool,
    max_size_gb: Entity<InputState>,
    reserve_gb: Entity<InputState>,
    stop_delay_seconds: Entity<InputState>,
    /// The core's refusals from the last save.
    refusals: Vec<Refusal>,
    /// What the last save came to, and whether that is an error.
    message: Option<(SharedString, bool)>,
    /// What Windows says, or why it could not be asked.
    start_with_windows: Result<bool, String>,
    /// Why the last flip of "Start with Windows" did not happen.
    start_with_windows_error: Option<String>,
    /// The Audio section, which saves its own changes.
    sound: Entity<SoundPage>,
    library: LibraryFiles,
    /// How much the library under the saved recordings folder holds, as of
    /// the last time it was measured. `None` before the first, and for a
    /// folder that is not set or cannot be read.
    usage: Option<Usage>,
    /// The folder `usage` is of.
    measured_folder: Option<String>,
    /// Counts the measurings, so that only the newest one's answer is used.
    measurings: u64,
    /// "Free up space" (#47), part of the draft.
    free_up_space: bool,
    _subscriptions: Vec<Subscription>,
}

impl SettingsPage {
    pub fn new(
        store: Entity<SettingsStore>,
        status: Entity<Status>,
        library: LibraryFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = Draft::of(&store.read(cx).saved);
        let start_with_windows = store.read(cx).start_with_windows.is_enabled();
        let mut input = |text: &str| cx.new(|cx| InputState::new(window, cx).default_value(text));
        let max_size_gb = input(&draft.max_size_gb);
        let reserve_gb = input(&draft.reserve_gb);
        let stop_delay_seconds = input(&draft.stop_delay_seconds);
        let sound = cx.new(|cx| SoundPage::new(store.clone(), window, cx));
        let _subscriptions = vec![
            cx.observe(&store, |this, store, cx| {
                if store.read(cx).saved.recordings_folder != this.measured_folder {
                    this.measure(cx);
                }
                cx.notify();
            }),
            cx.observe(&status, |_, _, cx| cx.notify()),
            cx.subscribe(&max_size_gb, Self::on_typed),
            cx.subscribe(&reserve_gb, Self::on_typed),
            cx.subscribe(&stop_delay_seconds, Self::on_typed),
        ];
        let mut page = Self {
            library,
            usage: None,
            measured_folder: None,
            measurings: 0,
            store,
            status,
            recordings_folder: draft.recordings_folder,
            console_log: draft.console_log,
            retention_rule: draft.retention_rule,
            manual_reserve: draft.manual_reserve,
            focus_on_match_start: draft.focus_on_match_start,
            max_size_gb,
            reserve_gb,
            stop_delay_seconds,
            refusals: Vec::new(),
            message: None,
            start_with_windows,
            start_with_windows_error: None,
            sound,
            free_up_space: draft.free_up_space,
            _subscriptions,
        };
        page.measure(cx);
        page
    }

    /// The page was brought forward: what it says of the library is
    /// measured again.
    pub fn opened(&mut self, cx: &mut Context<Self>) {
        self.measure(cx);
    }

    /// Measures the library under the saved recordings folder, off the
    /// main thread: it walks the folder.
    fn measure(&mut self, cx: &mut Context<Self>) {
        self.measurings += 1;
        let turn = self.measurings;
        self.measured_folder = self.store.read(cx).saved.recordings_folder.clone();
        let Some(folder) = self.measured_folder.clone() else {
            self.usage = None;
            return;
        };
        let library = self.library.clone();
        let measured = cx.background_spawn(async move {
            let items = library.items(std::path::Path::new(&folder))?;
            Some(Usage::of(&items))
        });
        cx.spawn(async move |this, cx| {
            let usage = measured.await;
            let _ = this.update(cx, |this, cx| {
                if this.measurings == turn {
                    this.usage = usage;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What the saved retention rule counts of the library and where its
    /// limit is, in words.
    fn limit(&self, usage: &Usage, cx: &Context<Self>) -> String {
        let saved = &self.store.read(cx).saved;
        let status = self.status.read(cx);
        let limit = match saved.retention_rule {
            RetentionRule::SizeCap => Limit::SizeCap(retention::gib_to_bytes(saved.max_size_gb)),
            RetentionRule::FillDisk => Limit::FillDisk {
                disk: status
                    .storage
                    .as_ref()
                    .map(|storage| (storage.disk.as_str(), storage.reserve_gb)),
            },
        };
        retention::limit_text(usage, limit)
    }

    /// What the controls hold now.
    fn draft(&self, cx: &Context<Self>) -> Draft {
        let typed = |input: &Entity<InputState>| input.read(cx).value().to_string();
        Draft {
            recordings_folder: self.recordings_folder.clone(),
            retention_rule: self.retention_rule,
            max_size_gb: typed(&self.max_size_gb),
            manual_reserve: self.manual_reserve,
            reserve_gb: typed(&self.reserve_gb),
            stop_delay_seconds: typed(&self.stop_delay_seconds),
            focus_on_match_start: self.focus_on_match_start,
            console_log: self.console_log.clone(),

            // The sound section saves its own changes at once.
            sound: self.store.read(cx).saved.sound.clone(),

            // The Quality page's to change; this page saves it as it is.
            quality: QualityDraft::of(&self.store.read(cx).saved.quality),

            free_up_space: self.free_up_space,
        }
    }

    /// Puts settings into the controls.
    fn show(&mut self, settings: &Settings, window: &mut Window, cx: &mut Context<Self>) {
        let draft = Draft::of(settings);
        self.recordings_folder = draft.recordings_folder;
        self.console_log = draft.console_log;
        self.retention_rule = draft.retention_rule;
        self.manual_reserve = draft.manual_reserve;
        self.focus_on_match_start = draft.focus_on_match_start;
        self.free_up_space = draft.free_up_space;
        for (input, text) in [
            (&self.max_size_gb, draft.max_size_gb),
            (&self.reserve_gb, draft.reserve_gb),
            (&self.stop_delay_seconds, draft.stop_delay_seconds),
        ] {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    /// An edit makes what the last save said out of date.
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.refusals.clear();
        self.message = None;
        cx.notify();
    }

    fn on_typed(&mut self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            self.edited(cx);
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        let saved = self.store.update(cx, |store, cx| store.save(&draft, cx));
        self.refusals.clear();
        match saved {
            Ok(()) => {
                // What was saved can differ from what was typed, such as a
                // folder moved down into the game's own.
                let settings = self.store.read(cx).saved.clone();
                self.show(&settings, window, cx);
                self.message = Some((SAVED.into(), false));
            }
            Err(SaveError::Refused(refusals)) => {
                self.refusals = refusals;
                self.message = None;
            }
            Err(SaveError::Failed(message)) => self.message = Some((message.into(), true)),
        }
        cx.notify();
    }

    /// Asks for a folder or a file with the OS's own picker and hands the
    /// choice to `chosen`. Nothing happens when the picker is cancelled.
    fn pick(
        &mut self,
        folder: bool,
        prompt: &'static str,
        chosen: fn(&mut Self, String),
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                chosen(this, path.to_string_lossy().into_owned());
                this.edited(cx);
            });
        })
        .detach();
    }

    fn set_start_with_windows(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let windows = self.store.read(cx).start_with_windows.clone();
        match windows.set_enabled(enabled) {
            Ok(now) => {
                self.start_with_windows = Ok(now);
                self.start_with_windows_error = None;
            }
            Err(message) => {
                // Show what Windows really has, not what was asked for.
                self.start_with_windows = windows.is_enabled();
                self.start_with_windows_error = Some(message);
            }
        }
        cx.notify();
    }

    fn refusal(&self, field: Field) -> Option<SharedString> {
        self.refusals
            .iter()
            .find(|refusal| refusal.field == field)
            .map(|refusal| refusal.message.clone().into())
    }

    /// Fill the disk's last check, in words, once fill the disk is saved.
    fn storage(&self, cx: &Context<Self>) -> Option<String> {
        let saved = &self.store.read(cx).saved;
        if saved.retention_rule != RetentionRule::FillDisk {
            return None;
        }
        match &self.status.read(cx).storage {
            Some(storage) => Some(format!(
                "{} {} GB free, keeping {} GB in reserve ({})",
                storage.disk,
                storage.free_gb,
                storage.reserve_gb,
                if storage.automatic {
                    "automatic"
                } else {
                    "manual"
                }
            )),
            None => saved.recordings_folder.as_ref().map(|_| {
                "The free space on this disk can't be read, so nothing is deleted.".to_string()
            }),
        }
    }
}

/// A title above a group of controls.
fn title(text: &'static str) -> impl IntoElement {
    div().text_sm().font_medium().child(text)
}

/// A line of explanation under a control.
fn hint(text: &'static str, cx: &Context<SettingsPage>) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// A message under the field it concerns.
fn error(
    id: &'static str,
    message: Option<SharedString>,
    cx: &Context<SettingsPage>,
) -> Option<impl IntoElement + use<>> {
    message.map(|message| {
        Label::new(message)
            .id(id)
            .text_sm()
            .text_color(cx.theme().danger)
    })
}

/// A chosen path, or what its absence means, beside its buttons.
fn path(
    id: &'static str,
    path: Option<&String>,
    unset: &'static str,
    cx: &Context<SettingsPage>,
) -> impl IntoElement + use<> {
    let color = match path {
        Some(_) => cx.theme().foreground,
        None => cx.theme().muted_foreground,
    };
    div().flex_1().min_w_0().overflow_hidden().child(
        Label::new(path.cloned().unwrap_or_else(|| unset.into()))
            .id(id)
            .text_sm()
            .text_color(color),
    )
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = self.draft(cx) != Draft::of(&self.store.read(cx).saved);
        let fill_disk = self.retention_rule == RetentionRule::FillDisk;

        let folder = v_flex().gap_2().child(title("Recordings folder")).child(
            h_flex()
                .gap_2()
                .child(path(FOLDER, self.recordings_folder.as_ref(), NO_FOLDER, cx))
                .child(
                    Button::new(CHOOSE_FOLDER)
                        .outline()
                        .label("Choose…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick(
                                true,
                                "Choose the recordings folder",
                                |this, folder| this.recordings_folder = Some(folder),
                                cx,
                            );
                        })),
                ),
        );

        let console_log = v_flex()
            .gap_2()
            .child(title("Console log"))
            .child(
                h_flex()
                    .gap_2()
                    .child(path(
                        CONSOLE_LOG,
                        self.console_log.as_ref(),
                        NO_CONSOLE_LOG,
                        cx,
                    ))
                    .when(self.console_log.is_some(), |row| {
                        row.child(
                            Button::new(CLEAR_CONSOLE_LOG)
                                .ghost()
                                .label("Clear")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.console_log = None;
                                    this.edited(cx);
                                })),
                        )
                    })
                    .child(
                        Button::new(CHOOSE_CONSOLE_LOG)
                            .outline()
                            .label("Choose…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pick(
                                    false,
                                    "Choose Deadlock's console log",
                                    |this, file| this.console_log = Some(file),
                                    cx,
                                );
                            })),
                    ),
            )
            .child(hint(
                "Only needed when Deadlock is not found through Steam.",
                cx,
            ));

        let retention = v_flex()
            .gap_3()
            .child(title("Old recordings"))
            .child(
                RadioGroup::vertical("retention-rule")
                    .selected_index(Some(usize::from(fill_disk)))
                    .child(Radio::new(RULE_SIZE_CAP).label("Delete the oldest past a size cap"))
                    .child(Radio::new(RULE_FILL_DISK).label("Fill the disk"))
                    .on_change(cx.listener(|this, rule: &usize, _, cx| {
                        this.retention_rule = match rule {
                            0 => RetentionRule::SizeCap,
                            _ => RetentionRule::FillDisk,
                        };
                        this.edited(cx);
                    })),
            )
            .when(!fill_disk, |section| {
                section.child(
                    v_flex()
                        .gap_2()
                        .child(title("Size cap (GB)"))
                        .child(
                            div()
                                .w(px(160.))
                                .child(Input::new(&self.max_size_gb).id(SIZE_CAP)),
                        )
                        .children(error(SIZE_CAP_ERROR, self.refusal(Field::MaxSizeGb), cx)),
                )
            })
            .when(fill_disk, |section| {
                section
                    .child(hint(
                        "Recordings use the whole disk. The oldest are deleted to keep enough \
                         free space for the next one.",
                        cx,
                    ))
                    .children(
                        self.storage(cx)
                            .map(|storage| Label::new(storage).id(STORAGE).text_sm()),
                    )
                    .child(
                        RadioGroup::vertical("free-space-reserve")
                            .selected_index(Some(usize::from(self.manual_reserve)))
                            .child(
                                Radio::new(RESERVE_AUTOMATIC)
                                    .label("Automatic reserve: 1.5 × the largest recording"),
                            )
                            .child(Radio::new(RESERVE_MANUAL).label("Manual reserve (GB)"))
                            .on_change(cx.listener(|this, reserve: &usize, _, cx| {
                                this.manual_reserve = *reserve == 1;
                                this.edited(cx);
                            })),
                    )
                    .child(
                        div().w(px(160.)).child(
                            Input::new(&self.reserve_gb)
                                .id(RESERVE)
                                .disabled(!self.manual_reserve),
                        ),
                    )
                    .children(error(RESERVE_ERROR, self.refusal(Field::ReserveGb), cx))
            })
            // How much the library holds and where the saved rule's limit
            // is (#46).
            .children(self.usage.map(|usage| {
                v_flex()
                    .gap_1()
                    .child(
                        Label::new(retention::usage_text(&usage))
                            .id(USAGE)
                            .text_sm(),
                    )
                    .child(
                        Label::new(self.limit(&usage, cx))
                            .id(LIMIT)
                            .text_sm()
                            .text_color(cx.theme().muted_foreground),
                    )
            }));

        let stop_delay = v_flex()
            .gap_2()
            .child(title("Stop delay (seconds)"))
            .child(
                div()
                    .w(px(160.))
                    .child(Input::new(&self.stop_delay_seconds).id(STOP_DELAY)),
            )
            .children(error(
                STOP_DELAY_ERROR,
                self.refusal(Field::StopDelaySeconds),
                cx,
            ));

        let focus = Switch::new(FOCUS_ON_MATCH_START)
            .label("Bring the game to the front when a match is found")
            .checked(self.focus_on_match_start)
            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                this.focus_on_match_start = *checked;
                this.edited(cx);
            }));

        let start_with_windows_error = self
            .start_with_windows_error
            .clone()
            .or_else(|| self.start_with_windows.clone().err())
            .map(SharedString::from);
        let start_with_windows = v_flex()
            .gap_1()
            .child(
                Switch::new(START_WITH_WINDOWS)
                    .label("Start with Windows")
                    .checked(self.start_with_windows.clone().unwrap_or(false))
                    .disabled(self.start_with_windows.is_err())
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_start_with_windows(*checked, cx);
                    })),
            )
            .child(hint(
                "Opens in the tray at login, with no window. Applies right away.",
                cx,
            ))
            .children(error(
                START_WITH_WINDOWS_ERROR,
                start_with_windows_error,
                cx,
            ));

        let save = h_flex()
            .gap_3()
            .justify_end()
            .items_center()
            .children(self.message.clone().map(|(message, is_error)| {
                let color = if is_error {
                    cx.theme().danger
                } else {
                    cx.theme().muted_foreground
                };
                Label::new(message)
                    .id(SAVE_MESSAGE)
                    .text_sm()
                    .text_color(color)
            }))
            .child(
                Button::new(SAVE)
                    .primary()
                    .label("Save")
                    .disabled(!dirty)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );

        // The fields scroll; the save button stays in reach below them.
        v_flex()
            .size_full()
            .child(
                div()
                    .id("settings-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .gap_5()
                            .p_6()
                            .child(folder)
                            .child(console_log)
                            .child(retention)
                            .child(stop_delay)
                            .child(focus)
                            .child(start_with_windows)
                            .child(self.sound.clone()),
                    ),
            )
            .child(
                div()
                    .px_6()
                    .py_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(save),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::mpsc::{self, Receiver};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{App, TestAppContext};
    use recorder_core::engine::Storage;
    use recorder_core::retention::GIB;

    use super::*;
    use crate::app::{self, AppEvent};
    use crate::engine::EngineRequest;
    use crate::library::LibraryFiles;
    use crate::pages::activity::Report;
    use crate::settings::testing::FakeStartWithWindows;
    use crate::window::testing::open_page;
    use recorder_core::report::ReportSource;

    /// The app with its window on the settings page, a settings file in a
    /// temp folder, and the far end of what the engine thread would hear.
    struct Fixture {
        path: PathBuf,
        engine: Receiver<EngineRequest>,
        events: async_channel::Sender<AppEvent>,
        windows: Rc<FakeStartWithWindows>,
        library: LibraryFiles,
        dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new(saved: Settings, cx: &mut TestAppContext) -> Self {
            Self::with(saved, Rc::new(FakeStartWithWindows::default()), cx)
        }

        fn with(
            saved: Settings,
            windows: Rc<FakeStartWithWindows>,
            cx: &mut TestAppContext,
        ) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            saved.save(&path).unwrap();
            let (requests, engine) = mpsc::channel();
            let (events, received) = async_channel::unbounded();
            let library = LibraryFiles::in_memory();
            let files = library.clone();
            let store = SettingsStore {
                saved,
                path: Some(path.clone()),
                engine: Some(requests),
                disk_total: |_| Some(1000 * GIB),
                start_with_windows: windows.clone(),
                screen: || None,
            };
            cx.update(|cx| {
                gpui_kit::init(cx);
                let report = Report::new(
                    ReportSource {
                        log_folder: dir.path().join("logs"),
                        settings_file: path.clone(),
                        app_version: "1.2.3".into(),
                        system_version: "a test".into(),
                        profile_folder: None,
                    },
                    None,
                );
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
            let fixture = Self {
                path,
                engine,
                events,
                windows,
                library: files,
                dir,
            };
            fixture.in_window(cx, |window, cx| {
                open_page(PAGE, window, cx);
            });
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
                    let result = act(window, cx);
                    window.render_frame(cx);
                    result
                })
                .unwrap();
            cx.run_until_parked();
            result
        }

        fn click(&self, id: &'static str, cx: &mut TestAppContext) {
            self.in_window(cx, |window, cx| window.click(id, cx));
        }

        /// Replaces what the input `id` holds, as a person would.
        fn type_into(&self, id: &'static str, text: &str, cx: &mut TestAppContext) {
            self.in_window(cx, |window, cx| {
                window.click(id, cx);
                window.press("secondary-a", cx);
                window.press("backspace", cx);
                window.input(text, cx);
            });
        }

        /// The text of the element `id`, or `None` when it is not shown.
        fn shown(&self, id: &'static str, cx: &mut TestAppContext) -> Option<String> {
            self.in_window(cx, |window, cx| {
                window.render_frame(cx);
                window
                    .try_find(id)
                    .map(|element| element.value().unwrap_or_default().to_string())
            })
        }

        fn checked(&self, id: &'static str, cx: &mut TestAppContext) -> bool {
            self.in_window(cx, |window, cx| {
                window.render_frame(cx);
                window.find(id).checked().unwrap()
            })
        }

        /// Clicks a "Choose…" button and answers the OS picker with `path`.
        fn choose(&self, button: &'static str, path: &Path, cx: &mut TestAppContext) {
            self.click(button, cx);
            let path = path.to_path_buf();
            cx.simulate_path_prompt_response(move |_| Some(vec![path]));
            cx.run_until_parked();
        }

        fn save(&self, cx: &mut TestAppContext) {
            self.click(SAVE, cx);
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

        fn folder(&self, name: &str) -> PathBuf {
            let folder = self.dir.path().join(name);
            fs::create_dir_all(&folder).unwrap();
            folder
        }
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[gpui_kit::test]
    fn the_page_shows_the_saved_settings(cx: &mut TestAppContext) {
        let saved = Settings {
            recordings_folder: Some("/videos/deadlock".into()),
            max_size_gb: 120.0,
            stop_delay_seconds: 25,
            focus_on_match_start: false,
            ..Settings::default()
        };
        let f = Fixture::new(saved, cx);

        assert_eq!(f.shown(FOLDER, cx).unwrap(), "/videos/deadlock");
        assert_eq!(f.shown(CONSOLE_LOG, cx).unwrap(), NO_CONSOLE_LOG);
        assert!(f.checked(RULE_SIZE_CAP, cx));
        assert_eq!(f.shown(SIZE_CAP, cx).unwrap(), "120");
        assert_eq!(f.shown(STOP_DELAY, cx).unwrap(), "25");
        assert!(!f.checked(FOCUS_ON_MATCH_START, cx));
    }

    #[gpui_kit::test]
    fn with_no_recordings_folder_the_page_says_nothing_is_recorded(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        assert_eq!(f.shown(FOLDER, cx).unwrap(), NO_FOLDER);
    }

    #[gpui_kit::test]
    fn a_folder_chosen_in_the_picker_is_saved_and_reaches_the_engine(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        let videos = f.folder("videos");

        f.choose(CHOOSE_FOLDER, &videos, cx);
        assert_eq!(f.shown(FOLDER, cx).unwrap(), text(&videos));
        assert_eq!(
            f.file().recordings_folder,
            None,
            "nothing is saved before Save"
        );
        f.save(cx);

        let expected = Settings {
            recordings_folder: Some(text(&videos)),
            ..Settings::default()
        };
        assert_eq!(f.file(), expected);
        assert_eq!(f.applied(), [expected]);
        assert_eq!(f.shown(SAVE_MESSAGE, cx).unwrap(), SAVED);
    }

    #[gpui_kit::test]
    fn a_cancelled_picker_changes_nothing(cx: &mut TestAppContext) {
        let saved = Settings {
            recordings_folder: Some("/videos".into()),
            ..Settings::default()
        };
        let f = Fixture::new(saved, cx);

        f.click(CHOOSE_FOLDER, cx);
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();

        assert_eq!(f.shown(FOLDER, cx).unwrap(), "/videos");
    }

    #[gpui_kit::test]
    fn the_tray_opens_the_recordings_folder_saved_while_running(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        let videos = f.folder("videos");
        f.choose(CHOOSE_FOLDER, &videos, cx);
        f.save(cx);

        f.events
            .send_blocking(AppEvent::OpenRecordingsFolder)
            .unwrap();
        cx.run_until_parked();

        assert_eq!(cx.opened_path(), Some(videos));
    }

    #[gpui_kit::test]
    fn a_typed_size_cap_is_saved(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        f.type_into(SIZE_CAP, "80", cx);
        f.save(cx);

        assert_eq!(f.file().max_size_gb, 80.0);
        assert_eq!(f.file().retention_rule, RetentionRule::SizeCap);
        assert_eq!(f.applied().len(), 1);
    }

    #[gpui_kit::test]
    fn fill_the_disk_is_saved_with_the_automatic_or_a_manual_reserve(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        f.click(RULE_FILL_DISK, cx);
        assert_eq!(f.shown(SIZE_CAP, cx), None, "the size cap is not in use");
        assert!(f.checked(RESERVE_AUTOMATIC, cx));
        f.save(cx);

        assert_eq!(f.file().retention_rule, RetentionRule::FillDisk);
        assert!(!f.file().manual_reserve);

        f.click(RESERVE_MANUAL, cx);
        f.type_into(RESERVE, "75", cx);
        f.save(cx);

        let file = f.file();
        assert!(file.manual_reserve);
        assert_eq!(file.reserve_gb, 75.0);
        assert_eq!(f.applied().len(), 2);
    }

    #[gpui_kit::test]
    fn the_stop_delay_the_focus_switch_and_the_console_log_are_saved(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        let log = f.dir.path().join("console.log");
        fs::write(&log, "").unwrap();

        f.type_into(STOP_DELAY, "45", cx);
        f.click(FOCUS_ON_MATCH_START, cx);
        f.choose(CHOOSE_CONSOLE_LOG, &log, cx);
        assert_eq!(f.shown(CONSOLE_LOG, cx).unwrap(), text(&log));
        f.save(cx);

        let expected = Settings {
            stop_delay_seconds: 45,
            focus_on_match_start: false,
            console_log: Some(text(&log)),
            ..Settings::default()
        };
        assert_eq!(f.file(), expected);
        assert_eq!(f.applied(), [expected]);
    }

    #[gpui_kit::test]
    fn clearing_the_console_log_goes_back_to_finding_it_through_steam(cx: &mut TestAppContext) {
        let saved = Settings {
            console_log: Some("/steam/console.log".into()),
            ..Settings::default()
        };
        let f = Fixture::new(saved, cx);

        f.click(CLEAR_CONSOLE_LOG, cx);
        assert_eq!(f.shown(CONSOLE_LOG, cx).unwrap(), NO_CONSOLE_LOG);
        f.save(cx);

        assert_eq!(f.file().console_log, None);
    }

    #[gpui_kit::test]
    fn a_refused_value_is_named_beside_its_field_and_nothing_is_saved(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);

        f.type_into(SIZE_CAP, "lots", cx);
        f.type_into(STOP_DELAY, "601", cx);
        f.save(cx);

        assert_eq!(
            f.shown(SIZE_CAP_ERROR, cx).unwrap(),
            "Enter a size of 1 GB or more."
        );
        assert_eq!(
            f.shown(STOP_DELAY_ERROR, cx).unwrap(),
            "Enter a whole number of seconds, from 0 to 600."
        );
        assert_eq!(f.shown(SAVE_MESSAGE, cx), None);
        assert_eq!(f.file(), Settings::default());
        assert_eq!(f.applied(), []);

        // Mending one field clears what the last save said, and the save
        // goes through once both are mended.
        f.type_into(SIZE_CAP, "90", cx);
        assert_eq!(f.shown(SIZE_CAP_ERROR, cx), None);
        f.type_into(STOP_DELAY, "600", cx);
        f.save(cx);

        assert_eq!(f.file().max_size_gb, 90.0);
        assert_eq!(f.file().stop_delay_seconds, 600);
        assert_eq!(f.shown(STOP_DELAY_ERROR, cx), None);
    }

    #[gpui_kit::test]
    fn a_manual_reserve_over_half_the_disk_is_refused_beside_it(cx: &mut TestAppContext) {
        let saved = Settings {
            recordings_folder: Some("/videos".into()),
            retention_rule: RetentionRule::FillDisk,
            manual_reserve: true,
            ..Settings::default()
        };
        let f = Fixture::new(saved.clone(), cx);

        // The fixture's disk is 1000 GB.
        f.type_into(RESERVE, "501", cx);
        f.save(cx);

        assert_eq!(
            f.shown(RESERVE_ERROR, cx).unwrap(),
            "The reserve can be at most half the disk, 500 GB."
        );
        assert_eq!(f.file(), saved);
        assert_eq!(f.applied(), []);
    }

    #[gpui_kit::test]
    fn a_settings_file_that_cannot_be_written_is_reported_and_nothing_applies(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(Settings::default(), cx);
        // A folder where the file should be.
        fs::remove_file(&f.path).unwrap();
        fs::create_dir(&f.path).unwrap();

        f.type_into(STOP_DELAY, "30", cx);
        f.save(cx);

        let message = f.shown(SAVE_MESSAGE, cx).unwrap();
        assert!(
            message.starts_with("Could not save the settings:"),
            "{message}"
        );
        assert_eq!(f.applied(), []);
        assert_eq!(f.shown(STOP_DELAY, cx).unwrap(), "30", "the edit is kept");
    }

    #[gpui_kit::test]
    fn start_with_windows_shows_what_windows_holds_and_applies_when_flipped(
        cx: &mut TestAppContext,
    ) {
        let windows = Rc::new(FakeStartWithWindows::default());
        *windows.enabled.borrow_mut() = true;
        let f = Fixture::with(Settings::default(), windows, cx);
        assert!(f.checked(START_WITH_WINDOWS, cx));

        f.click(START_WITH_WINDOWS, cx);

        assert!(!*f.windows.enabled.borrow(), "applied without Save");
        assert!(!f.checked(START_WITH_WINDOWS, cx));
        assert_eq!(f.applied(), [], "it is not a setting in the file");
    }

    #[gpui_kit::test]
    fn a_start_with_windows_that_windows_refuses_stays_as_it_was(cx: &mut TestAppContext) {
        let windows = Rc::new(FakeStartWithWindows::default());
        *windows.fails.borrow_mut() = Some("Could not change the startup entry: denied".into());
        let f = Fixture::with(Settings::default(), windows, cx);

        f.click(START_WITH_WINDOWS, cx);

        assert!(!f.checked(START_WITH_WINDOWS, cx));
        assert_eq!(
            f.shown(START_WITH_WINDOWS_ERROR, cx).unwrap(),
            "Could not change the startup entry: denied"
        );
    }

    #[gpui_kit::test]
    fn fill_the_disk_shows_its_last_check_once_saved(cx: &mut TestAppContext) {
        let saved = Settings {
            recordings_folder: Some("/videos".into()),
            retention_rule: RetentionRule::FillDisk,
            ..Settings::default()
        };
        let f = Fixture::new(saved, cx);
        let status = Status {
            storage: Some(Storage {
                disk: "D:".into(),
                free_gb: 310,
                total_gb: 1000,
                reserve_gb: 42,
                automatic: true,
                short: false,
            }),
            ..Status::idle()
        };

        f.events.send_blocking(AppEvent::Status(status)).unwrap();
        cx.run_until_parked();

        assert_eq!(
            f.shown(STORAGE, cx).unwrap(),
            "D: 310 GB free, keeping 42 GB in reserve (automatic)"
        );
    }

    #[gpui_kit::test]
    fn the_audio_section_is_on_the_page_and_a_save_keeps_its_rows(cx: &mut TestAppContext) {
        let mut saved = Settings {
            recordings_folder: Some("D:/Videos".into()),
            ..Settings::default()
        };
        saved.sound.rows[1].muted = true;
        saved.sound.add_app("spotify.exe");
        let f = Fixture::new(saved.clone(), cx);

        let fifth_row = f.in_window(cx, |window, _| {
            let name = window.try_find((crate::pages::sound::NAME, 4usize))?;
            Some(name.value().unwrap_or_default().to_string())
        });
        assert_eq!(fifth_row.as_deref(), Some("spotify"));

        f.type_into(STOP_DELAY, "45", cx);
        f.save(cx);

        assert_eq!(f.file().stop_delay_seconds, 45);
        assert_eq!(f.file().sound, saved.sound);
    }

    // The library's usage and the rule's limit (#46).

    const MIB: u64 = 1024 * 1024;

    /// Writes a file of `mib` MiB under `root`, making its folder.
    fn video(root: &Path, name: &str, mib: u64) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(&path).unwrap().set_len(mib * MIB).unwrap();
        path
    }

    /// A library of 16 MiB: 4 the app recorded, 2 it recorded and the user
    /// kept, and 10 of the user's own.
    fn library(saved: Settings, cx: &mut TestAppContext) -> (Fixture, tempfile::TempDir) {
        use recorder_core::library::Kind;

        let videos = tempfile::tempdir().unwrap();
        let recording = video(
            videos.path(),
            "Deadlock/Deadlock 2026-12-09 20-00-00.mp4",
            4,
        );
        let kept = video(
            videos.path(),
            "Deadlock/Deadlock 2026-12-08 20-00-00.mp4",
            2,
        );
        video(videos.path(), "wedding.mp4", 10);
        let saved = Settings {
            recordings_folder: Some(text(videos.path())),
            ..saved
        };
        let f = Fixture::new(saved, cx);
        f.library.index(|index| {
            index.made(&recording, Kind::Recording);
            index.made(&kept, Kind::Recording);
            index.keep(&kept, true).unwrap();
        });
        // Coming back to the page measures the library again.
        f.in_window(cx, |window, cx| {
            open_page(crate::pages::status::PAGE, window, cx);
        });
        f.in_window(cx, |window, cx| open_page(PAGE, window, cx));
        (f, videos)
    }

    #[gpui_kit::test]
    fn the_page_says_how_much_the_library_uses_and_where_the_size_cap_is(cx: &mut TestAppContext) {
        let saved = Settings {
            max_size_gb: 1.0,
            ..Settings::default()
        };
        let (f, _videos) = library(saved, cx);

        assert_eq!(
            f.shown(USAGE, cx).unwrap(),
            "The library uses 16.0 MB. 2.0 MB of that is kept."
        );
        assert_eq!(
            f.shown(LIMIT, cx).unwrap(),
            "The size cap counts 4.0 MB: what the app recorded and you have not kept. Past \
             1.0 GB it deletes the oldest."
        );
    }

    #[gpui_kit::test]
    fn the_page_says_when_fill_the_disk_starts_deleting(cx: &mut TestAppContext) {
        let saved = Settings {
            retention_rule: RetentionRule::FillDisk,
            ..Settings::default()
        };
        let (f, _videos) = library(saved, cx);
        let limit = "Fill the disk may delete 4.0 MB: what the app recorded and you have not kept. \
                     It deletes the oldest when";
        assert_eq!(
            f.shown(LIMIT, cx).unwrap(),
            format!("{limit} the disk runs short of its free-space reserve.")
        );

        let status = Status {
            storage: Some(Storage {
                disk: "D:".into(),
                free_gb: 310,
                total_gb: 1000,
                reserve_gb: 42,
                automatic: true,
                short: false,
            }),
            ..Status::idle()
        };
        f.events.send_blocking(AppEvent::Status(status)).unwrap();
        cx.run_until_parked();

        assert_eq!(
            f.shown(LIMIT, cx).unwrap(),
            format!("{limit} D: has under 42 GB free.")
        );
    }

    #[gpui_kit::test]
    fn the_usage_follows_the_saved_recordings_folder(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), cx);
        assert_eq!(f.shown(USAGE, cx), None, "no folder, no library");

        let videos = f.dir.path().join("videos");
        video(&videos, "Hollow Mole/session.mp4", 3);
        f.choose(CHOOSE_FOLDER, &videos, cx);
        assert_eq!(f.shown(USAGE, cx), None, "not saved yet");
        f.save(cx);

        assert_eq!(
            f.shown(USAGE, cx).unwrap(),
            "The library uses 3.0 MB. Nothing in it is kept."
        );
    }
}
