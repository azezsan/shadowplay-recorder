//! The app's one window: a row of tabs, one per page, over the page that
//! is chosen.

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, Window};
use recorder_core::activity::Recent;
use recorder_core::engine::Status;

use crate::pages::activity::{ActivityPage, Report};
use crate::pages::status::StatusPage;

pub const TITLE: &str = "ShadowPlay Recorder";
/// The element id of the row of tabs. A tab is the element at its place in
/// [`MainWindow`]'s list of pages, counted from 0.
pub const PAGES: &str = "pages";

pub struct MainWindow {
    /// Each page under its tab's label, in the order of the tabs.
    pages: Vec<(&'static str, AnyView)>,
    shown: usize,
}

impl MainWindow {
    pub fn new(
        status: Entity<Status>,
        activity: Entity<Recent>,
        report: Entity<Report>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| Self {
            // The one list of pages: a new page is a new line here.
            pages: vec![
                ("Status", cx.new(|cx| StatusPage::new(status, cx)).into()),
                (
                    "Activity",
                    cx.new(|cx| ActivityPage::new(activity, report, cx)).into(),
                ),
            ],
            shown: 0,
        })
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.pages.iter().map(|(label, _)| Tab::new().label(*label));
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                TabBar::new(PAGES)
                    .selected_index(self.shown)
                    .children(tabs)
                    .on_click(cx.listener(|this, index, _, cx| {
                        this.shown = *index;
                        cx.notify();
                    })),
            )
            .child(self.pages[self.shown].1.clone())
    }
}
