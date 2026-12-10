//! The app's one window: a row of tabs, one per page, around the page shown.

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, Subscription, Window, div};
use recorder_core::activity::Recent;
use recorder_core::engine::Status;

use crate::pages::activity::{self, ActivityPage, Report};
use crate::pages::player::{self, PlayerPage};
use crate::pages::quality::{self, QualityPage};
use crate::pages::settings::{self, SettingsPage};
use crate::pages::setup::{self, Checklist, SetupPage};
use crate::pages::status::{self, StatusPage};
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
    _video_asked_for: Subscription,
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
        // Read before the player page is made, which takes the video.
        let video = player::asked(cx);
        let video_waiting = video.read(cx).is_waiting();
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
                cx.new(|cx| SettingsPage::new(settings.clone(), status, window, cx)),
            ),
            Page::new(player::PAGE, cx.new(PlayerPage::new)),
            // Quality and encoders (#78). After the pages the tests of
            // other pages reach by their place.
            Page::new(
                quality::PAGE,
                cx.new(|cx| QualityPage::new(settings, window, cx)),
            ),
        ];
        // Asking for a video to be played brings the player page forward,
        // also when it was asked for before the window opened.
        let player_page = pages.iter().position(|page| page.name == player::PAGE);
        let shown = player_page.filter(|_| video_waiting).unwrap_or(0);
        cx.new(|cx| Self {
            pages,
            shown,
            _video_asked_for: cx.observe(&video, move |window: &mut Self, _, cx| {
                window.shown = player_page.unwrap_or(window.shown);
                cx.notify();
            }),
        })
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
