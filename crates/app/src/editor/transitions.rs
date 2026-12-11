//! Transitions in the editor (#71): the tile's sheet beside the picture.
//!
//! The rules are the core's (`recorder_core::edit::transition`): which
//! cut is nearest the playhead, what a cut's transition may be, and what
//! a frame around the cut is mixed from. The renderer draws them, in the
//! preview as in the export. This file is the sheet: None and the four
//! kinds for the cut nearest the playhead, its length, and "Apply to all
//! cuts".

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, InteractiveElement, ParentElement, Styled, div, px};
use recorder_core::edit::keys::Request;
use recorder_core::edit::transition::{Kind, LONGEST, SHORTEST, Transition};
use recorder_core::edit::{self, Edit};

use super::{EditorView, Open, time_text};

/// The Transitions tile.
pub const TILE: &str = "editor-transitions";
/// The sheet the tile opens beside the picture.
pub const SHEET: &str = "editor-transitions-sheet";
/// Which cut a transition is for.
pub const WHOSE: &str = "editor-transitions-whose";
/// How long that cut's transition lasts.
pub const LENGTH: &str = "editor-transitions-length";
pub const SHORTER: &str = "editor-transitions-shorter";
pub const LONGER: &str = "editor-transitions-longer";
/// "Apply to all cuts".
pub const ALL: &str = "editor-transitions-all";

/// How much one press of shorter or longer changes a length, in seconds.
const STEP: f64 = 0.1;

/// What is offered for a cut, in order: none, then every kind.
fn picks() -> impl Iterator<Item = Option<Kind>> {
    std::iter::once(None).chain(Kind::ALL.into_iter().map(Some))
}

/// The choice at `pick` among the picks: what says whether it is the
/// cut's.
pub fn kind_id(pick: usize) -> ElementId {
    ("editor-transitions-kind", pick).into()
}

/// The button inside it.
pub fn kind_button_id(pick: usize) -> ElementId {
    ("editor-transitions-kind-button", pick).into()
}

/// The open transitions sheet. What it shows is all the edit's.
#[derive(Default)]
pub(super) struct Sheet;

/// What a part's card says of the transition on the cut it starts at,
/// after everything else.
pub(super) fn card_note(edit: &Edit, place: usize) -> String {
    let after = match edit.transition_on(place).map(|transition| transition.kind) {
        None => return String::new(),
        Some(Kind::Fade) => "a fade",
        Some(Kind::ThroughBlack) => "a fade through black",
        Some(Kind::Wipe) => "a wipe",
        Some(Kind::Slide) => "a slide",
    };
    format!(", after {after}")
}

/// A length as the sheet writes it: `0.6 s`.
fn length_text(length: f64) -> String {
    format!("{length:.1} s")
}

impl Open {
    /// The cut a transition is for: the one nearest the playhead, as the
    /// place of the part that starts there.
    fn transition_cut(&self) -> Option<usize> {
        self.history
            .edit()
            .nearest_cut(self.position().as_secs_f64())
    }

    /// That cut's transition.
    fn transition_now(&self) -> Option<Transition> {
        let cut = self.transition_cut()?;
        self.history.edit().transition_on(cut)
    }
}

impl EditorView {
    /// Opens the transitions sheet, or closes it. It takes the place of
    /// the zoom sheet.
    pub(super) fn transition_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let opens = open.transitions.take().is_none();
        if opens {
            if open.zoom.is_some() {
                self.zoom_sheet(cx);
            }
            if let Some(open) = &mut self.open {
                open.transitions = Some(Sheet);
            }
        }
        cx.notify();
    }

    /// Gives the cut nearest the playhead a transition of `kind`, at the
    /// length it has or the usual one, or with `None` takes it away.
    pub(super) fn transition_to(&mut self, kind: Option<Kind>, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let Some(cut) = open.transition_cut() else {
            return;
        };
        let now = open.transition_now();
        let transition = kind.map(|kind| match now {
            Some(now) => Transition { kind, ..now },
            None => Transition::new(kind),
        });
        self.change(
            |history| history.change(|edit| _ = edit.transit(&[cut], transition)),
            cx,
        );
    }

    /// Makes that cut's transition last `length` seconds.
    pub(super) fn transition_lasting(&mut self, length: f64, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let Some((cut, now)) = open.transition_cut().zip(open.transition_now()) else {
            return;
        };
        let transition = Some(now.lasting(length));
        self.change(
            |history| history.change(|edit| _ = edit.transit(&[cut], transition)),
            cx,
        );
    }

    /// Gives every cut what the cut nearest the playhead has.
    pub(super) fn transition_on_all_cuts(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        if open.transition_cut().is_none() {
            return;
        }
        let transition = open.transition_now();
        self.change(
            |history| history.change(|edit| _ = edit.transit_all(transition)),
            cx,
        );
    }

    /// Escape, as far as transitions take it: out of the sheet. Returns
    /// whether it took the step.
    pub(super) fn transitions_step_back(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.open.as_mut();
        let closed = open.is_some_and(|open| open.transitions.take().is_some());
        if closed {
            cx.notify();
        }
        closed
    }

    /// The Transitions tile.
    pub(super) fn transition_tile(&self, open: &Open, cx: &Context<Self>) -> Button {
        let tile = Button::new(TILE)
            .icon(IconName::SlidersHorizontal)
            .label("Transitions")
            .disabled(open.error.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.ask(Request::TransitionSheet, cx)));
        if open.transitions.is_some() {
            tile.primary()
        } else {
            tile
        }
    }

    /// The transitions sheet, when it is open.
    pub(super) fn transition_sheet_shown(
        &self,
        open: &Open,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        open.transitions.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let ask = |request: Request| cx.listener(move |this, _, _, cx| this.ask(request, cx));
        let edit = open.history.edit();
        let cut = open.transition_cut();
        let now = open.transition_now();
        let whose = match cut {
            Some(cut) => format!(
                "On the cut at {}",
                time_text(edit::time(edit.starts()[cut]))
            ),
            None => "Split the video to make a cut".to_string(),
        };
        let kinds = picks().enumerate().map(|(pick, kind)| {
            let name = kind.map_or("None", Kind::name);
            let chosen = cut.is_some() && now.map(|transition| transition.kind) == kind;
            // The button draws the choice; the element around it says it,
            // because a button's selected look is not told to a screen
            // reader.
            div()
                .id(kind_id(pick))
                .role(gpui_kit::Role::RadioButton)
                .aria_label(name)
                .aria_selected(chosen)
                .test_support()
                .child(
                    Button::new(kind_button_id(pick))
                        .label(name)
                        .selected(chosen)
                        .disabled(cut.is_none())
                        .on_click(ask(Request::Transition(kind))),
                )
        });
        // Tenths of a second, so that ten steps up are one second up.
        let stepped = |by: f64| {
            let length = now.map_or(0.0, |transition| transition.length) + by;
            (length * 10.0).round() / 10.0
        };
        let at_most = |limit: f64| now.is_none_or(|transition| transition.length <= limit);
        let at_least = |limit: f64| now.is_none_or(|transition| transition.length >= limit);
        let length = h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new(SHORTER)
                    .label("−")
                    .accessibility_label("Shorter")
                    .disabled(at_most(SHORTEST + 1e-9))
                    .on_click(ask(Request::TransitionLength(stepped(-STEP)))),
            )
            .child(
                Label::new(now.map_or_else(
                    || "No length".to_string(),
                    |transition| length_text(transition.length),
                ))
                .id(LENGTH)
                .text_sm(),
            )
            .child(
                Button::new(LONGER)
                    .label("+")
                    .accessibility_label("Longer")
                    .disabled(at_least(LONGEST - 1e-9))
                    .on_click(ask(Request::TransitionLength(stepped(STEP)))),
            );
        Some(
            v_flex()
                .id(SHEET)
                .test_support()
                .w(px(220.))
                .flex_shrink_0()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(Label::new("Transitions"))
                .child(Label::new(whose).id(WHOSE).text_sm().text_color(muted))
                .child(v_flex().gap_2().children(kinds))
                .child(Label::new("Length").text_sm().text_color(muted))
                .child(length)
                .child(
                    Button::new(ALL)
                        .ghost()
                        .label("Apply to all cuts")
                        .disabled(cut.is_none())
                        .on_click(ask(Request::TransitionOnAllCuts)),
                ),
        )
    }
}
