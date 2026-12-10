//! The app's one window: a row of tabs, one per page, around the page that
//! is shown.

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, Window, div};
use recorder_core::engine::Status;

use crate::pages::settings::SettingsPage;
use crate::pages::status::StatusPage;
use crate::settings::SettingsStore;

pub const TITLE: &str = "ShadowPlay Recorder";
/// The element id of the row of tabs. A tab's own id is its place in the
/// row, from 0.
pub const PAGES: &str = "pages";

pub struct MainWindow {
    /// Each page's tab label and view, in the order of the tabs.
    pages: Vec<(&'static str, AnyView)>,
    shown: usize,
}

impl MainWindow {
    pub fn new(
        status: Entity<Status>,
        settings: Entity<SettingsStore>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        // The pages. A new page is one line here.
        let pages = vec![
            (
                "Status",
                cx.new(|cx| StatusPage::new(status.clone(), cx)).into(),
            ),
            (
                "Settings",
                cx.new(|cx| SettingsPage::new(settings, status, window, cx))
                    .into(),
            ),
        ];
        cx.new(|_| Self { pages, shown: 0 })
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                TabBar::new(PAGES)
                    .selected_index(self.shown)
                    .children(self.pages.iter().map(|(label, _)| Tab::new().label(*label)))
                    .on_click(cx.listener(|this, page: &usize, _, cx| {
                        this.shown = *page;
                        cx.notify();
                    })),
            )
            .child(
                // A page fills what is left and scrolls its own content.
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.pages[self.shown].1.clone()),
            )
    }
}
