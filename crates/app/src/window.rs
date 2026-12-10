//! The app's one window: a row of tabs, one per page, around the page shown.

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, Window, div};
use recorder_core::activity::Recent;
use recorder_core::engine::Status;

use crate::pages::activity::{self, ActivityPage, Report};
use crate::pages::settings::{self, SettingsPage};
use crate::pages::setup::{self, Checklist, SetupPage};
use crate::pages::status::{self, StatusPage};
use crate::pages::test_recording::{self, TestRecordingPage};
use crate::settings::SettingsStore;

pub const TITLE: &str = "ShadowPlay Recorder";
/// The element id of the row of tabs.
pub const PAGES: &str = "pages";

struct Page {
    /// Shown on the page's tab.
    name: &'static str,
    view: AnyView,
}

impl Page {
    fn new(name: &'static str, view: Entity<impl Render>) -> Self {
        Self {
            name,
            view: view.into(),
        }
    }
}

pub struct MainWindow {
    pages: Vec<Page>,
    /// The position in `pages` of the page shown.
    shown: usize,
}

impl MainWindow {
    pub fn new(
        status: Entity<Status>,
        checklist: Entity<Checklist>,
        activity: Entity<Recent>,
        report: Entity<Report>,
        settings: Entity<SettingsStore>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        // Every page, in the order of the tabs. A new page is one line here.
        let pages = vec![
            Page::new(
                status::PAGE,
                cx.new(|cx| StatusPage::new(status.clone(), cx)),
            ),
            Page::new(setup::PAGE, cx.new(|cx| SetupPage::new(checklist, cx))),
            Page::new(
                activity::PAGE,
                cx.new(|cx| ActivityPage::new(activity, report, cx)),
            ),
            Page::new(
                settings::PAGE,
                cx.new(|cx| SettingsPage::new(settings, status, window, cx)),
            ),
            Page::new(test_recording::PAGE, cx.new(|_| TestRecordingPage::new())),
        ];
        cx.new(|_| Self { pages, shown: 0 })
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = TabBar::new(PAGES)
            .selected_index(self.shown)
            .on_click(cx.listener(|window, page: &usize, _, cx| {
                window.shown = *page;
                cx.notify();
            }))
            .children(self.pages.iter().map(|page| Tab::new().label(page.name)));
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(tabs)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.pages[self.shown].view.clone()),
            )
    }
}
