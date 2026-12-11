//! Colours (#68): the tile and its panel beside the preview.
//!
//! The panel shows the colours of what is chosen: the one chosen part, or
//! with no part chosen the whole video. A look is a click, its strength
//! and the manual sliders are sliders, and Reset takes it all back. What
//! the colours are, and what each look does, is the core's
//! (`recorder_core::edit::colours`); the view only passes on what was
//! asked, as a [`Request`] through [`EditorView::ask`].
//!
//! Colours move no footage, so the preview is not opened again for them.
//! Its pictures are drawn for the edit held in `Open::drawn`
//! ([`EditColours`](crate::player::EditColours)), which
//! [`EditorView::follow_the_colours`] brings up to the edit before every
//! draw of the window, whatever changed it: a click here, an undo, a
//! draft taken up again.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider as SliderBar, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, Subscription, Window, div, px};
use recorder_core::edit::Edit;
use recorder_core::edit::colours::{Colours, LOOKS, Look, SLIDERS, Slider};
use recorder_core::edit::keys::Request;

use super::{EditorView, Open};

/// The tile that opens the panel and shuts it.
pub const COLOURS: &str = "editor-colours";
pub const PANEL: &str = "editor-colours-panel";
/// Whose colours the panel shows: "Whole video", "This part", "3 parts".
pub const WHOSE: &str = "editor-colours-whose";
pub const RESET: &str = "editor-colours-reset";
/// The strength slider, and the number beside it.
pub const STRENGTH: &str = "editor-colours-strength";
pub const STRENGTH_VALUE: &str = "editor-colours-strength-value";
/// In tests only: the colour in the middle of the picture on show.
pub const PICTURE_COLOUR: &str = "editor-picture-colour";

/// The button of `look`, or of no look.
pub fn look_id(look: Option<Look>) -> ElementId {
    let place = look.map_or(0, |look| {
        1 + LOOKS.iter().position(|l| *l == look).unwrap_or(0)
    });
    ("editor-look", place).into()
}

/// A manual slider.
pub fn slider_id(slider: Slider) -> ElementId {
    ("editor-colours-slider", slider as usize).into()
}

/// The number beside a manual slider.
pub fn value_id(slider: Slider) -> ElementId {
    ("editor-colours-value", slider as usize).into()
}

/// What a slider of the panel sets.
#[derive(Clone, Copy)]
enum Sets {
    Strength,
    Manual(Slider),
}

/// The colours panel: whether it is open, and its sliders.
pub struct Panel {
    open: bool,
    strength: Entity<SliderState>,
    manual: [Entity<SliderState>; 5],
    /// The edit as it was when the drag of a slider began, while one is
    /// dragged: the whole drag is one undo step from there.
    dragged_from: Option<Edit>,
    /// Where the sliders were last put: the strength and the manual ones,
    /// in hundredths.
    stands: Option<[f32; 6]>,
    _subscriptions: Vec<Subscription>,
}

impl Panel {
    pub(super) fn new(cx: &mut Context<EditorView>) -> Self {
        let mut subscriptions = Vec::new();
        let mut slider = |sets: Sets, lowest: f32, cx: &mut Context<EditorView>| {
            let state = cx.new(|_| SliderState::new().min(lowest).max(100.).step(1.));
            subscriptions.push(cx.subscribe(&state, move |this, _, event, cx| {
                let (value, dragged) = match event {
                    SliderEvent::Change(value) => (value.end(), true),
                    SliderEvent::Release(value) => (value.end(), false),
                };
                this.slid(sets, f64::from(value) / 100., dragged, cx);
            }));
            state
        };
        let strength = slider(Sets::Strength, 0., cx);
        let manual = SLIDERS.map(|which| slider(Sets::Manual(which), -100., cx));
        Self {
            open: false,
            strength,
            manual,
            dragged_from: None,
            stands: None,
            _subscriptions: subscriptions,
        }
    }
}

impl Open {
    /// The places of the chosen parts.
    fn chosen_places(&self) -> Vec<usize> {
        self.chosen.iter().copied().collect()
    }

    /// The colours the panel shows: those of what is chosen.
    fn colours(&self) -> Colours {
        self.history.edit().colours_of(&self.chosen_places())
    }
}

impl EditorView {
    /// Carries out `request` if it is about colours. Returns whether it
    /// was.
    pub(super) fn asked_of_colours(&mut self, request: Request, cx: &mut Context<Self>) -> bool {
        match request {
            Request::Colours => self.colours.open = !self.colours.open,
            // Stepping back shuts the panel before it lets go of parts.
            Request::StepBack if self.colours.open => self.colours.open = false,
            Request::SetColours(colours) => self.colour(Some(colours), false, cx),
            Request::DragColours(colours) => self.colour(Some(colours), true, cx),
            Request::ResetColours => self.colour(None, false, cx),
            _ => {
                // Whatever else is done ends a drag.
                self.colours.dragged_from = None;
                return false;
            }
        }
        true
    }

    /// A slider of the panel moved to `value`, with the mouse still down
    /// on it or let go.
    fn slid(&mut self, sets: Sets, value: f64, dragged: bool, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let colours = match sets {
            Sets::Strength => open.colours().with_strength(value),
            Sets::Manual(slider) => open.colours().with_slider(slider, value),
        };
        self.ask(
            match dragged {
                true => Request::DragColours(colours),
                false => Request::SetColours(colours),
            },
            cx,
        );
    }

    /// Gives what is chosen `colours`, or with `None` takes its colours
    /// back. Everything done while a slider is `dragged` is one undo
    /// step.
    fn colour(&mut self, colours: Option<Colours>, dragged: bool, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut().filter(|open| open.error.is_none()) else {
            return;
        };
        let places = open.chosen_places();
        let set = |edit: &mut Edit| {
            _ = match colours {
                Some(colours) => edit.set_colours(&places, colours),
                None => edit.reset_colours(&places),
            };
        };
        if dragged && self.colours.dragged_from.is_none() {
            self.colours.dragged_from = Some(open.history.edit().clone());
        }
        let changed = match &self.colours.dragged_from {
            Some(from) => open.history.go_on(from, set),
            None => open.history.change(set),
        };
        if !dragged {
            self.colours.dragged_from = None;
            // A slider let go of stands where the edit says, which a
            // refused change leaves elsewhere.
            self.colours.stands = None;
        }
        if changed {
            open.said = None;
            self.save_soon(cx);
        }
    }

    /// Brings the preview and the panel's sliders up to the edit.
    pub(super) fn follow_the_colours(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        if open.drawn.set(open.history.edit())
            && let Some(playback) = &open.playback
        {
            playback.draw_again();
        }
        // The sliders go where the edit's colours went, and are otherwise
        // left where the mouse put them: a drag reaches the edit only
        // after the slider moved.
        let colours = open.colours();
        let strength = colours.look.map_or(1., |chosen| chosen.strength);
        let stands = SLIDERS.map(|slider| colours.slider(slider));
        let mut values = [0.; 6];
        for (value, stand) in values.iter_mut().zip([strength].into_iter().chain(stands)) {
            *value = (stand * 100.).round() as f32;
        }
        if self.colours.stands == Some(values) {
            return;
        }
        self.colours.stands = Some(values);
        let bars = [&self.colours.strength]
            .into_iter()
            .chain(&self.colours.manual);
        for (bar, value) in bars.zip(values) {
            bar.update(cx, |bar, cx| bar.set_value(value, window, cx));
        }
    }

    /// The tile that opens the panel.
    pub(super) fn colours_tile(&self, editable: bool, cx: &Context<Self>) -> impl IntoElement {
        Button::new(COLOURS)
            .label("Colours")
            .selected(self.colours.open)
            .disabled(!editable)
            .on_click(cx.listener(|this, _, _, cx| this.ask(Request::Colours, cx)))
    }

    /// The panel, when it is open.
    pub(super) fn colours_panel(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let open = self.open.as_ref().filter(|open| open.error.is_none())?;
        if !self.colours.open {
            return None;
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let edit = open.history.edit();
        let places = open.chosen_places();
        let colours = open.colours();
        let whose = match places.len() {
            0 => "Whole video".to_string(),
            1 => "This part".to_string(),
            count => format!("{count} parts"),
        };
        // Nothing to take back: no part chosen has colours of its own,
        // or the video has none.
        let own = places.iter().any(|place| {
            edit.parts
                .get(*place)
                .is_some_and(|part| part.colours.is_some())
        });
        let reset = match places.is_empty() {
            true => edit.colours != Colours::default(),
            false => own,
        };

        let look = |look: Option<Look>| {
            let chosen = colours.look.map(|chosen| chosen.look) == look;
            let name = look.map_or("No look", Look::name);
            div()
                .id(look_id(look))
                .role(gpui_kit::Role::Button)
                .aria_label(name)
                .aria_selected(chosen)
                .test_support()
                .px_2()
                .py_1()
                .rounded_md()
                .border_2()
                .border_color(if chosen { theme.primary } else { theme.border })
                .bg(if chosen { theme.accent } else { theme.muted })
                .cursor_pointer()
                .child(Label::new(name).text_xs())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(open) = &this.open else {
                        return;
                    };
                    this.ask(Request::SetColours(open.colours().with_look(look)), cx);
                }))
        };
        let looks = h_flex()
            .flex_wrap()
            .gap_1()
            .child(look(None))
            .children(LOOKS.map(|l| look(Some(l))));

        let row = |name: &'static str,
                   bar: &Entity<SliderState>,
                   bar_id: ElementId,
                   value: String,
                   value_id: ElementId,
                   disabled: bool| {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .w(px(76.))
                        .flex_none()
                        .child(Label::new(name).text_sm()),
                )
                .child(
                    div().id(bar_id).test_support().flex_1().min_w_0().child(
                        SliderBar::new(bar)
                            .accessibility_label(name)
                            .disabled(disabled),
                    ),
                )
                .child(
                    div()
                        .w(px(40.))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .child(Label::new(value).id(value_id).text_sm().text_color(muted)),
                )
        };
        let percent = |value: f64| (value * 100.).round() as i32;
        let strength = colours.look.map_or(1., |chosen| chosen.strength);
        let sliders = SLIDERS
            .into_iter()
            .zip(&self.colours.manual)
            .map(|(slider, bar)| {
                row(
                    slider.name(),
                    bar,
                    slider_id(slider),
                    percent(colours.slider(slider)).to_string(),
                    value_id(slider),
                    false,
                )
            });

        Some(
            v_flex()
                .id(PANEL)
                .test_support()
                .flex_none()
                .w(px(320.))
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .overflow_y_scroll()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Label::new("Colours"))
                        .child(
                            Label::new(whose)
                                .id(WHOSE)
                                .flex_1()
                                .text_sm()
                                .text_color(muted),
                        )
                        .child(
                            Button::new(RESET)
                                .ghost()
                                .small()
                                .label("Reset")
                                .disabled(!reset)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ask(Request::ResetColours, cx);
                                })),
                        ),
                )
                .child(looks)
                .child(row(
                    "Strength",
                    &self.colours.strength,
                    STRENGTH.into(),
                    format!("{}%", percent(strength)),
                    STRENGTH_VALUE.into(),
                    colours.look.is_none(),
                ))
                .children(sliders),
        )
    }

    /// In tests, the colour in the middle of the picture on show, as
    /// text: a test reads the preview by it.
    pub(super) fn picture_colour(&self) -> Option<impl IntoElement + use<>> {
        if !cfg!(test) {
            return None;
        }
        #[cfg(test)]
        let colour = self.open.as_ref()?.playback.as_ref()?.middle_colour();
        #[cfg(not(test))]
        let colour: Option<[u8; 3]> = None;
        let [red, green, blue] = colour?;
        Some(
            div().absolute().child(
                Label::new(format!("{red},{green},{blue}"))
                    .id(PICTURE_COLOUR)
                    .text_xs(),
            ),
        )
    }
}
