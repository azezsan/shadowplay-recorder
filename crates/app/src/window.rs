//! The app's one window: a row of tabs and the page of the chosen one.

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, Window, div};
use recorder_core::engine::Status;

use crate::pages::player::PlayerPage;
use crate::pages::status::StatusPage;

pub const TITLE: &str = "ShadowPlay Recorder";
/// The element id of the tab bar. A tab's own id is its place in it.
pub const PAGES: &str = "pages";
/// The player page's place among the tabs.
#[cfg(test)]
pub const PLAYER_TAB: usize = 1;

pub struct MainWindow {
    /// The pages in tab order, each with its tab's name.
    pages: Vec<(&'static str, AnyView)>,
    /// Which page is on show.
    page: usize,
}

impl MainWindow {
    pub fn new(status: Entity<Status>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            // A new page is one line here.
            pages: vec![
                ("Status", cx.new(|cx| StatusPage::new(status, cx)).into()),
                ("Player", cx.new(PlayerPage::new).into()),
            ],
            page: 0,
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
