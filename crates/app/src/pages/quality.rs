//! The Quality page: how recordings look and how big they are. A level, a
//! codec, a resolution and a frame rate, edited as a draft and saved with
//! one button, like the settings page.
//!
//! The page only offers what the core's rules allow (`recorder_core::quality`):
//! no resolution above the screen's, and a warning for a frame rate the
//! screen does not show. It also says what the choice comes to on this
//! screen, in the core's own numbers. A saved change is used from the next
//! recording; the built-in recorder sees to that.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, Window, div, px};
use recorder_core::quality::{Codec, FRAME_RATES, Level, Resolution, Screen, above_refresh_rate};
use recorder_core::settings::{Draft, Field, QualityDraft, Refusal, Settings};

use crate::settings::{SaveError, SettingsStore};

/// Shown on the page's tab.
pub const PAGE: &str = "Quality";

// Element ids. Each choice is a radio with an id of its own, below.
pub const CUSTOM_QUALITY: &str = "custom-quality";
pub const CUSTOM_QUALITY_ERROR: &str = "custom-quality-error";
pub const CUSTOM_TOP: &str = "custom-top-bitrate";
pub const CUSTOM_TOP_ERROR: &str = "custom-top-bitrate-error";
/// Shown while the frame rate chosen is above the screen's.
pub const FRAME_RATE_WARNING: &str = "frame-rate-warning";
/// What the choice comes to on this screen.
pub const SUMMARY: &str = "quality-summary";
pub const SAVE: &str = "save-quality";
/// What the last save came to, beside the save button.
pub const SAVE_MESSAGE: &str = "save-quality-message";

pub const SAVED: &str = "Saved. Used from the next recording.";

// HDR recordings (#88).
pub const HDR: &str = "hdr";
/// Shown while HDR is on with a codec that cannot hold it.
pub const HDR_WARNING: &str = "hdr-warning";

pub fn level_id(level: Level) -> &'static str {
    match level {
        Level::Light => "level-light",
        Level::Balanced => "level-balanced",
        Level::High => "level-high",
        Level::Ultra => "level-ultra",
        Level::Custom => "level-custom",
    }
}

pub fn codec_id(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "codec-h264",
        Codec::Hevc => "codec-hevc",
        Codec::Av1 => "codec-av1",
    }
}

pub fn resolution_id(resolution: Resolution) -> &'static str {
    match resolution {
        Resolution::Native => "resolution-native",
        Resolution::P2160 => "resolution-2160",
        Resolution::P1440 => "resolution-1440",
        Resolution::P1080 => "resolution-1080",
        Resolution::P720 => "resolution-720",
    }
}

/// The id of a frame rate's radio. Only the rates in `FRAME_RATES` have one.
pub fn frame_rate_id(frames_per_second: u32) -> &'static str {
    match frames_per_second {
        30 => "frame-rate-30",
        60 => "frame-rate-60",
        90 => "frame-rate-90",
        120 => "frame-rate-120",
        144 => "frame-rate-144",
        165 => "frame-rate-165",
        _ => "frame-rate-240",
    }
}

pub struct QualityPage {
    store: Entity<SettingsStore>,
    // What the controls show. Together they are the draft.
    level: Level,
    codec: Codec,
    resolution: Resolution,
    frames_per_second: u32,
    custom_quality: Entity<InputState>,
    custom_top_mbps: Entity<InputState>,
    hdr: bool,
    /// The core's refusals from the last save.
    refusals: Vec<Refusal>,
    /// What the last save came to, and whether that is an error.
    message: Option<(SharedString, bool)>,
    _subscriptions: Vec<Subscription>,
}

impl QualityPage {
    pub fn new(store: Entity<SettingsStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = QualityDraft::of(&store.read(cx).saved.quality);
        let mut input = |text: &str| cx.new(|cx| InputState::new(window, cx).default_value(text));
        let custom_quality = input(&draft.custom_quality);
        let custom_top_mbps = input(&draft.custom_top_mbps);
        let _subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&custom_quality, Self::on_typed),
            cx.subscribe(&custom_top_mbps, Self::on_typed),
        ];
        Self {
            store,
            level: draft.level,
            codec: draft.codec,
            resolution: draft.resolution,
            frames_per_second: draft.frames_per_second,
            custom_quality,
            custom_top_mbps,
            hdr: draft.hdr,
            refusals: Vec::new(),
            message: None,
            _subscriptions,
        }
    }

    /// What the controls hold now.
    fn draft(&self, cx: &Context<Self>) -> QualityDraft {
        let typed = |input: &Entity<InputState>| input.read(cx).value().to_string();
        QualityDraft {
            level: self.level,
            codec: self.codec,
            resolution: self.resolution,
            frames_per_second: self.frames_per_second,
            custom_quality: typed(&self.custom_quality),
            custom_top_mbps: typed(&self.custom_top_mbps),
            hdr: self.hdr,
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

    /// Saves the quality and nothing else: the other settings stay as they
    /// were last saved, whatever the settings page holds unsaved.
    fn save(&mut self, cx: &mut Context<Self>) {
        let draft = Draft {
            quality: self.draft(cx),
            ..Draft::of(&self.store.read(cx).saved)
        };
        let saved = self.store.update(cx, |store, cx| store.save(&draft, cx));
        self.refusals.clear();
        match saved {
            Ok(()) => self.message = Some((SAVED.into(), false)),
            Err(SaveError::Refused(refusals)) => {
                self.refusals = refusals;
                self.message = None;
            }
            Err(SaveError::Failed(message)) => self.message = Some((message.into(), true)),
        }
        cx.notify();
    }

    fn refusal(&self, field: Field) -> Option<SharedString> {
        self.refusals
            .iter()
            .find(|refusal| refusal.field == field)
            .map(|refusal| refusal.message.clone().into())
    }

    /// What the draft comes to on `screen`, in words. `None` while Custom's
    /// numbers cannot be read.
    fn summary(&self, screen: Option<Screen>, cx: &Context<Self>) -> Option<String> {
        let draft = Draft {
            quality: self.draft(cx),
            ..Draft::of(&self.store.read(cx).saved)
        };
        let quality = draft.check(&Settings::default(), |_| None).ok()?.quality;
        let screen = screen.unwrap_or(Screen::ASSUMED);
        let (width, height) = screen.size_at(quality.resolution.height_on(screen));
        let rate = quality.rate((width, height), quality.frames_per_second, quality.codec);
        Some(format!(
            "{width}×{height} at {} frames a second in {}: {} Mbps at most, about {} GB an hour \
             at most.",
            quality.frames_per_second,
            quality.codec.name(),
            rate.top_kbps.div_ceil(1000),
            // Kilobits a second to gigabytes an hour.
            (u64::from(rate.top_kbps) * 3600 / 8).div_ceil(1_000_000),
        ))
    }
}

fn title(text: &'static str) -> impl IntoElement {
    div().text_sm().font_medium().child(text)
}

/// A line of explanation under a control.
fn hint(text: &'static str, cx: &Context<QualityPage>) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// A message under the field it concerns.
fn error(
    id: &'static str,
    message: Option<SharedString>,
    cx: &Context<QualityPage>,
) -> Option<impl IntoElement + use<>> {
    message.map(|message| {
        Label::new(message)
            .id(id)
            .text_sm()
            .text_color(cx.theme().danger)
    })
}

impl Render for QualityPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let screen = (store.screen)();
        let dirty = self.draft(cx) != QualityDraft::of(&store.saved.quality);
        let custom = self.level == Level::Custom;

        let level = v_flex()
            .gap_2()
            .child(title("Quality"))
            .child(
                RadioGroup::horizontal("quality-level")
                    .selected_index(Level::ALL.iter().position(|level| *level == self.level))
                    .children(
                        Level::ALL.map(|level| Radio::new(level_id(level)).label(level.name())),
                    )
                    .on_change(cx.listener(|this, chosen: &usize, _, cx| {
                        this.level = Level::ALL[*chosen];
                        this.edited(cx);
                    })),
            )
            .child(hint(
                "Light makes the smallest files, Ultra the sharpest picture.",
                cx,
            ))
            .when(custom, |section| {
                section.child(
                    h_flex()
                        .gap_6()
                        .items_start()
                        .child(
                            v_flex()
                                .gap_2()
                                .child(title("Quality value (12 is sharpest, 45 smallest)"))
                                .child(
                                    div()
                                        .w(px(160.))
                                        .child(Input::new(&self.custom_quality).id(CUSTOM_QUALITY)),
                                )
                                .children(error(
                                    CUSTOM_QUALITY_ERROR,
                                    self.refusal(Field::CustomQuality),
                                    cx,
                                )),
                        )
                        .child(
                            v_flex()
                                .gap_2()
                                .child(title("Top bitrate (Mbps)"))
                                .child(
                                    div()
                                        .w(px(160.))
                                        .child(Input::new(&self.custom_top_mbps).id(CUSTOM_TOP)),
                                )
                                .children(error(
                                    CUSTOM_TOP_ERROR,
                                    self.refusal(Field::CustomTopMbps),
                                    cx,
                                )),
                        ),
                )
            });

        let codec = v_flex()
            .gap_2()
            .child(title("Codec"))
            .child(
                RadioGroup::horizontal("quality-codec")
                    .selected_index(Codec::ALL.iter().position(|codec| *codec == self.codec))
                    .children(
                        Codec::ALL.map(|codec| Radio::new(codec_id(codec)).label(codec.name())),
                    )
                    .on_change(cx.listener(|this, chosen: &usize, _, cx| {
                        this.codec = Codec::ALL[*chosen];
                        this.edited(cx);
                    })),
            )
            .child(hint(
                "H.264 plays everywhere. HEVC and AV1 make smaller files; a graphics card that \
                 cannot encode the one chosen records H.264.",
                cx,
            ));

        // Never larger than the screen: only Native and what is below it.
        let resolutions = Resolution::choices(screen);
        let chosen_resolution = resolutions
            .iter()
            .position(|resolution| *resolution == self.resolution)
            // One saved for a larger screen records at this screen's size.
            .unwrap_or(0);
        let resolution = v_flex().gap_2().child(title("Resolution")).child(
            RadioGroup::horizontal("quality-resolution")
                .selected_index(Some(chosen_resolution))
                .children(resolutions.iter().map(|resolution| {
                    Radio::new(resolution_id(*resolution)).label(resolution.name())
                }))
                .on_change(cx.listener(move |this, chosen: &usize, _, cx| {
                    this.resolution = resolutions[*chosen];
                    this.edited(cx);
                })),
        );

        let frame_rate = v_flex()
            .gap_2()
            .child(title("Frames a second"))
            .child(
                RadioGroup::horizontal("quality-frame-rate")
                    .selected_index(
                        FRAME_RATES
                            .iter()
                            .position(|rate| *rate == self.frames_per_second),
                    )
                    .children(
                        FRAME_RATES
                            .map(|rate| Radio::new(frame_rate_id(rate)).label(rate.to_string())),
                    )
                    .on_change(cx.listener(|this, chosen: &usize, _, cx| {
                        this.frames_per_second = FRAME_RATES[*chosen];
                        this.edited(cx);
                    })),
            )
            .children(
                screen
                    .filter(|_| above_refresh_rate(self.frames_per_second, screen))
                    .map(|screen| {
                        Label::new(format!(
                            "Your screen shows {} frames a second. Recording {} makes bigger \
                             files with nothing more to see.",
                            screen.refresh, self.frames_per_second
                        ))
                        .id(FRAME_RATE_WARNING)
                        .text_sm()
                        .text_color(cx.theme().warning)
                    }),
            );

        // HDR recordings (#88).
        let hdr = v_flex()
            .gap_2()
            .child(title("HDR"))
            .child(
                Switch::new(HDR)
                    .label("Keep the game's brightness on an HDR screen")
                    .checked(self.hdr)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.hdr = *checked;
                        this.edited(cx);
                    })),
            )
            .child(hint(
                "Recordings are HDR10 while the screen is in Windows HDR, in HEVC or AV1. \
                 Otherwise they are made as usual, and the Status page says so.",
                cx,
            ))
            .children((self.hdr && !self.codec.holds_hdr()).then(|| {
                Label::new(format!(
                    "{} cannot hold HDR, so recordings are made without it. Choose HEVC or AV1 \
                     to keep the game's brightness.",
                    self.codec.name()
                ))
                .id(HDR_WARNING)
                .text_sm()
                .text_color(cx.theme().warning)
            }));

        let summary = self
            .summary(screen, cx)
            .map(|summary| Label::new(summary).id(SUMMARY).text_sm());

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
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            );

        // The fields scroll; the save button stays in reach below them.
        v_flex()
            .size_full()
            .child(
                div()
                    .id("quality-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .gap_5()
                            .p_6()
                            .child(level)
                            .child(codec)
                            .child(resolution)
                            .child(frame_rate)
                            .child(hdr)
                            .children(summary)
                            .child(hint(
                                "A change is used from the next recording. One in progress \
                                 keeps the quality it began with.",
                                cx,
                            )),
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
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::mpsc::{self, Receiver};

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{App, TestAppContext, WindowOptions};

    use super::*;
    use crate::engine::EngineRequest;
    use crate::settings::testing::FakeStartWithWindows;
    use recorder_core::quality::Quality;

    const QHD_165: fn() -> Option<Screen> = || {
        Some(Screen {
            width: 2560,
            height: 1440,
            refresh: 165,
        })
    };
    const FULL_HD_60: fn() -> Option<Screen> = || {
        Some(Screen {
            width: 1920,
            height: 1080,
            refresh: 60,
        })
    };

    /// The page alone in a window, with a settings file in a temp folder
    /// and the far end of what the engine thread would hear.
    struct Fixture {
        path: PathBuf,
        engine: Receiver<EngineRequest>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new(saved: Settings, screen: fn() -> Option<Screen>, cx: &mut TestAppContext) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.json");
            saved.save(&path).unwrap();
            let (requests, engine) = mpsc::channel();
            let store = SettingsStore {
                saved,
                path: Some(path.clone()),
                engine: Some(requests),
                disk_total: |_| None,
                start_with_windows: Rc::new(FakeStartWithWindows::default()),
                screen,
            };
            cx.update(|cx| {
                gpui_kit::init(cx);
                let store = cx.new(|_| store);
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| QualityPage::new(store, window, cx))
                })
                .detach();
            });
            cx.run_until_parked();
            Self {
                path,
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
            self.in_window(cx, |window, _| {
                window
                    .try_find(id)
                    .map(|element| element.value().unwrap_or_default().to_string())
            })
        }

        fn offered(&self, id: &'static str, cx: &mut TestAppContext) -> bool {
            self.in_window(cx, |window, _| window.try_find(id).is_some())
        }

        fn checked(&self, id: &'static str, cx: &mut TestAppContext) -> bool {
            self.in_window(cx, |window, _| window.find(id).checked().unwrap())
        }

        fn file(&self) -> Quality {
            Settings::load(&self.path).quality
        }

        /// The quality the engine thread was handed, oldest first.
        fn applied(&self) -> Vec<Quality> {
            self.engine
                .try_iter()
                .filter_map(|request| match request {
                    EngineRequest::ApplySettings(settings) => Some(settings.quality),
                    _ => None,
                })
                .collect()
        }
    }

    #[gpui_kit::test]
    fn the_page_offers_the_levels_the_codecs_and_the_frame_rates(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);

        for level in Level::ALL {
            assert!(f.offered(level_id(level), cx), "{level:?}");
        }
        for codec in Codec::ALL {
            assert!(f.offered(codec_id(codec), cx), "{codec:?}");
        }
        for rate in FRAME_RATES {
            assert!(f.offered(frame_rate_id(rate), cx), "{rate}");
        }
        // A new install's choices are the ones shown.
        assert!(f.checked(level_id(Level::Balanced), cx));
        assert!(f.checked(codec_id(Codec::H264), cx));
        assert!(f.checked(resolution_id(Resolution::Native), cx));
        assert!(f.checked(frame_rate_id(60), cx));
    }

    #[gpui_kit::test]
    fn no_resolution_larger_than_the_screen_is_offered(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);

        assert!(f.offered(resolution_id(Resolution::Native), cx));
        assert!(f.offered(resolution_id(Resolution::P1080), cx));
        assert!(f.offered(resolution_id(Resolution::P720), cx));
        assert!(!f.offered(resolution_id(Resolution::P1440), cx));
        assert!(!f.offered(resolution_id(Resolution::P2160), cx));
    }

    #[gpui_kit::test]
    fn a_resolution_saved_for_a_larger_screen_shows_as_native(cx: &mut TestAppContext) {
        let saved = Settings {
            quality: Quality {
                resolution: Resolution::P1440,
                ..Quality::default()
            },
            ..Settings::default()
        };
        let f = Fixture::new(saved, FULL_HD_60, cx);

        assert!(f.checked(resolution_id(Resolution::Native), cx));
        assert_eq!(
            f.shown(SUMMARY, cx).as_deref(),
            Some(
                "1920×1080 at 60 frames a second in H.264: 25 Mbps at most, about 11 GB an hour \
                 at most."
            )
        );
    }

    #[gpui_kit::test]
    fn the_choices_are_saved_and_reach_the_engine(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);

        f.click(level_id(Level::High), cx);
        f.click(codec_id(Codec::Hevc), cx);
        f.click(resolution_id(Resolution::P1080), cx);
        f.click(frame_rate_id(120), cx);
        // Nothing is written until Save.
        assert_eq!(f.file(), Quality::default());
        f.click(SAVE, cx);

        let chosen = Quality {
            level: Level::High,
            codec: Codec::Hevc,
            resolution: Resolution::P1080,
            frames_per_second: 120,
            ..Quality::default()
        };
        assert_eq!(f.file(), chosen);
        assert_eq!(f.applied(), [chosen]);
        assert_eq!(f.shown(SAVE_MESSAGE, cx).as_deref(), Some(SAVED));
    }

    #[gpui_kit::test]
    fn saving_the_quality_leaves_the_other_settings_alone(cx: &mut TestAppContext) {
        let saved = Settings {
            recordings_folder: Some("D:/Videos".into()),
            stop_delay_seconds: 42,
            ..Settings::default()
        };
        let f = Fixture::new(saved.clone(), QHD_165, cx);

        f.click(codec_id(Codec::Av1), cx);
        f.click(SAVE, cx);

        let mut expected = saved;
        expected.quality.codec = Codec::Av1;
        assert_eq!(Settings::load(&f.path), expected);
    }

    #[gpui_kit::test]
    fn a_frame_rate_above_the_screen_s_is_warned_about(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), FULL_HD_60, cx);
        assert_eq!(f.shown(FRAME_RATE_WARNING, cx), None);

        f.click(frame_rate_id(120), cx);
        assert_eq!(
            f.shown(FRAME_RATE_WARNING, cx).as_deref(),
            Some(
                "Your screen shows 60 frames a second. Recording 120 makes bigger files with \
                 nothing more to see."
            )
        );

        // It is a warning, not a refusal.
        f.click(SAVE, cx);
        assert_eq!(f.file().frames_per_second, 120);

        f.click(frame_rate_id(30), cx);
        assert_eq!(f.shown(FRAME_RATE_WARNING, cx), None);
    }

    #[gpui_kit::test]
    fn custom_has_its_own_quality_and_top_bitrate(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);
        assert!(!f.offered(CUSTOM_QUALITY, cx));

        f.click(level_id(Level::Custom), cx);
        assert_eq!(f.shown(CUSTOM_QUALITY, cx).as_deref(), Some("22"));
        assert_eq!(f.shown(CUSTOM_TOP, cx).as_deref(), Some("40"));
        f.type_into(CUSTOM_QUALITY, "18", cx);
        f.type_into(CUSTOM_TOP, "75", cx);
        f.click(SAVE, cx);

        let saved = f.file();
        assert_eq!(saved.level, Level::Custom);
        assert_eq!((saved.custom_quality, saved.custom_top_mbps), (18, 75));
    }

    #[gpui_kit::test]
    fn a_custom_number_out_of_range_is_refused_beside_it(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);

        f.click(level_id(Level::Custom), cx);
        f.type_into(CUSTOM_QUALITY, "5", cx);
        f.type_into(CUSTOM_TOP, "900", cx);
        f.click(SAVE, cx);

        assert_eq!(
            f.shown(CUSTOM_QUALITY_ERROR, cx).as_deref(),
            Some("Enter a whole number from 12 (sharpest) to 45.")
        );
        assert_eq!(
            f.shown(CUSTOM_TOP_ERROR, cx).as_deref(),
            Some("Enter a whole number of Mbps, from 5 to 200.")
        );
        assert_eq!(f.file(), Quality::default());
        assert!(f.applied().is_empty());
    }

    #[gpui_kit::test]
    fn the_page_says_what_the_choice_comes_to_on_this_screen(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);
        // Balanced H.264 at 1440p60: 25 Mbps × 1.5.
        assert_eq!(
            f.shown(SUMMARY, cx).as_deref(),
            Some(
                "2560×1440 at 60 frames a second in H.264: 38 Mbps at most, about 17 GB an hour \
                 at most."
            )
        );

        f.click(codec_id(Codec::Av1), cx);
        f.click(resolution_id(Resolution::P1080), cx);
        // 25 Mbps × 0.5625^0.75.
        assert_eq!(
            f.shown(SUMMARY, cx).as_deref(),
            Some(
                "1920×1080 at 60 frames a second in AV1: 17 Mbps at most, about 8 GB an hour at \
                 most."
            )
        );
    }

    #[gpui_kit::test]
    fn with_no_screen_known_every_resolution_is_offered_and_nothing_is_warned(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new(Settings::default(), || None, cx);

        for resolution in Resolution::ALL {
            assert!(f.offered(resolution_id(resolution), cx), "{resolution:?}");
        }
        f.click(frame_rate_id(240), cx);
        assert_eq!(f.shown(FRAME_RATE_WARNING, cx), None);
    }

    // HDR recordings (#88).

    #[gpui_kit::test]
    fn hdr_is_a_switch_that_is_off_until_chosen(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);
        assert!(!f.checked(HDR, cx));

        f.click(codec_id(Codec::Hevc), cx);
        f.click(HDR, cx);
        assert!(f.checked(HDR, cx));
        // Nothing is written until Save.
        assert!(!f.file().hdr);
        f.click(SAVE, cx);

        let chosen = Quality {
            codec: Codec::Hevc,
            hdr: true,
            ..Quality::default()
        };
        assert_eq!(f.file(), chosen);
        assert_eq!(f.applied(), [chosen]);
    }

    #[gpui_kit::test]
    fn a_saved_hdr_choice_shows_as_on(cx: &mut TestAppContext) {
        let saved = Settings {
            quality: Quality {
                codec: Codec::Av1,
                hdr: true,
                ..Quality::default()
            },
            ..Settings::default()
        };
        let f = Fixture::new(saved, QHD_165, cx);

        assert!(f.checked(HDR, cx));
        assert_eq!(f.shown(HDR_WARNING, cx), None);
    }

    #[gpui_kit::test]
    fn hdr_with_h264_says_recordings_are_normal(cx: &mut TestAppContext) {
        let f = Fixture::new(Settings::default(), QHD_165, cx);
        // H.264 without HDR: nothing to say.
        assert_eq!(f.shown(HDR_WARNING, cx), None);

        f.click(HDR, cx);
        assert_eq!(
            f.shown(HDR_WARNING, cx).as_deref(),
            Some(
                "H.264 cannot hold HDR, so recordings are made without it. Choose HEVC or AV1 \
                 to keep the game's brightness."
            )
        );
        // It is a warning, not a refusal.
        f.click(SAVE, cx);
        assert!(f.file().hdr);

        f.click(codec_id(Codec::Hevc), cx);
        assert_eq!(f.shown(HDR_WARNING, cx), None);
    }
}
