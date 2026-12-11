//! Vertical 9:16 in the share panel (#67): once a site is picked, a row
//! offers the video in its own shape ("Original"), cropped to 9:16 at a
//! position, or over a blurred copy of itself. The choice is posting's to
//! remember, per site (`crate::posting::vertical`); a post reads it when
//! it begins and has its copy drawn by the editor's renderer.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, ElementId, Entity, Subscription, div};
use recorder_core::edit::vertical::Vertical;
use recorder_core::site_browser::sites::Listed;

use super::ShareView;
use crate::posting::posting;

/// The row of choices.
pub const ROW: &str = "share-vertical";
/// The three choices. Each is an element that says whether it is chosen,
/// around a button.
pub const ORIGINAL: &str = "share-vertical-original";
pub const CROP: &str = "share-vertical-crop";
pub const BLURRED: &str = "share-vertical-blurred";
/// Where along the picture the crop is taken, while Crop is chosen.
pub const POSITION: &str = "share-vertical-position";

/// What the row keeps between frames: the position slider, for the site
/// it was made for.
#[derive(Default)]
pub(super) struct Held {
    position: Option<(&'static str, Entity<SliderState>, Subscription)>,
}

impl ShareView {
    /// The row of 9:16 choices, when a site is picked for a video: not
    /// for a temporary link, which is the video as it is.
    pub(super) fn vertical_for_the_site(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.open.as_ref()?;
        let listed = self
            .site
            .chosen()
            .filter(|listed| !super::link::is_link(listed))?;
        Some(self.vertical_row(listed, cx))
    }

    /// The row of 9:16 choices for the site `listed`.
    fn vertical_row(&mut self, listed: &'static Listed, cx: &mut Context<Self>) -> AnyElement {
        let now = posting(cx).read(cx).vertical(listed);
        let at = match now {
            Some(Vertical::Crop { position }) => position as f32,
            _ => 0.5,
        };
        let is_current =
            matches!(&self.site.vertical.position, Some((name, ..)) if *name == listed.name);
        if !is_current {
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(1.)
                    .step(0.01)
                    .default_value(at)
            });
            let let_go = cx.subscribe(&slider, move |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Release(value) = event {
                    let position = f64::from(value.end());
                    this.choose_vertical(listed, Some(Vertical::Crop { position }), cx);
                }
            });
            self.site.vertical.position = Some((listed.name, slider, let_go));
        }
        let slider = self
            .site
            .vertical
            .position
            .as_ref()
            .map(|(_, slider, _)| slider.clone())
            .expect("just made");
        let position = f64::from(slider.read(cx).value().end());

        let choice = |id: &'static str, label: &'static str, vertical: Option<Vertical>| {
            let chosen = match (now, vertical) {
                (None, None) => true,
                (Some(now), Some(vertical)) => now.same_kind(vertical),
                _ => false,
            };
            div()
                .id(id)
                .role(gpui_kit::Role::RadioButton)
                .aria_label(label)
                .aria_selected(chosen)
                .test_support()
                .child(
                    Button::new(ElementId::Name(format!("{id}-button").into()))
                        .small()
                        .label(label)
                        .selected(chosen)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_vertical(listed, vertical, cx);
                        })),
                )
        };
        let crop = Vertical::Crop { position };
        let slider = matches!(now, Some(Vertical::Crop { .. })).then(|| {
            div()
                .id(POSITION)
                .test_support()
                .child(Slider::new(&slider).accessibility_label("Crop position"))
        });
        h_flex()
            .id(ROW)
            .test_support()
            .gap_2()
            .flex_wrap()
            .items_center()
            .child(
                Label::new(format!("Vertical 9:16 for {}", listed.label))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(choice(ORIGINAL, "Original", None))
            .child(choice(CROP, "Crop", Some(crop)))
            .child(choice(
                BLURRED,
                "Blurred background",
                Some(Vertical::Blurred),
            ))
            .children(slider.map(|slider| slider.w(gpui_kit::px(160.))))
            .into_any_element()
    }

    /// A choice in the row: remembered for the site at once.
    fn choose_vertical(
        &mut self,
        listed: &'static Listed,
        vertical: Option<Vertical>,
        cx: &mut Context<Self>,
    ) {
        posting(cx).update(cx, |posting, cx| posting.set_vertical(listed, vertical, cx));
        cx.notify();
    }
}
