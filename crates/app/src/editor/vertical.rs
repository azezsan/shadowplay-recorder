//! Vertical 9:16 in the editor (#67): the tile and its sheet beside the
//! picture.
//!
//! The sheet offers the picture as it is ("Original"), a crop with a
//! position slider, and the blurred background. Each choice is one change
//! of the edit, so it is undone like any other; the slider changes the
//! edit when it is let go. What a vertical frame is made of is the core's
//! (`recorder_core::edit::vertical`), and the renderer draws it for the
//! preview and the export alike.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, ParentElement, Styled, Subscription, div, px};
use recorder_core::edit::keys::Request;
use recorder_core::edit::vertical::Vertical;

use super::{EditorView, Open};

/// The 9:16 tile.
pub const TILE: &str = "editor-vertical";
/// The sheet the tile opens beside the picture.
pub const SHEET: &str = "editor-vertical-sheet";
/// The three choices. Each is an element that says whether it is chosen,
/// around a button.
pub const ORIGINAL: &str = "editor-vertical-original";
pub const CROP: &str = "editor-vertical-crop";
pub const BLURRED: &str = "editor-vertical-blurred";
/// Where along the picture the crop is taken, while Crop is chosen.
pub const POSITION: &str = "editor-vertical-position";

/// The open 9:16 sheet.
pub(super) struct Sheet {
    /// Where the crop is taken, from 0 to 1.
    position: Entity<SliderState>,
    _let_go: Subscription,
}

/// Where the crop of `vertical` is taken, or the middle.
fn position_of(vertical: Option<Vertical>) -> f64 {
    match vertical {
        Some(Vertical::Crop { position }) => position,
        _ => 0.5,
    }
}

impl EditorView {
    /// Opens the 9:16 sheet, or closes it.
    pub(super) fn vertical_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open.vertical.take().is_some() {
            cx.notify();
            return;
        }
        let at = position_of(open.history.edit().vertical) as f32;
        let position = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.01)
                .default_value(at)
        });
        let let_go = cx.subscribe(&position, |this, _, event: &SliderEvent, cx| {
            if let SliderEvent::Release(value) = event {
                let position = f64::from(value.end());
                this.ask(Request::Vertical(Some(Vertical::Crop { position })), cx);
            }
        });
        open.vertical = Some(Sheet {
            position,
            _let_go: let_go,
        });
        cx.notify();
    }

    /// Makes the edit vertical this way, or with `None` not vertical.
    pub(super) fn make_vertical(&mut self, vertical: Option<Vertical>, cx: &mut Context<Self>) {
        self.change(
            |history| history.change(|edit| _ = edit.set_vertical(vertical)),
            cx,
        );
    }

    /// Escape, as far as 9:16 takes it: out of the sheet. Returns whether
    /// it took the step.
    pub(super) fn vertical_steps_back(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.open.as_mut().filter(|open| open.vertical.is_some());
        let Some(open) = open else {
            return false;
        };
        open.vertical = None;
        cx.notify();
        true
    }

    /// The 9:16 tile.
    pub(super) fn vertical_tile(&self, open: &Open, cx: &Context<Self>) -> Button {
        let tile = Button::new(TILE)
            .label("9:16")
            .disabled(open.error.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.ask(Request::VerticalSheet, cx)));
        if open.vertical.is_some() {
            tile.primary()
        } else {
            tile
        }
    }

    /// The 9:16 sheet, when it is open.
    pub(super) fn vertical_sheet_shown(
        &self,
        open: &Open,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let sheet = open.vertical.as_ref()?;
        let now = open.history.edit().vertical;
        let position = sheet.position.read(cx).value().end();
        let choice = |id: &'static str, label: &'static str, vertical: Option<Vertical>| {
            let chosen = match (now, vertical) {
                (None, None) => true,
                (Some(now), Some(vertical)) => now.same_kind(vertical),
                _ => false,
            };
            // The element says whether it is chosen; a button's look is
            // not told to a screen reader.
            div()
                .id(id)
                .role(gpui_kit::Role::RadioButton)
                .aria_label(label)
                .aria_selected(chosen)
                .test_support()
                .child(
                    Button::new(ElementId::Name(format!("{id}-button").into()))
                        .label(label)
                        .selected(chosen)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ask(Request::Vertical(vertical), cx);
                        })),
                )
        };
        let crop = Vertical::Crop {
            position: f64::from(position),
        };
        let is_crop = matches!(now, Some(Vertical::Crop { .. }));
        let slider = is_crop.then(|| {
            v_flex()
                .gap_1()
                .child(
                    Label::new("Position")
                        .text_sm()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .id(POSITION)
                        .test_support()
                        .child(Slider::new(&sheet.position).accessibility_label("Position")),
                )
        });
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
                .child(Label::new("Vertical 9:16"))
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(choice(ORIGINAL, "Original", None))
                        .child(choice(CROP, "Crop", Some(crop)))
                        .child(choice(
                            BLURRED,
                            "Blurred background",
                            Some(Vertical::Blurred),
                        )),
                )
                .children(slider),
        )
    }
}
