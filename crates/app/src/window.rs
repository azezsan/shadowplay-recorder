//! The app's one window: a sidebar that names every page, beside the page
//! shown.
//!
//! The library is the first page and the one the window opens on. The
//! sidebar keeps its width, so every page is one click away at any window
//! size.

use gpui_kit::assets::IconName;
use gpui_kit::component::sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, Pixels, Subscription, Window, div, px};
use recorder_core::activity::Recent;
use recorder_core::engine::Status;

use crate::library::LibraryFiles;
use crate::pages::activity::{self, ActivityPage, Report};
use crate::pages::capture::{self, CapturePage};
use crate::pages::games::{self, GamesPage};
use crate::pages::hotkeys::{self, HotkeysPage};
use crate::pages::instant_replay::{self, Confirmation, InstantReplayPage};
use crate::pages::library::{self, LibraryPage};
use crate::pages::player::{self, PlayerPage};
use crate::pages::settings::{self, SettingsPage};
use crate::pages::setup::{self, Checklist, SetupPage};
use crate::pages::status::{self, StatusPage};
use crate::settings::SettingsStore;

pub const TITLE: &str = "ShadowPlay Recorder";
/// The element id of the sidebar that lists the pages.
pub const PAGES: &str = "pages";
/// The sidebar's width. A page gets the rest of the window.
pub const SIDEBAR_WIDTH: Pixels = px(190.);
/// The size the window opens at, and the least it can be made: room for
/// the sidebar and three cards of the library, and for one.
pub const SIZE: (f32, f32) = (1100., 720.);
pub const LEAST_SIZE: (f32, f32) = (640., 520.);

struct Page {
    /// Shown in the sidebar.
    name: &'static str,
    icon: IconName,
    view: AnyView,
}

impl Page {
    fn new(name: &'static str, icon: IconName, view: Entity<impl Render>) -> Self {
        Self {
            name,
            icon,
            view: view.into(),
        }
    }
}

pub struct MainWindow {
    pages: Vec<Page>,
    /// The position in `pages` of the page shown.
    shown: usize,
    library: Entity<LibraryPage>,
    /// What became of the last save of a clip, for a few seconds.
    confirmation: Entity<instant_replay::Shown>,
    _video_asked_for: Subscription,
    _confirmation_changed: Subscription,
}

impl MainWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        status: Entity<Status>,
        checklist: Entity<Checklist>,
        activity: Entity<Recent>,
        report: Entity<Report>,
        settings: Entity<SettingsStore>,
        library_files: LibraryFiles,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        // Read before the player page is made, which takes the video.
        let video = player::asked(cx);
        let video_waiting = video.read(cx).is_waiting();
        let games_page = cx.new(|cx| GamesPage::new(settings.clone(), cx));
        let capture_settings = settings.clone();
        let replay_settings = settings.clone();
        let confirmation = Confirmation::of(cx);
        let library = cx.new(|cx| LibraryPage::new(settings.clone(), library_files, cx));
        // Every page, in the order of the sidebar. A new page is one line
        // here.
        let pages = vec![
            Page::new(library::PAGE, IconName::Film, library.clone()),
            Page::new(
                status::PAGE,
                IconName::Gauge,
                cx.new(|cx| StatusPage::new(status.clone(), cx)),
            ),
            Page::new(
                setup::PAGE,
                IconName::ListChecks,
                cx.new(|cx| SetupPage::new(checklist, cx)),
            ),
            Page::new(
                activity::PAGE,
                IconName::ScrollText,
                cx.new(|cx| ActivityPage::new(activity, report, cx)),
            ),
            Page::new(
                settings::PAGE,
                IconName::Settings,
                cx.new(|cx| SettingsPage::new(settings.clone(), status, window, cx)),
            ),
            Page::new(player::PAGE, IconName::Play, cx.new(PlayerPage::new)),
            Page::new(games::PAGE, IconName::Gamepad2, games_page),
            Page::new(
                capture::PAGE,
                IconName::Monitor,
                cx.new(|cx| CapturePage::new(capture_settings, cx)),
            ),
            Page::new(
                hotkeys::PAGE,
                IconName::Keyboard,
                cx.new(|cx| HotkeysPage::new(settings, window, cx)),
            ),
            // Instant replay (#81).
            Page::new(
                instant_replay::PAGE,
                IconName::Rewind,
                cx.new(|cx| InstantReplayPage::new(replay_settings, cx)),
            ),
        ];
        // Asking for a video to be played brings the player page forward,
        // also when it was asked for before the window opened.
        let player_page = pages.iter().position(|page| page.name == player::PAGE);
        let shown = player_page.filter(|_| video_waiting).unwrap_or(0);
        cx.new(|cx| Self {
            pages,
            shown,
            library,
            _confirmation_changed: cx.observe(&confirmation, |_, _, cx| cx.notify()),
            confirmation,
            _video_asked_for: cx.observe(&video, move |window: &mut Self, _, cx| {
                window.shown = player_page.unwrap_or(window.shown);
                cx.notify();
            }),
        })
    }

    /// Brings the page at `place` in the sidebar forward.
    fn show(&mut self, place: usize, cx: &mut Context<Self>) {
        self.shown = place;
        if self.pages[place].name == library::PAGE {
            self.library.update(cx, LibraryPage::opened);
        }
        cx.notify();
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window = cx.entity();
        let pages = self.pages.iter().enumerate().map(|(place, page)| {
            let window = window.clone();
            SidebarMenuItem::new(page.name)
                .id(place)
                .icon(page.icon)
                .active(place == self.shown)
                .on_click(move |_, _, cx| window.update(cx, |window, cx| window.show(place, cx)))
        });
        let theme = cx.theme();
        let confirmation = self.confirmation.read(cx).said.clone().map(|said| {
            let colour = if said.saved {
                theme.success
            } else {
                theme.warning
            };
            div()
                .w_full()
                .px_6()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    Label::new(said.text)
                        .id(instant_replay::CONFIRMATION)
                        .text_sm()
                        .text_color(colour),
                )
        });
        let sidebar = Sidebar::new(PAGES)
            .collapsible(SidebarCollapsible::None)
            .w(SIDEBAR_WIDTH)
            .child(SidebarMenu::new().children(pages));
        h_flex()
            .size_full()
            .items_start()
            .bg(cx.theme().background)
            .child(sidebar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(confirmation)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(self.pages[self.shown].view.clone()),
                    ),
            )
    }
}

/// How a test reaches a page: by a click on its name in the sidebar.
#[cfg(test)]
pub(crate) mod testing {
    use gpui_kit::test::{TestEventExt, TestWindowExt};
    use gpui_kit::{App, MouseButton, Window};

    use super::PAGES;

    /// Clicks the sidebar's entry named `page` and draws the window.
    pub(crate) fn open_page(page: &str, window: &mut Window, cx: &mut App) {
        window.render_frame(cx);
        let entry = window.within(PAGES).find_by_label(page);
        assert!(entry.visible(), "{page} is not in view in the sidebar");
        let middle = entry.bounds().center();
        window.pointer_down(middle, MouseButton::Left, cx);
        window.pointer_up(middle, MouseButton::Left, cx);
        window.render_frame(cx);
    }
}
