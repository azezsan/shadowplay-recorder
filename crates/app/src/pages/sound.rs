//! The Audio section: the sound rows a recording holds.
//!
//! Each row is one thing to record, with a name, a level from 0 to 200% and
//! a mute. The four standard rows are always there; a row for an app or for
//! a recording device can be added and removed. Unlike the rest of the
//! settings, a change here is saved and sent to the engine at once, so a
//! level or a mute is heard in the recording that is running. A level is
//! applied when the slider is let go.
//!
//! The rules about the rows are the core's (`recorder_core::sound`). The
//! section is shown at the end of the settings page.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, SharedString, Subscription, Window, div, px};
use recorder_core::platform;
use recorder_core::settings::Draft;
use recorder_core::sound::{MOST_LEVEL, SoundDevice, SoundSettings, SoundSource};

use crate::settings::{SaveError, SettingsStore};

/// The section's name, and the page's if it is given a tab of its own.
pub const PAGE: &str = "Audio";

// Element ids. A row's controls are its id with the row's place, from 0.
pub const NAME: &str = "sound-name";
pub const LEVEL: &str = "sound-level";
pub const LEVEL_SLIDER: &str = "sound-level-slider";
pub const TRACK: &str = "sound-track";
pub const MUTE: &str = "sound-mute";
pub const REMOVE: &str = "sound-remove";
pub const NEW_APP: &str = "sound-new-app";
pub const ADD_APP: &str = "sound-add-app";
/// With the device's place among those that can be added.
pub const ADD_DEVICE: &str = "sound-add-device";
pub const FIND_DEVICES: &str = "sound-find-devices";
pub const NOISE: &str = "sound-remove-noise";
pub const PROBLEM: &str = "sound-problem";

pub const MIX_ONLY: &str = "Full mix only";

/// How far one press of an arrow key moves a level, in percent.
const LEVEL_STEP: f32 = 5.0;

/// Where the recording devices come from. Set in tests; without it they
/// are the ones Windows lists.
#[derive(Clone, Copy)]
pub struct SoundDevices(pub fn() -> Vec<SoundDevice>);

impl Global for SoundDevices {}

fn devices(cx: &App) -> Vec<SoundDevice> {
    match cx.try_global::<SoundDevices>() {
        Some(source) => (source.0)(),
        None => platform::microphones(),
    }
}

pub struct SoundPage {
    store: Entity<SettingsStore>,
    /// One for each saved row, in order.
    rows: Vec<RowControls>,
    new_app: Entity<InputState>,
    devices: Vec<SoundDevice>,
    /// Why the last change was not saved.
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

/// The controls of one row that hold state of their own.
struct RowControls {
    source: SoundSource,
    name: Entity<InputState>,
    level: Entity<SliderState>,
    _subscriptions: [Subscription; 2],
}

impl SoundPage {
    pub fn new(store: Entity<SettingsStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_app = cx.new(|cx| InputState::new(window, cx).placeholder("spotify.exe"));
        let _subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&new_app, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_app(window, cx);
                }
            }),
        ];
        let mut page = Self {
            store,
            rows: Vec::new(),
            new_app,
            devices: devices(cx),
            problem: None,
            _subscriptions,
        };
        page.follow_rows(window, cx);
        page
    }

    fn saved(&self, cx: &App) -> SoundSettings {
        self.store.read(cx).saved.sound.clone()
    }

    /// Makes the rows' controls those of the saved rows. Controls are made
    /// again only when a row was added or removed, so typing is not
    /// disturbed by a save.
    fn follow_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.saved(cx);
        let same = self.rows.len() == saved.rows.len()
            && self
                .rows
                .iter()
                .zip(&saved.rows)
                .all(|(c, r)| c.source == r.source);
        if same {
            return;
        }
        self.rows = saved
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let name = cx.new(|cx| InputState::new(window, cx).default_value(row.name.clone()));
                let level = cx.new(|_| {
                    SliderState::new()
                        .min(0.0)
                        .max(f32::from(MOST_LEVEL))
                        .step(LEVEL_STEP)
                        .default_value(f32::from(row.level))
                });
                let _subscriptions = [
                    cx.subscribe_in(&name, window, move |this, _, event, window, cx| {
                        if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                            this.rename(index, window, cx);
                        }
                    }),
                    cx.subscribe(&level, move |this, _, event, cx| match event {
                        // The number beside the slider follows the drag.
                        SliderEvent::Change(_) => cx.notify(),
                        SliderEvent::Release(value) => {
                            let level = value.end().round().clamp(0.0, f32::from(MOST_LEVEL));
                            this.change(cx, |sound| sound.rows[index].level = level as u16);
                        }
                    }),
                ];
                RowControls {
                    source: row.source.clone(),
                    name,
                    level,
                    _subscriptions,
                }
            })
            .collect();
    }

    /// Saves the sound rows with `change` made to them, which also sends
    /// them to the engine. The other settings are saved as they were.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut SoundSettings)) {
        let saved = self.store.read(cx).saved.clone();
        let mut draft = Draft::of(&saved);
        change(&mut draft.sound);
        draft.sound = draft.sound.normalized();
        if draft.sound == saved.sound {
            return;
        }
        let result = self.store.update(cx, |store, cx| store.save(&draft, cx));
        self.problem = match result {
            Ok(()) => None,
            Err(SaveError::Failed(message)) => Some(message.into()),
            // Another setting, saved earlier, is refused now.
            Err(SaveError::Refused(refusals)) => {
                let first = refusals.into_iter().next();
                Some(first.map(|r| r.message).unwrap_or_default().into())
            }
        };
        cx.notify();
    }

    fn rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.rows.get(index).map(|row| row.name.clone()) else {
            return;
        };
        let typed = input.read(cx).value().to_string();
        self.change(cx, |sound| sound.rows[index].name = typed);
        // A name left empty goes back to the row's usual one.
        let name = self.saved(cx).rows.get(index).map(|row| row.name.clone());
        if let Some(name) = name
            && name != input.read(cx).value().as_ref()
        {
            input.update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    fn add_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.new_app.read(cx).value().to_string();
        self.change(cx, |sound| {
            sound.add_app(&typed);
        });
        self.new_app
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// The devices that have no row yet.
    fn devices_to_add(&self, cx: &App) -> Vec<SoundDevice> {
        let saved = self.saved(cx);
        let has_row = |device: &SoundDevice| {
            saved
                .rows
                .iter()
                .any(|row| matches!(&row.source, SoundSource::Device { id } if *id == device.id))
        };
        self.devices
            .iter()
            .filter(|device| !has_row(device))
            .cloned()
            .collect()
    }
}

impl Render for SoundPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_rows(window, cx);
        let saved = self.saved(cx);
        let muted_text = cx.theme().muted_foreground;

        let rows = saved
            .rows
            .iter()
            .zip(&self.rows)
            .enumerate()
            .map(|(index, (row, controls))| {
                let track = match saved.track_of(index) {
                    Some(track) => format!("Track {track}"),
                    None => MIX_ONLY.to_string(),
                };
                let level = controls.level.read(cx).value().end().round();
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&controls.name).id((NAME, index))),
                            )
                            .child(
                                Label::new(track)
                                    .id((TRACK, index))
                                    .text_sm()
                                    .text_color(muted_text),
                            )
                            .child(
                                Switch::new((MUTE, index))
                                    .label("Mute")
                                    .checked(row.muted)
                                    .on_change(cx.listener(move |this, muted: &bool, _, cx| {
                                        let muted = *muted;
                                        this.change(cx, |sound| sound.rows[index].muted = muted);
                                    })),
                            )
                            .when(row.source.is_added(), |line| {
                                line.child(
                                    Button::new((REMOVE, index))
                                        .ghost()
                                        .small()
                                        .label("Remove")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.change(cx, |sound| {
                                                sound.remove(index);
                                            });
                                        })),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(
                                div()
                                    .id((LEVEL_SLIDER, index))
                                    .test_support()
                                    .flex_1()
                                    .child(Slider::new(&controls.level).disabled(row.muted)),
                            )
                            .child(div().w(px(48.)).child(
                                Label::new(format!("{level}%")).id((LEVEL, index)).text_sm(),
                            )),
                    )
            });

        let add_app = h_flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.new_app).id(NEW_APP)),
            )
            .child(
                Button::new(ADD_APP)
                    .outline()
                    .label("Add app")
                    .on_click(cx.listener(|this, _, window, cx| this.add_app(window, cx))),
            );

        let to_add = self.devices_to_add(cx);
        let add_devices = v_flex()
            .gap_2()
            .children(to_add.into_iter().enumerate().map(|(place, device)| {
                let label = format!("Add {}", device.name);
                Button::new((ADD_DEVICE, place))
                    .outline()
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(cx, |sound| {
                            sound.add_device(&device);
                        });
                    }))
            }))
            .child(
                Button::new(FIND_DEVICES)
                    .ghost()
                    .small()
                    .label("Look for devices again")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.devices = devices(cx);
                        cx.notify();
                    })),
            );

        let noise = Switch::new(NOISE)
            .label("Remove background noise from the microphone")
            .checked(saved.remove_microphone_noise)
            .on_change(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change(cx, |sound| sound.remove_microphone_noise = on);
            }));

        let hint = |text: &'static str| div().text_sm().text_color(muted_text).child(text);
        v_flex()
            .gap_3()
            .child(div().text_sm().font_medium().child(PAGE))
            .child(hint(
                "Track 1 of a recording is the full mix. Each of the first five rows also \
                 gets a track of its own, named after the row. Changes apply right away.",
            ))
            .children(rows)
            .children(self.problem.clone().map(|problem| {
                Label::new(problem)
                    .id(PROBLEM)
                    .text_sm()
                    .text_color(cx.theme().danger)
            }))
            .child(noise)
            .child(hint(
                "Add an app by the name of its program, to record its sound in a row of its own.",
            ))
            .child(add_app)
            .child(hint("A second microphone or another recording device:"))
            .child(add_devices)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ElementId, TestAppContext, WindowOptions};
    use recorder_core::settings::Settings;
    use recorder_core::sound::SoundRow;

    use super::*;
    use crate::engine::EngineRequest;

    /// The section alone in a window, with a settings file in a temp
    /// folder and the far end of what the engine thread would hear.
    struct Fixture {
        store: Entity<SettingsStore>,
        engine: Receiver<EngineRequest>,
        _dir: tempfile::TempDir,
    }

    fn two_devices() -> Vec<SoundDevice> {
        let device = |id: &str, name: &str| SoundDevice {
            id: id.into(),
            name: name.into(),
            is_default: false,
            enumerator: "USB".into(),
        };
        vec![
            device("{yeti}", "Microphone (Yeti)"),
            device("{line-in}", "Line In (Scarlett)"),
        ]
    }

    impl Fixture {
        fn new(sound: SoundSettings, cx: &mut TestAppContext) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            let saved = Settings {
                sound,
                ..Settings::default()
            };
            saved.save(&path).unwrap();
            let (requests, engine) = mpsc::channel();
            let store = cx.update(|cx| {
                gpui_kit::init(cx);
                cx.set_global(SoundDevices(two_devices));
                cx.new(|_| SettingsStore {
                    path: Some(path),
                    engine: Some(requests),
                    ..SettingsStore::detached(saved)
                })
            });
            cx.update(|cx| {
                let store = store.clone();
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| SoundPage::new(store, window, cx))
                })
                .detach();
            });
            cx.run_until_parked();
            Self {
                store,
                engine,
                _dir: dir,
            }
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

        fn click(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) {
            self.in_window(cx, |window, cx| window.click(id, cx));
        }

        fn type_into(&self, id: impl Into<ElementId>, text: &str, cx: &mut TestAppContext) {
            self.in_window(cx, |window, cx| {
                window.click(id, cx);
                window.press("secondary-a", cx);
                window.press("backspace", cx);
                window.input(text, cx);
            });
        }

        fn press(&self, key: &str, cx: &mut TestAppContext) {
            self.in_window(cx, |window, cx| window.press(key, cx));
        }

        fn shown(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> Option<String> {
            self.in_window(cx, |window, _| {
                window
                    .try_find(id)
                    .map(|element| element.value().unwrap_or_default().to_string())
            })
        }

        fn checked(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
            self.in_window(cx, |window, _| window.find(id).checked().unwrap())
        }

        /// The sound rows as saved.
        fn saved(&self, cx: &mut TestAppContext) -> SoundSettings {
            let store = self.store.clone();
            let (saved, path) = cx.update(|cx| {
                let store = store.read(cx);
                (store.saved.sound.clone(), store.path.clone().unwrap())
            });
            assert_eq!(Settings::load(&path).sound, saved, "the file has them too");
            saved
        }

        /// The sound rows the engine thread was handed, oldest first.
        fn applied(&self) -> Vec<SoundSettings> {
            self.engine
                .try_iter()
                .filter_map(|request| match request {
                    EngineRequest::ApplySettings(settings) => Some(settings.sound),
                    _ => None,
                })
                .collect()
        }
    }

    #[gpui_kit::test]
    fn the_four_standard_rows_are_shown_with_their_tracks(cx: &mut TestAppContext) {
        let f = Fixture::new(SoundSettings::default(), cx);

        let names: Vec<_> = (0..4usize)
            .map(|row| f.shown((NAME, row), cx).unwrap())
            .collect();
        assert_eq!(names, ["Microphone", "Game", "Voice chat", "Other sounds"]);
        let tracks: Vec<_> = (0..4usize)
            .map(|row| f.shown((TRACK, row), cx).unwrap())
            .collect();
        assert_eq!(tracks, ["Track 2", "Track 3", "Track 4", "Track 5"]);
        assert_eq!(f.shown((LEVEL, 1usize), cx).as_deref(), Some("100%"));
        assert!(!f.checked((MUTE, 1usize), cx));
        assert_eq!(f.shown((REMOVE, 0usize), cx), None, "a standard row stays");
    }

    #[gpui_kit::test]
    fn a_mute_is_saved_and_reaches_the_engine_at_once(cx: &mut TestAppContext) {
        let f = Fixture::new(SoundSettings::default(), cx);

        f.click((MUTE, 2usize), cx);

        assert!(f.checked((MUTE, 2usize), cx));
        let saved = f.saved(cx);
        assert!(saved.rows[2].muted);
        assert_eq!(f.applied(), [saved]);
    }

    #[gpui_kit::test]
    fn a_level_is_set_with_the_slider_and_the_keys(cx: &mut TestAppContext) {
        let mut sound = SoundSettings::default();
        sound.rows[1].level = 40;
        let f = Fixture::new(sound, cx);
        assert_eq!(f.shown((LEVEL, 1usize), cx).as_deref(), Some("40%"));

        // The middle of a slider from 0 to 200.
        f.click((LEVEL_SLIDER, 1usize), cx);

        assert_eq!(f.shown((LEVEL, 1usize), cx).as_deref(), Some("100%"));
        assert_eq!(f.saved(cx).rows[1].level, 100);

        f.press("right", cx);
        f.press("end", cx);

        assert_eq!(f.shown((LEVEL, 1usize), cx).as_deref(), Some("200%"));
        let levels: Vec<_> = f.applied().iter().map(|s| s.rows[1].level).collect();
        assert_eq!(levels, [100, 105, 200]);
    }

    #[gpui_kit::test]
    fn a_row_is_renamed_when_its_name_is_left(cx: &mut TestAppContext) {
        let f = Fixture::new(SoundSettings::default(), cx);

        f.type_into((NAME, 1usize), "Deadlock", cx);
        assert_eq!(f.saved(cx).rows[1].name, "Game", "not while typing");
        f.press("enter", cx);

        assert_eq!(f.saved(cx).rows[1].name, "Deadlock");
        assert_eq!(f.saved(cx).track_names()[2], "Deadlock");
    }

    #[gpui_kit::test]
    fn a_name_left_empty_goes_back_to_the_row_s_usual_one(cx: &mut TestAppContext) {
        let mut sound = SoundSettings::default();
        sound.rows[1].name = "Deadlock".into();
        let f = Fixture::new(sound, cx);

        f.type_into((NAME, 1usize), "", cx);
        f.press("enter", cx);

        assert_eq!(f.saved(cx).rows[1].name, "Game");
        assert_eq!(f.shown((NAME, 1usize), cx).as_deref(), Some("Game"));
    }

    #[gpui_kit::test]
    fn an_app_is_added_as_a_row_and_can_be_removed_again(cx: &mut TestAppContext) {
        let f = Fixture::new(SoundSettings::default(), cx);

        f.type_into(NEW_APP, "Spotify", cx);
        f.click(ADD_APP, cx);

        let saved = f.saved(cx);
        assert_eq!(
            saved.rows[4].source,
            SoundSource::App {
                exe: "spotify.exe".into()
            }
        );
        assert_eq!(f.shown((NAME, 4usize), cx).as_deref(), Some("spotify"));
        assert_eq!(f.shown((TRACK, 4usize), cx).as_deref(), Some("Track 6"));
        assert_eq!(
            f.shown(NEW_APP, cx).as_deref(),
            Some(""),
            "ready for another"
        );

        f.click((REMOVE, 4usize), cx);

        assert_eq!(f.saved(cx), SoundSettings::default());
        assert_eq!(f.shown((NAME, 4usize), cx), None);
    }

    #[gpui_kit::test]
    fn a_sixth_row_is_said_to_be_in_the_full_mix_only(cx: &mut TestAppContext) {
        let mut sound = SoundSettings::default();
        sound.add_app("spotify.exe");
        sound.add_app("chrome.exe");
        let f = Fixture::new(sound, cx);

        assert_eq!(f.shown((TRACK, 4usize), cx).as_deref(), Some("Track 6"));
        assert_eq!(f.shown((TRACK, 5usize), cx).as_deref(), Some(MIX_ONLY));
    }

    #[gpui_kit::test]
    fn a_recording_device_is_added_under_its_name_and_offered_once(cx: &mut TestAppContext) {
        let f = Fixture::new(SoundSettings::default(), cx);

        f.click((ADD_DEVICE, 1usize), cx);

        let saved = f.saved(cx);
        assert_eq!(
            saved.rows[4],
            SoundRow {
                name: "Line In (Scarlett)".into(),
                ..SoundRow::new(SoundSource::Device {
                    id: "{line-in}".into()
                })
            }
        );
        // Only the other device is still on offer.
        assert!(f.shown((ADD_DEVICE, 0usize), cx).is_some());
        assert_eq!(f.shown((ADD_DEVICE, 1usize), cx), None);
    }

    #[gpui_kit::test]
    fn the_noise_switch_is_saved_and_reaches_the_engine(cx: &mut TestAppContext) {
        let f = Fixture::new(SoundSettings::default(), cx);
        assert!(!f.checked(NOISE, cx));

        f.click(NOISE, cx);

        assert!(f.checked(NOISE, cx));
        assert!(f.saved(cx).remove_microphone_noise);
        assert!(f.applied()[0].remove_microphone_noise);
    }

    #[gpui_kit::test]
    fn a_change_that_cannot_be_saved_says_why_and_changes_nothing(cx: &mut TestAppContext) {
        let f = Fixture::new(SoundSettings::default(), cx);
        f.store.update(cx, |store, _| store.path = None);

        f.click((MUTE, 0usize), cx);

        assert_eq!(
            f.shown(PROBLEM, cx).as_deref(),
            Some("The app has no folder to keep its settings in.")
        );
        assert!(!f.checked((MUTE, 0usize), cx));
        assert!(f.applied().is_empty());
    }
}
