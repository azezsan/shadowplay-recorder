//! The app's one window: a sidebar that names every page, beside the page
//! shown, above both the player while a video is open or the picture
//! viewer while a screenshot is, above those the editor while a video is
//! edited, above them the share panel, and above everything the card
//! that sends to a phone.
//!
//! The library is the first page and the one the window opens on. The
//! sidebar keeps its width, so every page is one click away at any window
//! size.

use gpui_kit::assets::IconName;
use gpui_kit::component::label::Label;
use gpui_kit::component::sidebar::{Sidebar, SidebarCollapsible, SidebarMenu, SidebarMenuItem};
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
use crate::pages::quality::{self, QualityPage};
use crate::pages::settings::{self, SettingsPage};
use crate::pages::setup::{self, Checklist, SetupPage};
use crate::pages::sound::{self, SoundPage};
use crate::pages::status::{self, StatusPage};
use crate::player::{PlayerEvent, PlayerView};
use crate::settings::SettingsStore;
use crate::share::phone::{PhoneEvent, PhoneView};
use crate::share::{ShareEvent, ShareView};
use crate::viewer::PictureView;
// The editor (#61).
use crate::editor::{EditorEvent, EditorView};
// A screenshot's editor (#72).
use crate::editor::picture::{PictureEditor, PictureEditorEvent};

// Posting (#53).
use crate::pages::accounts::{self, AccountsPage};
use crate::posting::line::{self, PostLine};

/// The app's name (#23), on its window, its site windows and its tray.
pub const TITLE: &str = "Valet";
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
    settings: Entity<SettingsPage>,
    /// Drawn over the sidebar and the page while a video is open.
    player: Entity<PlayerView>,
    _asked_in_the_player: Subscription,
    /// Drawn over the sidebar and the page while a screenshot is open
    /// (#41).
    viewer: Entity<PictureView>,
    _asked_in_the_viewer: Subscription,
    /// Drawn over everything while a video is being shared.
    share: Entity<ShareView>,
    _share_closed: Subscription,
    /// What became of the last save of a clip, for a few seconds.
    confirmation: Entity<instant_replay::Shown>,
    _confirmation_changed: Subscription,
    /// Drawn over the pages and the player while a video is edited (#61).
    editor: Entity<EditorView>,
    _editor_closed: Subscription,
    /// Drawn over the pages, the viewer and the editor while a screenshot
    /// is edited (#72).
    picture_editor: Entity<PictureEditor>,
    _picture_editor_closed: Subscription,
    // Send to phone (#51).
    /// The card with the QR code, drawn over everything, the share panel
    /// too.
    phone: Entity<PhoneView>,
    _phone_closed: Subscription,

    // Posting (#53).
    /// The status line under the pages, while there is a post.
    post_line: Entity<PostLine>,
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
        let games_page = cx.new(|cx| GamesPage::new(settings.clone(), cx));
        let capture_settings = settings.clone();
        let settings_page = cx.new(|cx| {
            SettingsPage::new(
                settings.clone(),
                status.clone(),
                library_files.clone(),
                window,
                cx,
            )
        });
        let share_settings = settings.clone();
        let (editor_settings, editor_files) = (settings.clone(), library_files.clone());
        // A screenshot's editor (#72).
        let picture_editor_files = library_files.clone();
        let replay_settings = settings.clone();
        let sound_settings = settings.clone();
        let confirmation = Confirmation::of(cx);
        let phone_settings = settings.clone();
        let library = cx.new(|cx| LibraryPage::new(settings.clone(), library_files, cx));
        let status_settings = settings.clone();
        // Every page, in the order of the sidebar. A new page is one line
        // here.
        let pages = vec![
            Page::new(library::PAGE, IconName::Film, library.clone()),
            Page::new(
                status::PAGE,
                IconName::Gauge,
                cx.new(|cx| StatusPage::new(status.clone(), status_settings, cx)),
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
            Page::new(settings::PAGE, IconName::Settings, settings_page.clone()),
            Page::new(games::PAGE, IconName::Gamepad2, games_page),
            Page::new(
                capture::PAGE,
                IconName::Monitor,
                cx.new(|cx| CapturePage::new(capture_settings, cx)),
            ),
            Page::new(
                hotkeys::PAGE,
                IconName::Keyboard,
                cx.new(|cx| HotkeysPage::new(settings.clone(), window, cx)),
            ),
            // Quality and encoders (#78).
            Page::new(
                quality::PAGE,
                IconName::SlidersHorizontal,
                cx.new(|cx| QualityPage::new(settings, window, cx)),
            ),
            // Sound tracks (#79).
            Page::new(
                sound::PAGE,
                IconName::AudioLines,
                cx.new(|cx| SoundPage::new(sound_settings, window, cx)),
            ),
            // Instant replay (#81).
            Page::new(
                instant_replay::PAGE,
                IconName::Rewind,
                cx.new(|cx| InstantReplayPage::new(replay_settings, cx)),
            ),
            // The sites' accounts (#53).
            Page::new(
                accounts::PAGE,
                IconName::CircleUser,
                cx.new(AccountsPage::new),
            ),
        ];
        // A video asked for before the window opened is taken by the
        // player as it is made.
        let player = cx.new(PlayerView::new);
        // What is asked in the player about the item it plays is the
        // library's to do: the library owns the items.
        let asked_in_the_player = cx.subscribe(&player, {
            let library = library.clone();
            move |_, event: &PlayerEvent, cx| {
                // Sharing is the share panel's.
                if event.request == crate::player::ItemRequest::Share {
                    return crate::share::open(event.path.clone(), cx);
                }
                // Editing is the editor's (#61). The player plays only
                // what is here, so there is nothing to download.
                if event.request == crate::player::ItemRequest::Edit {
                    return crate::editor::open(event.path.clone(), cx);
                }
                library.update(cx, |library, cx| library.asked_in_the_player(event, cx));
            }
        });
        // The picture viewer (#41) asks about its item the same way.
        let viewer = cx.new(PictureView::new);
        let asked_in_the_viewer = cx.subscribe(&viewer, {
            let library = library.clone();
            move |_, event: &PlayerEvent, cx| {
                // Editing is the picture editor's (#72). The viewer shows
                // only what is here.
                if event.request == crate::player::ItemRequest::Edit {
                    return crate::editor::picture::open(event.path.clone(), cx);
                }
                library.update(cx, |library, cx| library.asked_in_the_player(event, cx));
            }
        });
        // The share panel, and the player under it getting the keyboard
        // and the sound back when the panel closes.
        let share = cx.new(|cx| ShareView::new(share_settings, cx));
        let share_closed = cx.subscribe(&share, {
            let player = player.clone();
            move |_, event: &ShareEvent, cx| match event {
                ShareEvent::Closed => player.update(cx, PlayerView::uncovered),
            }
        });
        // The editor (#61), and the player under it getting the keyboard
        // and the sound back when it is left.
        let editor = cx.new(|cx| EditorView::new(editor_settings, editor_files, cx));
        let editor_closed = cx.subscribe(&editor, {
            let player = player.clone();
            move |_, event: &EditorEvent, cx| match event {
                EditorEvent::Closed => player.update(cx, PlayerView::uncovered),
                // Export options (#63): the player lets go of a video
                // that is being replaced by its export.
                EditorEvent::Replacing(video) => {
                    if player.read(cx).playing() == Some(video.as_path()) {
                        crate::player::close(cx);
                    }
                }
            }
        });
        // A screenshot's editor (#72), and the viewer under it getting the
        // keyboard back when it is left.
        let picture_editor = cx.new(|cx| PictureEditor::new(picture_editor_files, cx));
        let picture_editor_closed = cx.subscribe(&picture_editor, {
            let viewer = viewer.clone();
            move |_, event: &PictureEditorEvent, cx| match event {
                PictureEditorEvent::Closed => viewer.update(cx, PictureView::uncovered),
            }
        });
        // Send to phone (#51). What was under the card gets the keyboard
        // back when it closes: the share panel, or else the player.
        let phone = cx.new(|cx| PhoneView::new(phone_settings, cx));
        let phone_closed = cx.subscribe(&phone, {
            let (share, player) = (share.clone(), player.clone());
            move |_, event: &PhoneEvent, cx| match event {
                PhoneEvent::Closed if share.read(cx).is_open() => {
                    share.update(cx, ShareView::uncovered);
                }
                PhoneEvent::Closed => player.update(cx, PlayerView::uncovered),
            }
        });
        cx.new(|cx| Self {
            pages,
            shown: 0,
            library,
            settings: settings_page,
            player,
            _asked_in_the_player: asked_in_the_player,
            viewer,
            _asked_in_the_viewer: asked_in_the_viewer,
            share,
            _share_closed: share_closed,
            _confirmation_changed: cx.observe(&confirmation, |_, _, cx| cx.notify()),
            confirmation,
            editor,
            _editor_closed: editor_closed,
            picture_editor,
            _picture_editor_closed: picture_editor_closed,
            phone,
            _phone_closed: phone_closed,
            post_line: cx.new(|cx| PostLine::new(line::MAIN, cx)),
        })
    }

    /// Brings the page at `place` in the sidebar forward.
    fn show(&mut self, place: usize, cx: &mut Context<Self>) {
        self.shown = place;
        if self.pages[place].name == library::PAGE {
            self.library.update(cx, LibraryPage::opened);
        }
        if self.pages[place].name == settings::PAGE {
            self.settings.update(cx, SettingsPage::opened);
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
        let pages = h_flex()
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
            );
        // The pages, and under them the line that follows a post (#53).
        let pages = v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().w_full().child(pages))
            .child(self.post_line.clone());
        div()
            .relative()
            .size_full()
            .child(pages)
            .child(self.player.clone())
            .child(self.viewer.clone())
            // The editor (#61) is over the player and under the share
            // panel.
            .child(self.editor.clone())
            // A screenshot's editor (#72), over the viewer.
            .child(self.picture_editor.clone())
            .child(self.share.clone())
            .child(self.phone.clone())
    }
}

/// How a test reaches a page: by a click on its name in the sidebar.
#[cfg(test)]
pub(crate) mod testing {
    use gpui_kit::test::{TestEventExt, TestWindowExt};
    use gpui_kit::{App, MouseButton, Window};

    use std::time::Duration;

    use super::PAGES;

    /// How long a test waits for work done on threads in real time (a
    /// decode, an export, a copy, a post) before it fails. Only a failing
    /// test waits this long; it is wide because Windows CI draws in
    /// software, and a 1080×1920 export there takes tens of seconds.
    pub(crate) const REAL_WORK_WITHIN: Duration = Duration::from_secs(120);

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
