//! The app's one window: a row of tabs and the page of the chosen one.

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, Subscription, Window, div};
use recorder_core::engine::Status;

use crate::pages::player::{self, PlayerPage};
use crate::pages::status::StatusPage;

pub const TITLE: &str = "ShadowPlay Recorder";
/// The element id of the tab bar. A tab's own id is its place in it.
pub const PAGES: &str = "pages";
/// The player page's place among the tabs.
pub const PLAYER_TAB: usize = 1;

pub struct MainWindow {
    /// The pages in tab order, each with its tab's name.
    pages: Vec<(&'static str, AnyView)>,
    /// Which page is on show.
    page: usize,
    _video_asked_for: Subscription,
}

impl MainWindow {
    pub fn new(status: Entity<Status>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            // Asking for a video to be played brings its page to the front.
            let video = player::asked(cx);
            let page = if video.read(cx).is_waiting() {
                PLAYER_TAB
            } else {
                0
            };
            Self {
                // A new page is one line here.
                pages: vec![
                    ("Status", cx.new(|cx| StatusPage::new(status, cx)).into()),
                    ("Player", cx.new(PlayerPage::new).into()),
                ],
                page,
                _video_asked_for: cx.observe(&video, |this: &mut Self, _, cx| {
                    this.page = PLAYER_TAB;
                    cx.notify();
                }),
            }
        })
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.pages.iter().map(|(name, _)| Tab::new().label(*name));
        let show = cx.listener(|this, page: &usize, _, cx| {
            this.page = *page;
            cx.notify();
        });
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                TabBar::new(PAGES)
                    .selected_index(self.page)
                    .children(tabs)
                    .on_click(show),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.pages[self.page].1.clone()),
            )
    }
}
