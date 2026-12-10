//! The status page: the phase in words and the match id, live, the notice
//! if something is wrong with recording, and under them the update
//! controls.
//!
//! The notice is the one the engine thread found most important
//! (`recorder_core::notices`). It lives in an entity of its own
//! ([`ShownNotice`]), which the app's event handler keeps current.

use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, Subscription, Window};
use recorder_core::engine::Status;
use recorder_core::notices::Notice;

use crate::pages::update::UpdateControls;

/// The page's name on its tab.
pub const PAGE: &str = "Status";
/// The element id of the phase's label.
pub const PHASE: &str = "phase";
/// The element id of the match id.
pub const MATCH_ID: &str = "match-id";
/// Shown in place of the match id outside a match.
pub const NO_MATCH: &str = "No match";
/// The element id of the notice. The page has none while nothing is wrong.
pub const NOTICE: &str = "notice";

/// The notice the Status page shows, whether or not a window is open.
#[derive(Clone)]
pub struct ShownNotice(Entity<Option<Notice>>);

impl Global for ShownNotice {}

impl ShownNotice {
    /// The app's one notice, made on first use.
    fn of(cx: &mut App) -> Entity<Option<Notice>> {
        if let Some(shown) = cx.try_global::<Self>() {
            return shown.0.clone();
        }
        let notice = cx.new(|_| None);
        cx.set_global(Self(notice.clone()));
        notice
    }

    /// Shows `notice` from now on, or none.
    pub fn set(notice: Option<Notice>, cx: &mut App) {
        Self::of(cx).update(cx, |shown, cx| {
            *shown = notice;
            cx.notify();
        });
    }
}

pub struct StatusPage {
    status: Entity<Status>,
    update: Entity<UpdateControls>,
    notice: Entity<Option<Notice>>,
    _status_changed: Subscription,
    _notice_changed: Subscription,
}

impl StatusPage {
    pub fn new(status: Entity<Status>, cx: &mut Context<Self>) -> Self {
        let _status_changed = cx.observe(&status, |_, _, cx| cx.notify());
        let notice = ShownNotice::of(cx);
        let _notice_changed = cx.observe(&notice, |_, _, cx| cx.notify());
        Self {
            status,
            update: cx.new(UpdateControls::new),
            notice,
            _status_changed,
            _notice_changed,
        }
    }
}

impl Render for StatusPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status.read(cx);
        let phase = status.label.clone();
        let match_id = status.match_id.clone();
        let notice = self.notice.read(cx).as_ref().map(Notice::text);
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
            .children(notice.map(|notice| {
                Label::new(notice)
                    .id(NOTICE)
                    .text_sm()
                    .text_color(cx.theme().warning)
            }))
            .child(self.update.clone())
    }
}
