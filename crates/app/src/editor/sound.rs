//! Sound in the editor (#70): the Sound tile's sheet beside the picture,
//! the chips of the added sounds under the parts, and Add sound and Add
//! clip.
//!
//! The rules are the core's (`recorder_core::edit::sound`): what a level
//! is, whose it is, how long a fade may be, where an added sound stays.
//! What is heard is mixed by the media crate, for the preview and the
//! export alike (`recorder_render::sound_plan`).
//!
//! - The sheet has a row for each recorded sound track: its name, a level
//!   slider from 0 to 200% and a mute. With no part chosen the levels are
//!   the video's; with parts chosen they are those parts' own, and "Use
//!   the video's levels" gives them the video's again.
//! - A slider changes the edit once, when it is let go, so a drag is one
//!   undo step. While it is dragged it is left alone; otherwise it shows
//!   the edit as it is, after an undo too.
//! - A change to what is heard opens the preview again on the same place,
//!   still playing if it was.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, Subscription, Window, div, px, relative};
use recorder_core::edit::keys::Request;
use recorder_core::edit::sound::{Heard, LONGEST_FADE, LOUDEST, Level, TRACKS};
use recorder_core::edit::{self, Edit, Part};
use recorder_core::share::time_text;

use super::{EditorView, Open, Said};

/// The Sound tile.
pub const TILE: &str = "editor-sound";
/// The sheet the tile opens beside the picture.
pub const SHEET: &str = "editor-sound-sheet";
/// Whose levels the sheet shows: the video's or the chosen parts'.
pub const WHOSE: &str = "editor-sound-whose";
/// Each recorded track's name, level, slider and mute, with its place.
pub const TRACK: &str = "editor-sound-track";
pub const LEVEL: &str = "editor-sound-level";
pub const LEVEL_SLIDER: &str = "editor-sound-level-slider";
pub const MUTE: &str = "editor-sound-mute";
/// Gives the chosen parts the video's levels again.
pub const AS_THE_VIDEO: &str = "editor-sound-as-the-video";
/// How long the fades are, and their sliders.
pub const FADE_IN: &str = "editor-sound-fade-in";
pub const FADE_IN_SLIDER: &str = "editor-sound-fade-in-slider";
pub const FADE_OUT: &str = "editor-sound-fade-out";
pub const FADE_OUT_SLIDER: &str = "editor-sound-fade-out-slider";
pub const ADD_SOUND: &str = "editor-add-sound";
pub const ADD_CLIP: &str = "editor-add-clip";
/// The row of added sounds' chips under the parts.
pub const CHIPS: &str = "editor-sound-chips";

/// The chip of the added sound at `place` among the edit's sounds.
pub fn chip_id(place: usize) -> ElementId {
    ("editor-sound-chip", place).into()
}

/// The sheet's button that removes the added sound at `place`.
pub fn remove_id(place: usize) -> ElementId {
    ("editor-sound-remove", place).into()
}

/// A level slider moves in steps of this many percent, and a fade's in
/// steps of this many seconds.
const LEVEL_STEP: f32 = 5.;
const FADE_STEP: f32 = 0.5;
const CHIP_HEIGHT: f32 = 24.;

/// The file a test's file picker answers with. The test platform has no
/// picker.
#[cfg(test)]
pub struct PickedFile(pub std::path::PathBuf);
#[cfg(test)]
impl gpui_kit::Global for PickedFile {}

/// What sound keeps of the editor's state.
#[derive(Default)]
pub(super) struct Tool {
    /// The sheet, while it is open.
    sheet: Option<Sheet>,
    /// Everything that decided the sound the preview was opened to play:
    /// when that changes it is opened again.
    previewed: Option<Heard>,
}

/// The open sound sheet.
struct Sheet {
    /// The name of each recorded track, first track first.
    names: Vec<String>,
    levels: Vec<Entity<SliderState>>,
    fade_in: Entity<SliderState>,
    fade_out: Entity<SliderState>,
    /// The slider being dragged, which follows the pointer and not the
    /// edit.
    dragged: Option<Slid>,
    /// The values the sliders were last brought to, levels then fades.
    brought_to: Option<Vec<f32>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slid {
    Level(usize),
    FadeIn,
    FadeOut,
}

/// The names of the recorded sound tracks of `video`: a recording's first
/// is its full mix, and the others are named by their titles.
fn track_names(video: &Path) -> Vec<String> {
    let Ok(media) = recorder_media::open(video) else {
        return Vec::new();
    };
    let tracks = &media.facts().sound_tracks;
    let count = tracks.len().min(TRACKS);
    tracks
        .iter()
        .take(count)
        .enumerate()
        .map(|(place, track)| match (place, &track.title) {
            (0, _) if count > 1 => "Full mix".to_string(),
            (0, _) => "Sound".to_string(),
            (_, Some(title)) if !title.trim().is_empty() => title.clone(),
            _ => format!("Track {}", place + 1),
        })
        .collect()
}

/// What a part's card says of its sound, after its length.
pub(super) fn card_note(edit: &Edit, part: &Part) -> String {
    let mut note = String::new();
    if part.levels.is_some() {
        note += ", own sound";
    }
    if part.clip != 0 {
        let stem = edit.file_of(part).file_stem().unwrap_or_default();
        note += &format!(", from {}", stem.to_string_lossy());
    }
    note
}

/// How a fade's length is written: `2.0 s`.
fn seconds_text(seconds: f64) -> String {
    format!("{seconds:.1} s")
}

impl Open {
    /// The places of the parts the sheet's levels are for: the chosen
    /// ones, or none for the video.
    fn level_places(&self) -> Vec<usize> {
        self.chosen.iter().copied().collect()
    }

    /// The levels the sheet shows: the video's, or those of the first
    /// chosen part.
    fn levels_shown(&self) -> [Level; TRACKS] {
        let edit = self.history.edit();
        match self.chosen.first() {
            Some(place) => edit.levels_of(*place).0,
            None => edit.levels.0,
        }
    }

    /// Notes what the preview is being opened on.
    pub(super) fn sound_previewed(&mut self) {
        let edit = self.history.edit();
        self.sound.previewed = Some(edit.heard());
    }

    /// Whether `edit` would sound different from what the preview was
    /// opened on.
    pub(super) fn sound_differs(&self, edit: &Edit) -> bool {
        (self.sound.previewed.as_ref()).is_none_or(|heard| *heard != edit.heard())
    }
}

impl EditorView {
    /// Opens the sound sheet, or closes it.
    pub(super) fn sound_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.sound.sheet.is_some())
        {
            if let Some(open) = &mut self.open {
                open.sound.sheet = None;
            }
            cx.notify();
            return;
        }
        // One sheet beside the picture at a time: this one takes the
        // place of whichever is open.
        self.ask_of_text(Request::SoundSheet, cx);
        self.colours.open = false;
        if self.open.as_ref().is_some_and(|open| open.zoom.is_some()) {
            self.zoom_sheet(cx);
        }
        let Some(open) = &mut self.open else {
            return;
        };
        open.close_speed_sheet();
        open.transitions = None;
        open.vertical = None;
        let names = track_names(&open.video);
        let slider = |most: f32, step: f32, cx: &mut Context<Self>| {
            cx.new(|_| SliderState::new().min(0.).max(most).step(step))
        };
        let levels: Vec<_> = (0..names.len())
            .map(|_| slider(f32::from(LOUDEST), LEVEL_STEP, cx))
            .collect();
        let fade_in = slider(LONGEST_FADE as f32, FADE_STEP, cx);
        let fade_out = slider(LONGEST_FADE as f32, FADE_STEP, cx);
        let mut subscriptions = Vec::new();
        let sliders = levels
            .iter()
            .enumerate()
            .map(|(track, level)| (Slid::Level(track), level))
            .chain([(Slid::FadeIn, &fade_in), (Slid::FadeOut, &fade_out)]);
        for (slid, state) in sliders {
            subscriptions.push(
                cx.subscribe(state, move |this, _, event: &SliderEvent, cx| {
                    this.sound_slid(slid, event, cx);
                }),
            );
        }
        open.sound.sheet = Some(Sheet {
            names,
            levels,
            fade_in,
            fade_out,
            dragged: None,
            brought_to: None,
            _subscriptions: subscriptions,
        });
        self.sound_follows_the_edit(window, cx);
        cx.notify();
    }

    /// A slider of the sheet moved, or was let go.
    fn sound_slid(&mut self, slid: Slid, event: &SliderEvent, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(sheet) = &mut open.sound.sheet else {
            return;
        };
        let value = match event {
            SliderEvent::Change(_) => {
                sheet.dragged = Some(slid);
                cx.notify();
                return;
            }
            SliderEvent::Release(value) => value.end(),
        };
        sheet.dragged = None;
        let open = &*open;
        let request = match slid {
            Slid::Level(track) => {
                let mut level = open.levels_shown()[track];
                level.percent = value.round().clamp(0., f32::from(LOUDEST)) as u16;
                Request::SetLevel(track, level)
            }
            Slid::FadeIn => Request::Fades(f64::from(value), open.history.edit().fade_out),
            Slid::FadeOut => Request::Fades(open.history.edit().fade_in, f64::from(value)),
        };
        self.ask(request, cx);
    }

    /// Brings the sheet's sliders to the edit as it is, when that is not
    /// what they were last brought to: after a change, an undo, or another
    /// choice of parts. A slider being dragged is left to the pointer, as
    /// the edit does not change meanwhile. Called at the top of every
    /// draw.
    pub(super) fn sound_follows_the_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let levels = open.levels_shown();
        let edit = open.history.edit();
        let (fade_in, fade_out) = (edit.fade_in as f32, edit.fade_out as f32);
        let Some(sheet) = &mut open.sound.sheet else {
            return;
        };
        let values: Vec<f32> = (0..sheet.levels.len())
            .map(|track| f32::from(levels[track].percent))
            .chain([fade_in, fade_out])
            .collect();
        if sheet.brought_to.as_ref() == Some(&values) {
            return;
        }
        let states = sheet.levels.iter().chain([&sheet.fade_in, &sheet.fade_out]);
        for (state, value) in states.zip(&values) {
            let value = *value;
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        sheet.brought_to = Some(values);
    }

    /// Escape, as far as sound takes it: out of the sheet. Returns
    /// whether it took the step.
    pub(super) fn sound_steps_back(&mut self, cx: &mut Context<Self>) -> bool {
        let sheet = self.open.as_mut().and_then(|open| open.sound.sheet.take());
        if sheet.is_some() {
            cx.notify();
        }
        sheet.is_some()
    }

    /// Carries out a sound request. Returns whether it was one.
    pub(super) fn sound_asked(
        &mut self,
        request: Request,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        let places = open.level_places();
        match request {
            Request::SoundSheet => match window {
                Some(window) => self.sound_sheet(window, cx),
                // From a key, with no window at hand: the next draw
                // brings the sliders to the edit.
                None => {
                    if let Some(open) = &mut self.open {
                        open.sound.sheet = None;
                    }
                }
            },
            Request::SetLevel(track, level) => self.change(
                |history| history.change(|edit| _ = edit.set_level(&places, track, level)),
                cx,
            ),
            Request::LevelsAsVideo => self.change(
                |history| history.change(|edit| _ = edit.as_the_video(&places)),
                cx,
            ),
            Request::Fades(fade_in, fade_out) => self.change(
                |history| history.change(|edit| _ = edit.set_fades(fade_in, fade_out)),
                cx,
            ),
            Request::RemoveSound(place) => self.change(
                |history| history.change(|edit| _ = edit.remove_sound(place)),
                cx,
            ),
            _ => return false,
        }
        true
    }

    /// Asks for a file, then adds it as a sound at the playhead or joins
    /// it as a clip at the end.
    fn pick(&mut self, clip: bool, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            let picked = cx.try_global::<PickedFile>().map(|picked| picked.0.clone());
            if let Some(file) = picked {
                self.add(&file, clip, cx);
            }
        }
        #[cfg(not(test))]
        {
            let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(if clip { "Add clip" } else { "Add sound" }.into()),
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(file) = paths.into_iter().next() else {
                    return;
                };
                let _ = this.update(cx, |this, cx| this.add(&file, clip, cx));
            })
            .detach();
        }
    }

    /// Adds `file` as a sound at the playhead, or joins it at the end as
    /// a clip. What cannot be read is said, and nothing changes.
    fn add(&mut self, file: &Path, clip: bool, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let read = recorder_media::open(file).map_err(|e| e.to_string());
        let facts = read.and_then(|media| {
            let facts = media.facts().clone();
            match clip {
                true if facts.picture.is_none() => Err("it has no picture".to_string()),
                false if facts.sound_tracks.is_empty() => Err("it has no sound".to_string()),
                _ if facts.length.is_zero() => Err("it is empty".to_string()),
                _ => Ok(facts),
            }
        });
        let facts = match facts {
            Ok(facts) => facts,
            Err(e) => {
                let what = if clip {
                    "The video could not be joined"
                } else {
                    "The sound could not be added"
                };
                log::info!("{what}: {e}");
                open.said = Some(Said::Failed(format!("{what}: {e}")));
                cx.notify();
                return;
            }
        };
        let file = file.to_path_buf();
        if clip {
            self.change(
                |history| history.change(|edit| _ = edit.join(&file, facts.length)),
                cx,
            );
        } else {
            let at = open.position().as_secs_f64();
            let length = facts.length.as_secs_f64();
            self.change(
                |history| history.change(|edit| _ = edit.add_sound(&file, at, length)),
                cx,
            );
        }
    }

    /// The Sound tile.
    pub(super) fn sound_tile(&self, open: &Open, cx: &Context<Self>) -> Button {
        let tile = Button::new(TILE)
            .icon(IconName::Volume2)
            .label("Sound")
            .disabled(open.error.is_some())
            .on_click(cx.listener(|this, _, window, cx| {
                this.sound_asked(Request::SoundSheet, Some(window), cx);
            }));
        if open.sound.sheet.is_some() {
            tile.primary()
        } else {
            tile
        }
    }

    /// Add sound and Add clip, beside the tiles.
    pub(super) fn add_media(&self, open: &Open, cx: &Context<Self>) -> impl IntoElement + use<> {
        let off = open.error.is_some();
        h_flex()
            .gap_2()
            .child(
                Button::new(ADD_SOUND)
                    .icon(IconName::Plus)
                    .label("Add sound")
                    .disabled(off)
                    .on_click(cx.listener(|this, _, _, cx| this.pick(false, cx))),
            )
            .child(
                Button::new(ADD_CLIP)
                    .icon(IconName::Film)
                    .label("Add clip")
                    .disabled(off)
                    .on_click(cx.listener(|this, _, _, cx| this.pick(true, cx))),
            )
    }

    /// The sound sheet, when it is open.
    pub(super) fn sound_sheet_shown(
        &self,
        open: &Open,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let sheet = open.sound.sheet.as_ref()?;
        let muted_text = cx.theme().muted_foreground;
        let ask = |request: Request| cx.listener(move |this, _, _, cx| this.ask(request, cx));
        let edit = open.history.edit();
        let whose = match open.chosen.len() {
            0 => "For the whole video".to_string(),
            1 => "For the chosen part".to_string(),
            chosen => format!("For the {chosen} chosen parts"),
        };
        let levels = open.levels_shown();
        let own = open.chosen.iter().any(|place| {
            edit.parts
                .get(*place)
                .is_some_and(|part| part.levels.is_some())
        });
        let rows =
            sheet.names.iter().enumerate().map(|(track, name)| {
                let level = levels[track];
                let shown = match sheet.dragged {
                    Some(Slid::Level(dragged)) if dragged == track => {
                        sheet.levels[track].read(cx).value().end().round() as u16
                    }
                    _ => level.percent,
                };
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Label::new(name.clone())
                                    .id((TRACK, track))
                                    .text_sm()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(
                                Switch::new((MUTE, track))
                                    .label("Mute")
                                    .checked(level.muted)
                                    .on_change(cx.listener(move |this, muted: &bool, _, cx| {
                                        let level = Level {
                                            muted: *muted,
                                            ..level
                                        };
                                        this.ask(Request::SetLevel(track, level), cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .id((LEVEL_SLIDER, track))
                                    .test_support()
                                    .flex_1()
                                    .child(
                                        Slider::new(&sheet.levels[track])
                                            .accessibility_label(format!("{name} level")),
                                    ),
                            )
                            .child(div().w(px(44.)).child(
                                Label::new(format!("{shown}%")).id((LEVEL, track)).text_sm(),
                            )),
                    )
            });
        let fade = |label: &'static str,
                    text_id: &'static str,
                    slider_id: &'static str,
                    state: &Entity<SliderState>,
                    seconds: f64| {
            h_flex()
                .gap_2()
                .items_center()
                .child(div().w(px(56.)).child(Label::new(label).text_sm()))
                .child(
                    div()
                        .id(slider_id)
                        .test_support()
                        .flex_1()
                        .child(Slider::new(state).accessibility_label(label)),
                )
                .child(
                    div()
                        .w(px(44.))
                        .child(Label::new(seconds_text(seconds)).id(text_id).text_sm()),
                )
        };
        let shown_fade = |slid: Slid, state: &Entity<SliderState>, seconds: f64| {
            if sheet.dragged == Some(slid) {
                f64::from(state.read(cx).value().end())
            } else {
                seconds
            }
        };
        let sounds = edit.sounds.iter().enumerate().map(|(place, sound)| {
            let name = sound.file.file_name().unwrap_or_default().to_string_lossy();
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Label::new(name.into_owned())
                        .text_sm()
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(
                    Button::new(remove_id(place))
                        .ghost()
                        .label("Remove")
                        .on_click(ask(Request::RemoveSound(place))),
                )
        });
        Some(
            v_flex()
                .id(SHEET)
                .test_support()
                .w(px(260.))
                .flex_shrink_0()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .overflow_y_scroll()
                .child(Label::new("Sound"))
                .child(Label::new(whose).id(WHOSE).text_sm().text_color(muted_text))
                .children(
                    sheet
                        .names
                        .is_empty()
                        .then(|| Label::new("No recorded sound").text_sm()),
                )
                .children(rows)
                .children((!open.chosen.is_empty()).then(|| {
                    Button::new(AS_THE_VIDEO)
                        .ghost()
                        .label("Use the video's levels")
                        .disabled(!own)
                        .on_click(ask(Request::LevelsAsVideo))
                }))
                .child(Label::new("Fades, for the whole edit").text_sm())
                .child(fade(
                    "Fade in",
                    FADE_IN,
                    FADE_IN_SLIDER,
                    &sheet.fade_in,
                    shown_fade(Slid::FadeIn, &sheet.fade_in, edit.fade_in),
                ))
                .child(fade(
                    "Fade out",
                    FADE_OUT,
                    FADE_OUT_SLIDER,
                    &sheet.fade_out,
                    shown_fade(Slid::FadeOut, &sheet.fade_out, edit.fade_out),
                ))
                .children((!edit.sounds.is_empty()).then(|| Label::new("Added sounds").text_sm()))
                .children(sounds),
        )
    }

    /// The chips of the added sounds, in one row under the parts, each
    /// where it is heard.
    pub(super) fn sound_chips(
        &self,
        open: &Open,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let edit = open.history.edit();
        if edit.sounds.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let length = edit.length().max(0.001);
        let chips = edit.sounds.iter().enumerate().map(|(place, sound)| {
            let name = sound.file.file_name().unwrap_or_default().to_string_lossy();
            let end = (sound.at + sound.length).min(length);
            let said = format!(
                "Sound {name}, {} to {}",
                time_text(edit::time(sound.at)),
                time_text(edit::time(end))
            );
            div()
                .id(chip_id(place))
                .role(gpui_kit::Role::Button)
                .aria_label(said)
                .test_support()
                .absolute()
                .top_0()
                .left(relative((sound.at / length) as f32))
                .w(relative(((end - sound.at).max(0.) / length) as f32))
                .min_w(px(6.))
                .h(px(CHIP_HEIGHT))
                .overflow_hidden()
                .rounded_md()
                .bg(theme.accent)
                .border_1()
                .border_color(theme.border)
                .px_1()
                .child(Label::new(name.into_owned()).text_xs().truncate())
        });
        Some(
            div()
                .id(CHIPS)
                .test_support()
                .relative()
                .w_full()
                .h(px(CHIP_HEIGHT))
                .children(chips),
        )
    }
}

impl EditorView {
    /// Another sheet beside the picture takes the sound sheet's place.
    pub(super) fn sound_yields_to(&mut self, request: Request) {
        let opens_another = matches!(
            request,
            Request::Colours
                | Request::ZoomSheet
                | Request::DrawZoom
                | Request::TransitionSheet
                | Request::SpeedSheet
                | Request::Hold
                | Request::Text
                | Request::VerticalSheet
        );
        if opens_another && let Some(open) = &mut self.open {
            open.sound.sheet = None;
        }
    }
}
