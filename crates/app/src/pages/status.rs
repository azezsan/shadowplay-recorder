//! The status page: the phase in words and the match id, live, the notice
//! if something is wrong with recording, and under them the update
//! controls and a button that takes a screenshot as the hotkey does.
//!
//! The notice is the one the engine thread found most important
//! (`recorder_core::notices`). It lives in an entity of its own
//! ([`ShownNotice`]), which the app's event handler keeps current.

use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, Subscription, Window};
use recorder_core::engine::Status;
use recorder_core::hotkeys::Action;
use recorder_core::notices::Notice;

use crate::pages::update::UpdateControls;
use crate::settings::SettingsStore;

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
/// The element id of the button that takes a screenshot.
pub const SCREENSHOT: &str = "take-screenshot";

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
    /// How the page reaches the engine.
    settings: Entity<SettingsStore>,
    _status_changed: Subscription,
    _notice_changed: Subscription,
}

impl StatusPage {
    pub fn new(
        status: Entity<Status>,
        settings: Entity<SettingsStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let _status_changed = cx.observe(&status, |_, _, cx| cx.notify());
        let notice = ShownNotice::of(cx);
        let _notice_changed = cx.observe(&notice, |_, _, cx| cx.notify());
        Self {
            status,
            update: cx.new(UpdateControls::new),
            notice,
            settings,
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
            // Screenshots (#83). The engine does the rest, as for the key:
            // the activity says what came of it.
            .child(
                h_flex().child(
                    Button::new(SCREENSHOT)
                        .label(Action::Screenshot.name())
                        .outline()
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.settings.read(cx).act(Action::Screenshot);
                        })),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use recorder_core::hotkeys::Action;

    use super::*;
    use crate::app::tests::{open_page, start_app_with};
    use crate::engine::EngineRequest;
    use crate::library::LibraryFiles;
    use crate::settings::SettingsStore;

    #[gpui_kit::test]
    fn the_screenshot_button_asks_the_engine_for_one_as_the_key_does(cx: &mut TestAppContext) {
        let (requests, engine) = mpsc::channel();
        let store = SettingsStore {
            engine: Some(requests),
            ..SettingsStore::detached(Default::default())
        };
        let _events = start_app_with(store, LibraryFiles::in_memory(), None, false, cx);
        open_page(PAGE, cx);

        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            assert_eq!(
                window.find(SCREENSHOT).label().as_deref(),
                Some("Take a screenshot")
            );
            window.click(SCREENSHOT, cx);
        })
        .unwrap();
        cx.run_until_parked();

        let asked: Vec<_> = engine.try_iter().collect();
        assert!(
            matches!(asked[..], [EngineRequest::Act(Action::Screenshot)]),
            "one screenshot was asked for"
        );
    }
}
