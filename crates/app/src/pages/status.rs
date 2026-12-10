//! The status page: the phase in words and the match id, live, and under
//! them the update controls.

use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};
use recorder_core::engine::Status;

use crate::pages::update::UpdateControls;

/// The page's name on its tab.
pub const PAGE: &str = "Status";
/// The element id of the phase's label.
pub const PHASE: &str = "phase";
/// The element id of the match id.
pub const MATCH_ID: &str = "match-id";
/// Shown in place of the match id outside a match.
pub const NO_MATCH: &str = "No match";

pub struct StatusPage {
    status: Entity<Status>,
    update: Entity<UpdateControls>,
    _status_changed: Subscription,
}

impl StatusPage {
    pub fn new(status: Entity<Status>, cx: &mut Context<Self>) -> Self {
        let _status_changed = cx.observe(&status, |_, _, cx| cx.notify());
        Self {
            status,
            update: cx.new(UpdateControls::new),
            _status_changed,
        }
    }
}

impl Render for StatusPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status.read(cx);
        let phase = status.label.clone();
        let match_id = status.match_id.clone();
        v_flex()
            .gap_2()
            .p_6()
            .child(Label::new(phase).id(PHASE).text_xl())
            .child(
                v_flex()
                    .child(
                        Label::new("Match id")
                            .text_sm()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(Label::new(match_id.unwrap_or_else(|| NO_MATCH.into())).id(MATCH_ID)),
            )
            .child(self.update.clone())
    }
}
