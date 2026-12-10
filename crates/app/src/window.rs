//! The app's one window: a frame around the pages.

use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Window};
use recorder_core::engine::Status;

use crate::pages::status::StatusPage;
use crate::pages::test_recording::TestRecordingPage;

pub const TITLE: &str = "ShadowPlay Recorder";

pub struct MainWindow {
    status_page: Entity<StatusPage>,
    test_recording_page: Entity<TestRecordingPage>,
}

impl MainWindow {
    pub fn new(status: Entity<Status>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            status_page: cx.new(|cx| StatusPage::new(status, cx)),
            test_recording_page: cx.new(|_| TestRecordingPage::new()),
        })
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(self.status_page.clone())
            .child(self.test_recording_page.clone())
    }
}
