//! The library page: everything in the recordings folder as cards, newest
//! first under day headings, with a filter bar and a menu of games.
//!
//! What is listed, how it is grouped and what each card says is the
//! core's (`recorder_core::library`). The page does the rest:
//!
//! - It scans on a background thread when it is opened, when the
//!   recordings folder in the settings changes, and when the folder itself
//!   changes and goes quiet (`library::watch`).
//! - It draws only the rows in view (a virtual list), so a folder of
//!   thousands of items costs what a screenful does.
//! - It makes thumbnails for the cards in view only, two at a time, on
//!   background threads (`crate::library::thumbnail`), and holds at most
//!   `THUMBNAILS_HELD` of them. They are kept by the item's key, so a
//!   rescan that finds a file unchanged keeps its thumbnail.
//!
//! Clicking a video's card plays it in the player, over the page; the
//! player's previous and next are the video's neighbours among the cards
//! shown. A screenshot opens in the system's own viewer until the app has
//! one.
//!
//! A match recording's card says which match it is of, and its right-click
//! menu copies that match id. The search box narrows the cards as the user
//! types, by title, game and match id (`library::Filter::finds`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{
    ActiveTheme, Icon, Selectable, Sizable, StyledExt, VirtualListScrollHandle, h_flex, v_flex,
    v_virtual_list,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, ElementId, Entity, ObjectFit, Pixels, RenderImage,
    Size, Subscription, Window, div, img, px, size,
};
use jiff::tz::TimeZone;
use recorder_core::library::{
    self, Heading, Item, Listing, Row, Show, THUMBNAILS_HELD, Watcher, length_text, match_text,
    size_text, when_text,
};

use crate::library::{LibraryFiles, Made, thumbnail};
use crate::player::{self, ItemRequest, PlayerEvent};
use crate::settings::SettingsStore;
use crate::window::SIDEBAR_WIDTH;

/// The page's name in the sidebar.
pub const PAGE: &str = "Library";
/// Element ids of what the page shows.
pub const SHOW_ALL: &str = "library-show-all";
pub const SHOW_VIDEOS: &str = "library-show-videos";
pub const SHOW_SCREENSHOTS: &str = "library-show-screenshots";
/// The button that opens the menu of games. Its label says what is shown.
pub const GAMES: &str = "library-games";
/// The text shown in place of the cards: no folder, an empty library, or
/// a filter that leaves nothing.
pub const MESSAGE: &str = "library-message";
pub const LIST: &str = "library-list";

/// What an empty library says.
pub const EMPTY: &str =
    "No recordings yet. Play a game with the app running, and its recording appears here.";
pub const NO_FOLDER: &str = "Choose a recordings folder in Settings to see your recordings here.";

/// The element ids of a card's parts. `place` is the item's place in the
/// whole library, newest first, whatever the filter.
pub fn card_id(place: usize) -> ElementId {
    ("library-card", place).into()
}
pub fn title_id(place: usize) -> ElementId {
    ("library-title", place).into()
}
/// When the item was made and its size, on one line.
pub fn details_id(place: usize) -> ElementId {
    ("library-details", place).into()
}
/// A video's length badge.
pub fn length_id(place: usize) -> ElementId {
    ("library-length", place).into()
}
/// A screenshot's camera icon.
pub fn camera_id(place: usize) -> ElementId {
    ("library-camera", place).into()
}
pub fn new_id(place: usize) -> ElementId {
    ("library-new", place).into()
}
pub fn thumbnail_id(place: usize) -> ElementId {
    ("library-thumbnail", place).into()
}
/// The heading of the row at `row`, counted from the top of the list.
pub fn heading_id(row: usize) -> ElementId {
    ("library-heading", row).into()
}

// #44: the match id and the search.
/// The search box.
pub const SEARCH: &str = "library-search";
/// The entry of a match recording's right-click menu that copies its match
/// id.
pub const MENU_COPY_MATCH_ID: &str = "Copy match id";
/// A match recording's match, on its thumbnail.
pub fn match_id(place: usize) -> ElementId {
    ("library-match", place).into()
}
/// The search box's width, in pixels.
const SEARCH_WIDTH: f32 = 220.;

/// The space around the page's content and between two cards, in pixels.
const PADDING: f32 = 24.;
const GAP: f32 = 12.;
const HEADING_HEIGHT: f32 = 40.;
/// The height of a card's two lines of text under its thumbnail.
const CARD_TEXT_HEIGHT: f32 = 48.;
/// How often the page looks whether the watcher saw the folder change.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// How many thumbnails are made at once.
const MAKING_AT_ONCE: usize = 2;

pub struct LibraryPage {
    settings: Entity<SettingsStore>,
    files: LibraryFiles,
    /// The recordings folder being shown.
    folder: Option<PathBuf>,
    /// Why the folder could not be read, in place of the cards.
    unreadable: Option<String>,
    listing: Listing,
    layout: Layout,
    scroll: VirtualListScrollHandle,
    scanning: bool,
    /// The folder changed while it was being scanned.
    scan_again: bool,
    /// Thumbnails by item key. `None` is a file no picture came from.
    thumbnails: HashMap<String, Option<Arc<RenderImage>>>,
    /// The keys of `thumbnails`, oldest first.
    held: VecDeque<String>,
    making: HashSet<String>,
    /// Held to keep the folder watched.
    watcher: Option<Watcher>,
    /// Set by the watcher's thread when the folder changed and went quiet.
    folder_changed: Arc<AtomicBool>,
    _settings_changed: Subscription,
    /// The search box (#44), made by the first draw, which has the window
    /// a text field needs.
    search: Option<(Entity<InputState>, Subscription)>,
}

/// The rows of the page for one width, and each row's size.
#[derive(Default)]
struct Layout {
    /// The content's width the rows were laid out for.
    width: f32,
    rows: Rc<Vec<Row>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    card_width: f32,
    /// False when the listing changed since the rows were made.
    current: bool,
}

impl LibraryPage {
    pub fn new(
        settings: Entity<SettingsStore>,
        files: LibraryFiles,
        cx: &mut Context<Self>,
    ) -> Self {
        let _settings_changed = cx.observe(&settings, |page, _, cx| page.follow_settings(cx));
        // The watcher's thread only sets a flag, and the page looks at it
        // a few times a second. Waking the page from that thread would be
        // shorter, and GPUI's test scheduler refuses a wake-up from a
        // thread it does not run.
        let folder_changed = Arc::new(AtomicBool::new(false));
        cx.spawn(async move |page, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let looked = page.update(cx, |page, cx| {
                    if page.folder_changed.swap(false, Ordering::Relaxed) {
                        page.rescan(cx);
                    }
                });
                if looked.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut page = Self {
            settings,
            files,
            folder: None,
            unreadable: None,
            listing: Listing::default(),
            layout: Layout::default(),
            scroll: VirtualListScrollHandle::new(),
            scanning: false,
            scan_again: false,
            thumbnails: HashMap::new(),
            held: VecDeque::new(),
            making: HashSet::new(),
            watcher: None,
            folder_changed,
            _settings_changed,
            search: None,
        };
        page.follow_settings(cx);
        page
    }

    /// The page was brought forward: nothing is new any more, and the
    /// folder is read again.
    pub fn opened(&mut self, cx: &mut Context<Self>) {
        self.listing.opened();
        self.layout.current = false;
        self.rescan(cx);
    }

    /// Takes the recordings folder from the saved settings. Another folder
    /// is another library: the listing starts over.
    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let folder = self.settings.read(cx).recordings_folder();
        if folder == self.folder && (self.listing.is_scanned() || self.scanning) {
            return;
        }
        self.folder = folder;
        self.listing = Listing::default();
        // #44: the search box keeps its text, so the new listing keeps
        // the search.
        if let Some((search, _)) = &self.search {
            let text = search.read(cx).value().to_string();
            self.listing.search(&text);
        }
        self.layout.current = false;
        self.unreadable = None;
        self.watcher = self.folder.as_ref().and_then(|folder| {
            let changed = self.folder_changed.clone();
            let watching = library::watch(folder, library::QUIET, move || {
                changed.store(true, Ordering::Relaxed);
            });
            watching
                .inspect_err(|e| log::warn!("the recordings folder cannot be watched: {e}"))
                .ok()
        });
        self.rescan(cx);
    }

    /// Reads the folder on a background thread and shows what it finds.
    fn rescan(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        if self.scanning {
            self.scan_again = true;
            return;
        }
        self.scanning = true;
        let files = self.files.clone();
        let scan = cx.background_spawn({
            let folder = folder.clone();
            async move {
                let found = library::scan(&folder).map_err(|e| e.to_string())?;
                let items = files.index(|index| index.list(&folder, found));
                files.thumbnails.sweep(&items);
                Ok::<_, String>(items)
            }
        });
        cx.spawn(async move |page, cx| {
            let scanned = scan.await;
            let _ = page.update(cx, |page, cx| {
                page.scanning = false;
                // The settings may have named another folder meanwhile.
                if page.folder.as_ref() == Some(&folder) {
                    match scanned {
                        Ok(items) => {
                            page.listing.scanned(items);
                            page.unreadable = None;
                        }
                        Err(e) => {
                            log::warn!("the recordings folder could not be read: {e}");
                            page.unreadable =
                                Some(format!("The recordings folder could not be read: {e}"));
                        }
                    }
                    page.layout.current = false;
                    cx.notify();
                }
                if std::mem::take(&mut page.scan_again) {
                    page.rescan(cx);
                }
            });
        })
        .detach();
    }

    /// Does what was asked in the player about the item it plays.
    pub fn asked_in_the_player(&mut self, event: &PlayerEvent, cx: &mut Context<Self>) {
        let shown = self.listing.shown();
        let items = self.listing.items();
        let playing = shown
            .iter()
            .position(|place| items[*place].path == event.path);
        // The nearest video on that side among the cards shown. A
        // screenshot is passed over: the player plays videos.
        let is_video = |place: &&usize| items[**place].kind.is_video();
        let neighbour = match (event.request, playing) {
            (ItemRequest::Previous, Some(at)) => shown[..at].iter().rev().find(is_video),
            (ItemRequest::Next, Some(at)) => shown[at + 1..].iter().find(is_video),
            // Edit, share, recycle and keep are not built yet.
            _ => None,
        };
        if let Some(place) = neighbour.copied() {
            self.open(place, cx);
        }
    }

    fn show(&mut self, show: Show, cx: &mut Context<Self>) {
        self.listing.show(show);
        self.layout.current = false;
        cx.notify();
    }

    fn show_group(&mut self, group: Option<String>, cx: &mut Context<Self>) {
        self.listing.show_group(group);
        self.layout.current = false;
        cx.notify();
    }

    /// The search box, made on first use. Each change to its text narrows
    /// the cards.
    fn search_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((search, _)) = &self.search {
            return search.clone();
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let typed = cx.subscribe(&search, |page, search, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = search.read(cx).value().to_string();
                page.listing.search(&text);
                page.layout.current = false;
                cx.notify();
            }
        });
        self.search = Some((search.clone(), typed));
        search
    }

    /// Plays the video at `place`, or opens the screenshot there.
    fn open(&mut self, place: usize, cx: &mut Context<Self>) {
        let Some(item) = self.listing.items().get(place) else {
            return;
        };
        if item.kind.is_video() {
            let video = player::Video {
                path: item.path.clone(),
                title: item.title.clone(),
                made: item.modified,
                size: item.size,
                match_id: item.match_id.clone(),
            };
            player::play(video, cx);
        } else {
            cx.open_with_system(&item.path);
        }
    }

    /// Lays the rows out again if the listing or the width changed.
    fn lay_out(&mut self, width: f32) {
        if self.layout.current && self.layout.width == width {
            return;
        }
        let columns = library::columns(width);
        let card_width = ((width - GAP * (columns - 1) as f32) / columns as f32).floor();
        let rows = self
            .listing
            .rows(columns, SystemTime::now(), &TimeZone::system());
        let card_row = card_width * 9. / 16. + CARD_TEXT_HEIGHT + GAP;
        let sizes = rows
            .iter()
            .map(|row| match row {
                Row::Heading(_) => size(px(width), px(HEADING_HEIGHT)),
                Row::Cards(_) => size(px(width), px(card_row)),
            })
            .collect();
        self.layout = Layout {
            width,
            rows: Rc::new(rows),
            sizes: Rc::new(sizes),
            card_width,
            current: true,
        };
    }

    /// Starts making thumbnails for `wanted`, the cards in view that have
    /// none, as far as [`MAKING_AT_ONCE`] allows. The rest are asked for
    /// again by the draw that follows a finished one, if still in view.
    fn make_thumbnails(&mut self, wanted: Vec<Item>, cx: &mut Context<Self>) {
        for item in wanted {
            if self.making.len() >= MAKING_AT_ONCE {
                break;
            }
            let key = item.key();
            if !self.making.insert(key.clone()) {
                continue;
            }
            let files = self.files.clone();
            let making = cx.background_spawn(async move { thumbnail(&item, &files) });
            cx.spawn(async move |page, cx| {
                let made = making.await;
                let _ = page.update(cx, |page, cx| page.thumbnail_made(key, made, cx));
            })
            .detach();
        }
    }

    fn thumbnail_made(&mut self, key: String, made: Made, cx: &mut Context<Self>) {
        self.making.remove(&key);
        self.listing.remembered(&key, made.facts);
        let picture = made
            .picture
            .map(|picture| Arc::new(RenderImage::new([image::Frame::new(picture)])));
        self.thumbnails.insert(key.clone(), picture);
        self.held.push_back(key);
        while self.held.len() > THUMBNAILS_HELD {
            let oldest = self
                .held
                .pop_front()
                .and_then(|key| self.thumbnails.remove(&key));
            if let Some(Some(picture)) = oldest {
                // Without this GPUI keeps the picture's texture.
                cx.drop_image(picture, None);
            }
        }
        cx.notify();
    }

    /// The rows in view. Runs on every draw of the list.
    fn rows_in_view(&mut self, rows: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let layout = self.layout.rows.clone();
        let zone = TimeZone::system();
        let now = SystemTime::now();
        let mut wanted = Vec::new();
        let drawn = rows
            .map(|row| match &layout[row] {
                Row::Heading(heading) => self.heading(row, *heading, cx).into_any_element(),
                Row::Cards(places) => {
                    let cards = places.iter().map(|place| {
                        let item = &self.listing.items()[*place];
                        if !self.thumbnails.contains_key(&item.key()) {
                            wanted.push(item.clone());
                        }
                        let heading = Heading::of(item.modified, now, &zone);
                        self.card(*place, item, heading, &zone, cx)
                    });
                    let cards: Vec<_> = cards.collect();
                    h_flex()
                        .items_start()
                        .gap(px(GAP))
                        .children(cards)
                        .into_any_element()
                }
            })
            .collect();
        self.make_thumbnails(wanted, cx);
        drawn
    }

    fn heading(&self, row: usize, heading: Heading, cx: &App) -> impl IntoElement + use<> {
        h_flex().h(px(HEADING_HEIGHT)).items_end().pb_2().child(
            Label::new(heading.label())
                .id(heading_id(row))
                .font_semibold()
                .text_color(cx.theme().muted_foreground),
        )
    }

    fn card(
        &self,
        place: usize,
        item: &Item,
        heading: Heading,
        zone: &TimeZone,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let width = self.layout.card_width;
        let picture = self.thumbnails.get(&item.key()).cloned().flatten();
        let badge = |content: AnyElement| {
            div()
                .absolute()
                .bottom_1()
                .right_1()
                .px_1()
                .rounded_sm()
                .bg(gpui_kit::black().opacity(0.7))
                .text_color(gpui_kit::white())
                .child(content)
        };
        // A video says its length once it has been read; a screenshot
        // shows a camera.
        let badge = if item.kind.is_video() {
            item.length().map(|length| {
                let text = Label::new(length_text(length))
                    .id(length_id(place))
                    .text_xs()
                    .text_color(gpui_kit::white());
                badge(text.into_any_element())
            })
        } else {
            let camera = div()
                .id(camera_id(place))
                .test_support()
                .child(Icon::new(IconName::Camera).small());
            Some(badge(camera.into_any_element()))
        };
        let new = self.listing.is_new(item).then(|| {
            div()
                .absolute()
                .top_1()
                .left_1()
                .px_1()
                .rounded_sm()
                .bg(theme.primary)
                .child(
                    Label::new("New")
                        .id(new_id(place))
                        .text_xs()
                        .text_color(theme.primary_foreground),
                )
        });
        let details = format!(
            "{} · {}",
            when_text(item.modified, heading, zone),
            size_text(item.size)
        );
        // #44: which match a match recording is of.
        let of_match = item.match_id.as_deref().map(|id| {
            div()
                .absolute()
                .bottom_1()
                .left_1()
                .px_1()
                .rounded_sm()
                .bg(gpui_kit::black().opacity(0.7))
                .child(
                    Label::new(match_text(id))
                        .id(match_id(place))
                        .text_xs()
                        .text_color(gpui_kit::white()),
                )
        });
        let copied = item.match_id.clone();
        let card = v_flex()
            .id(card_id(place))
            .test_support()
            .w(px(width))
            .flex_shrink_0()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener(move |page, _, _, cx| page.open(place, cx)))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(width * 9. / 16.))
                    .rounded_md()
                    .overflow_hidden()
                    .bg(theme.muted)
                    .children(picture.map(|picture| {
                        img(picture)
                            .id(thumbnail_id(place))
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .test_support()
                    }))
                    .children(badge)
                    .children(new)
                    .children(of_match),
            )
            .child(
                Label::new(item.title.clone())
                    .id(title_id(place))
                    .text_sm()
                    .font_medium()
                    .truncate(),
            )
            .child(
                Label::new(details)
                    .id(details_id(place))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate(),
            );
        // #44: a match recording's menu copies its match id.
        match copied {
            Some(id) => card
                .context_menu(move |menu, _, _| {
                    let id = id.clone();
                    menu.item(
                        PopupMenuItem::new(MENU_COPY_MATCH_ID).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                        }),
                    )
                })
                .into_any_element(),
            None => card.into_any_element(),
        }
    }

    /// The bar of All, Videos and Screenshots, and the menu of games.
    fn filters(&self, search: Entity<InputState>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let counts = self.listing.counts();
        let shown = self.listing.filter().show;
        let kind = |id: &'static str, show: Show, label: String| {
            Button::new(id)
                .label(label)
                .small()
                .ghost()
                .selected(shown == show)
                .on_click(cx.listener(move |page, _, _, cx| page.show(show, cx)))
        };
        let group = self.listing.filter().group.clone();
        let in_all = self.listing.count_in_all_folders();
        let groups = self.listing.groups();
        let games_label = match &group {
            Some(group) => {
                let count = groups.iter().find(|(name, _)| name == group);
                format!("{group} ({})", count.map_or(0, |(_, count)| *count))
            }
            None => format!("All games ({in_all})"),
        };
        let page = cx.entity();
        let games = Button::new(GAMES)
            .label(games_label)
            .small()
            .outline()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let choice = |label: String, group: Option<String>, chosen: bool| {
                    let page = page.clone();
                    PopupMenuItem::new(label)
                        .checked(chosen)
                        .on_click(move |_, _, cx| {
                            page.update(cx, |page, cx| page.show_group(group.clone(), cx));
                        })
                };
                let all = choice(format!("All games ({in_all})"), None, group.is_none());
                groups.iter().fold(menu.item(all), |menu, (name, count)| {
                    let chosen = group.as_ref() == Some(name);
                    menu.item(choice(
                        format!("{name} ({count})"),
                        Some(name.clone()),
                        chosen,
                    ))
                })
            });
        h_flex()
            .gap_1()
            .child(kind(SHOW_ALL, Show::All, format!("All ({})", counts.all)))
            .child(kind(
                SHOW_VIDEOS,
                Show::Videos,
                format!("Videos ({})", counts.videos),
            ))
            .child(kind(
                SHOW_SCREENSHOTS,
                Show::Screenshots,
                format!("Screenshots ({})", counts.screenshots),
            ))
            .child(div().flex_1())
            .child(games)
            // #44
            .child(
                div().w(px(SEARCH_WIDTH)).child(
                    Input::new(&search)
                        .id(SEARCH)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small()),
                ),
            )
    }

    /// What to say in place of the cards, if anything. Nothing is said
    /// before the first scan has finished: an empty page then is not an
    /// empty library.
    fn message(&self) -> Option<String> {
        if self.folder.is_none() {
            Some(NO_FOLDER.into())
        } else if let Some(unreadable) = &self.unreadable {
            Some(unreadable.clone())
        } else if !self.listing.is_scanned() {
            None
        } else if self.listing.items().is_empty() {
            Some(EMPTY.into())
        } else if self.layout.rows.is_empty() {
            Some("Nothing here matches what is shown.".into())
        } else {
            None
        }
    }
}

impl Render for LibraryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width - SIDEBAR_WIDTH - px(2. * PADDING);
        self.lay_out(width.as_f32().max(1.));
        let message = self.message().map(|message| {
            Label::new(message)
                .id(MESSAGE)
                .text_color(cx.theme().muted_foreground)
        });
        let listed = self.listing.is_scanned() && !self.listing.items().is_empty();
        let search = self.search_box(window, cx);
        let list = (!self.layout.rows.is_empty()).then(|| {
            let rows = v_virtual_list(
                cx.entity(),
                LIST,
                self.layout.sizes.clone(),
                |page, rows, _, cx| page.rows_in_view(rows, cx),
            )
            .track_scroll(&self.scroll);
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(rows)
                .child(Scrollbar::vertical(&self.scroll))
        });
        v_flex()
            .size_full()
            .p(px(PADDING))
            .gap_2()
            .children(listed.then(|| self.filters(search, cx)))
            .children(message)
            .children(list)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Instant;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{MouseButton, ScrollDelta, point};
    use recorder_core::settings::Settings;
    use recorder_media::testing::{TestCodec, TestVideo};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{click, open_page, shown, start_app_with};

    /// The app with its window on the library page, a recordings folder
    /// and a data folder in a temp folder.
    struct Fixture {
        dir: TempDir,
    }

    const HOUR: Duration = Duration::from_secs(60 * 60);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    impl Fixture {
        /// Makes the folders. Files put in before [`Self::start`] are
        /// there for the first scan.
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            // Watching is by the folder's real path, which on macOS is not
            // the one the temp folder is known by.
            fs::create_dir(dir.path().join("videos")).unwrap();
            Self { dir }
        }

        fn folder(&self) -> PathBuf {
            self.dir.path().join("videos").canonicalize().unwrap()
        }

        fn thumbnail_folder(&self) -> PathBuf {
            self.dir.path().join("data/thumbnails")
        }

        fn start(&self, cx: &mut TestAppContext) {
            let settings = Settings {
                recordings_folder: Some(self.folder().to_string_lossy().into_owned()),
                ..Settings::default()
            };
            let files = LibraryFiles::in_folder(&self.dir.path().join("data"));
            let settings = SettingsStore::detached(settings);
            start_app_with(settings, files, None, false, cx);
        }

        /// Writes a file that is a video by name only, made `ago`.
        fn put(&self, path: &str, ago: Duration) -> PathBuf {
            self.write(path, b"not really a video", ago)
        }

        /// A two-second video that plays.
        fn put_video(&self, path: &str, ago: Duration) -> PathBuf {
            let video = TestVideo::new(TestCodec::H264).make();
            self.write(path, &fs::read(video.path()).unwrap(), ago)
        }

        fn put_screenshot(&self, path: &str, ago: Duration) -> PathBuf {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(640, 360, image::Rgb([0, 120, 255]))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            self.write(path, png.get_ref(), ago)
        }

        fn write(&self, path: &str, bytes: &[u8], ago: Duration) -> PathBuf {
            let path = self.folder().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            let made = SystemTime::now() - ago;
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(made)
                .unwrap();
            path
        }

        fn thumbnails_cached(&self) -> usize {
            fs::read_dir(self.thumbnail_folder()).map_or(0, Iterator::count)
        }
    }

    /// A button's label.
    fn label(id: &'static str, cx: &mut TestAppContext) -> String {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.find(id).label().unwrap_or_default().to_string()
        })
        .unwrap()
    }

    fn is_shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some_and(|found| found.visible())
        })
        .unwrap()
    }

    /// The titles of the cards drawn, in the order of the library.
    fn titles(cx: &mut TestAppContext) -> Vec<String> {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let title = |place| {
                window
                    .try_find(title_id(place))?
                    .value()
                    .map(str::to_string)
            };
            (0..100).filter_map(title).collect()
        })
        .unwrap()
    }

    /// Opens the menu of games and chooses the entry labelled `choice`.
    fn choose_game(choice: &str, cx: &mut TestAppContext) {
        click(GAMES, cx);
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let middle = window.find_by_label(choice).bounds().center();
            window.pointer_down(middle, MouseButton::Left, cx);
            window.pointer_up(middle, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Draws the window until `done`. The folder's watcher and the video
    /// decoder work on their own threads in real time, which the test
    /// clock knows nothing about.
    fn until(
        what: &str,
        cx: &mut TestAppContext,
        mut done: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        let started = Instant::now();
        while !done(cx) {
            assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
            std::thread::sleep(Duration::from_millis(10));
            // The page looks for the watcher's word on the test's clock.
            cx.executor().advance_clock(LOOK_EVERY);
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn the_folder_s_videos_and_pictures_are_cards_newest_first(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/Deadlock 2026-12-09 21-03-11.mp4", 2 * HOUR);
        f.put_screenshot("Deadlock/a screenshot.png", HOUR);
        f.put("from another program.mkv", 3 * HOUR);
        f.put("Deadlock/notes.txt", HOUR);

        f.start(cx);

        assert_eq!(
            titles(cx),
            ["a screenshot", "Deadlock", "from another program"]
        );
    }

    #[gpui_kit::test]
    fn cards_sit_under_day_headings(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("today.mp4", Duration::ZERO);
        f.put("long ago.mp4", 400 * DAY);

        f.start(cx);

        // Rows from the top: a heading, its cards, the next heading.
        assert_eq!(shown(heading_id(0), cx), "Today");
        assert_eq!(shown(heading_id(2), cx), "Older");
    }

    #[gpui_kit::test]
    fn the_filter_bar_counts_and_narrows(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.put("Deadlock/b.mp4", 2 * HOUR);
        f.put_screenshot("Deadlock/c.png", 3 * HOUR);
        f.start(cx);
        assert_eq!(label(SHOW_ALL, cx), "All (3)");
        assert_eq!(label(SHOW_VIDEOS, cx), "Videos (2)");
        assert_eq!(label(SHOW_SCREENSHOTS, cx), "Screenshots (1)");

        click(SHOW_SCREENSHOTS, cx);

        assert_eq!(titles(cx), ["c"]);

        click(SHOW_VIDEOS, cx);

        assert_eq!(titles(cx), ["a", "b"]);

        click(SHOW_ALL, cx);

        assert_eq!(titles(cx), ["a", "b", "c"]);
    }

    #[gpui_kit::test]
    fn the_menu_of_games_narrows_to_one_game_and_resets_when_its_folder_goes(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.put("Hades II/b.mp4", 2 * HOUR);
        f.put("Hades II/c.mp4", 3 * HOUR);
        f.start(cx);
        assert_eq!(label(GAMES, cx), "All games (3)");

        choose_game("Hades II (2)", cx);

        assert_eq!(label(GAMES, cx), "Hades II (2)");
        assert_eq!(titles(cx), ["b", "c"]);
        assert_eq!(label(SHOW_ALL, cx), "All (2)");

        fs::remove_dir_all(f.folder().join("Hades II")).unwrap();
        open_page(PAGE, cx);

        assert_eq!(label(GAMES, cx), "All games (1)");
        assert_eq!(titles(cx), ["a"]);
    }

    #[gpui_kit::test]
    fn a_video_s_card_shows_its_thumbnail_length_title_time_and_size(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let video = f.put_video("Deadlock/Deadlock 2026-12-09 21-03-11.mp4", 3 * DAY);
        f.start(cx);

        assert_eq!(shown(title_id(0), cx), "Deadlock");
        assert!(is_shown(thumbnail_id(0), cx));
        assert_eq!(shown(length_id(0), cx), "0:02");
        assert!(!is_shown(camera_id(0), cx));
        // Under "This week": the weekday and the time, then the size.
        let details = shown(details_id(0), cx);
        let size = size_text(fs::metadata(video).unwrap().len());
        let (when, shown_size) = details.split_once(" · ").unwrap();
        assert_eq!(shown_size, size);
        assert_eq!(when.len(), "Tue 21:03".len(), "{when}");
    }

    #[gpui_kit::test]
    fn a_screenshot_s_card_shows_a_camera_in_place_of_a_length(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);

        assert!(is_shown(thumbnail_id(0), cx));
        assert!(is_shown(camera_id(0), cx));
        assert!(!is_shown(length_id(0), cx));
    }

    #[gpui_kit::test]
    fn a_file_no_picture_comes_from_is_still_a_card(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("broken.mp4", HOUR);
        f.start(cx);

        assert_eq!(shown(title_id(0), cx), "broken");
        assert!(!is_shown(thumbnail_id(0), cx));
        assert!(!is_shown(length_id(0), cx));
    }

    #[gpui_kit::test]
    fn thumbnails_are_cached_in_the_data_folder_and_used_by_the_next_window(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        f.put_video("a.mp4", HOUR);
        f.start(cx);
        assert!(is_shown(thumbnail_id(0), cx));
        assert_eq!(f.thumbnails_cached(), 1);
        let cached = fs::read_dir(f.thumbnail_folder()).unwrap().next().unwrap();
        let made = cached.unwrap().metadata().unwrap().modified().unwrap();

        // The window is closed and opened again: another page, same files.
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.update(crate::app::show_window);
        cx.run_until_parked();

        assert!(is_shown(thumbnail_id(0), cx));
        assert_eq!(shown(length_id(0), cx), "0:02");
        let cached = fs::read_dir(f.thumbnail_folder()).unwrap().next().unwrap();
        assert_eq!(
            cached.unwrap().metadata().unwrap().modified().unwrap(),
            made,
            "the thumbnail was made again"
        );
    }

    #[gpui_kit::test]
    fn only_the_cards_in_view_are_drawn_and_given_thumbnails(cx: &mut TestAppContext) {
        let f = Fixture::new();
        for number in 0..5000u32 {
            let ago = Duration::from_secs(u64::from(number) * 60);
            if number < 200 {
                f.put_screenshot(&format!("Deadlock/shot {number:04}.png"), ago);
            } else {
                f.put(&format!("Deadlock/video {number:04}.mp4"), ago);
            }
        }

        f.start(cx);

        assert_eq!(label(SHOW_ALL, cx), "All (5000)");
        let drawn = titles(cx).len();
        assert!((1..=40).contains(&drawn), "{drawn} cards were drawn");
        let cached = f.thumbnails_cached();
        assert!(
            (1..=40).contains(&cached),
            "{cached} thumbnails were made for {drawn} cards in view"
        );
        // A draw costs what the cards in view cost, not what 5,000 do.
        let window = cx.windows()[0];
        let started = Instant::now();
        cx.update_window(window, |_, window, cx| {
            for _ in 0..10 {
                window.refresh();
                window.render_frame(cx);
            }
        })
        .unwrap();
        let per_draw = started.elapsed() / 10;
        assert!(per_draw < Duration::from_millis(100), "{per_draw:?} a draw");
    }

    #[gpui_kit::test]
    fn a_file_that_arrives_is_listed_by_itself_and_marked_new(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("old.mp4", HOUR);
        f.start(cx);
        assert_eq!(titles(cx), ["old"]);
        assert!(!is_shown(new_id(0), cx), "nothing is new at first");

        f.put("just saved.mp4", Duration::ZERO);

        until("listed the new file", cx, |cx| titles(cx).len() == 2);
        assert_eq!(titles(cx), ["just saved", "old"]);
        assert_eq!(shown(new_id(0), cx), "New");
        assert!(!is_shown(new_id(1), cx));

        // Opening the page again takes the mark off.
        open_page(PAGE, cx);

        assert_eq!(titles(cx), ["just saved", "old"]);
        assert!(!is_shown(new_id(0), cx));
    }

    #[gpui_kit::test]
    fn a_file_that_vanishes_leaves_the_list_by_itself(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let going = f.put("going.mp4", HOUR);
        f.put("staying.mp4", 2 * HOUR);
        f.start(cx);

        fs::remove_file(going).unwrap();

        until("dropped the file", cx, |cx| titles(cx) == ["staying"]);
    }

    #[gpui_kit::test]
    fn a_rescan_keeps_the_place_scrolled_to_and_the_thumbnails(cx: &mut TestAppContext) {
        let f = Fixture::new();
        for number in 0..60u32 {
            f.put_screenshot(&format!("shot {number:02}.png"), number * HOUR);
        }
        f.start(cx);
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let down = ScrollDelta::Pixels(point(px(0.), px(-1500.)));
            window.scroll(card_id(0), down, cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!is_shown(title_id(0), cx), "the list did not scroll");
        let in_view = (0..60).find(|place| is_shown(thumbnail_id(*place), cx));
        let in_view = in_view.expect("a card with a thumbnail is in view");
        let cached = f.thumbnails_cached();

        f.put("z newest of all.mp4", 100 * DAY);

        until("rescanned", cx, |cx| label(SHOW_ALL, cx) == "All (61)");
        // The same card is in view, with its thumbnail, and none was made
        // again.
        assert!(is_shown(thumbnail_id(in_view), cx));
        assert!(!is_shown(title_id(0), cx));
        assert_eq!(f.thumbnails_cached(), cached);
    }

    #[gpui_kit::test]
    fn an_empty_library_says_how_to_make_a_first_recording(cx: &mut TestAppContext) {
        let f = Fixture::new();

        f.start(cx);

        assert_eq!(shown(MESSAGE, cx), EMPTY);
        assert!(!is_shown(SHOW_ALL, cx));
    }

    #[gpui_kit::test]
    fn nothing_is_said_before_the_first_scan_has_finished(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let settings = Settings {
            recordings_folder: Some(f.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let page = cx.update(|cx| {
            let settings = cx.new(|_| SettingsStore::detached(settings));
            cx.new(|cx| LibraryPage::new(settings, LibraryFiles::in_memory(), cx))
        });

        // The scan has been started and has not run yet.
        assert_eq!(page.read_with(cx, |page, _| page.message()), None);

        cx.run_until_parked();

        let message = page.read_with(cx, |page, _| page.message());
        assert_eq!(message.as_deref(), Some(EMPTY));
    }

    #[gpui_kit::test]
    fn a_recordings_folder_that_is_gone_says_so_and_is_not_an_empty_library(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        f.put("a.mp4", HOUR);
        let folder = f.folder();
        fs::remove_dir_all(&folder).unwrap();
        let settings = Settings {
            recordings_folder: Some(folder.to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let files = LibraryFiles::in_memory();
        start_app_with(SettingsStore::detached(settings), files, None, false, cx);

        let message = shown(MESSAGE, cx);
        assert!(
            message.starts_with("The recordings folder could not be read"),
            "{message}"
        );
    }

    #[gpui_kit::test]
    fn clicking_a_video_s_card_plays_it(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/a.mp4", HOUR);
        f.start(cx);

        click(card_id(0), cx);

        until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));
        assert_eq!(shown(player::TITLE, cx), "a");
        assert_eq!(shown(player::TIME, cx), "0:00 / 0:02");
    }

    #[gpui_kit::test]
    fn page_down_and_page_up_in_the_player_play_the_videos_beside_it(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/newest.mp4", HOUR);
        f.put_screenshot("Deadlock/shot.png", 2 * HOUR);
        f.put_video("Deadlock/middle.mp4", 3 * HOUR);
        f.put_video("Deadlock/oldest.mp4", 4 * HOUR);
        f.start(cx);
        let press = |key: &str, cx: &mut TestAppContext| {
            let window = cx.windows()[0];
            cx.update_window(window, |_, window, cx| window.press(key, cx))
                .unwrap();
            cx.run_until_parked();
        };
        click(card_id(2), cx);
        assert_eq!(shown(player::TITLE, cx), "middle");

        press("pagedown", cx);
        assert_eq!(shown(player::TITLE, cx), "oldest");
        // Nothing comes after the last one.
        press("pagedown", cx);
        assert_eq!(shown(player::TITLE, cx), "oldest");

        // Back up the list, passing over the screenshot.
        press("pageup", cx);
        press("pageup", cx);
        assert_eq!(shown(player::TITLE, cx), "newest");
        until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));
    }

    #[gpui_kit::test]
    fn clicking_a_screenshot_s_card_opens_it(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let shot = f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);

        click(card_id(0), cx);

        assert_eq!(cx.opened_path().as_deref(), Some(shot.as_path()));
    }

    #[gpui_kit::test]
    fn a_new_recordings_folder_in_the_settings_is_another_library(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("in the first.mp4", HOUR);
        let other = f.dir.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("in the second.mp4"), b"video").unwrap();
        let settings = Settings {
            recordings_folder: Some(f.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let (page, store) = cx.update(|cx| {
            let store = cx.new(|_| SettingsStore::detached(settings));
            let files = LibraryFiles::in_memory();
            let page = cx.new(|cx| LibraryPage::new(store.clone(), files, cx));
            (page, store)
        });
        cx.run_until_parked();
        let listed = |page: &LibraryPage| -> Vec<String> {
            let title = |item: &Item| item.title.clone();
            page.listing.items().iter().map(title).collect()
        };
        assert_eq!(page.read_with(cx, |page, _| listed(page)), ["in the first"]);

        store.update(cx, |store, cx| {
            store.saved.recordings_folder = Some(other.to_string_lossy().into_owned());
            cx.notify();
        });
        cx.run_until_parked();

        assert_eq!(
            page.read_with(cx, |page, _| listed(page)),
            ["in the second"]
        );
    }

    // #44: the match id and the search.

    const NEW_NAME: &str = "Deadlock/Deadlock 2026-12-08 19-03-00 match 81038409.mp4";
    const OLD_NAME: &str = "Deadlock/81038410.mp4";

    fn type_in_search(text: &str, cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(SEARCH, cx);
            window.press("secondary-a", cx);
            window.press("backspace", cx);
            window.input(text, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Opens the menu of the card at `place`. False if the card has none.
    fn menu_has(place: usize, entry: &str, cx: &mut TestAppContext) -> bool {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.right_click(card_id(place), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find_by_label(entry).is_some()
        })
        .unwrap()
    }

    fn click_entry(entry: &str, cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let middle = window.find_by_label(entry).bounds().center();
            window.pointer_down(middle, MouseButton::Left, cx);
            window.pointer_up(middle, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_match_recording_s_card_shows_its_match_id(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put(NEW_NAME, HOUR);
        f.put(OLD_NAME, 2 * HOUR);
        f.put("Hades II/Hades II 2026-12-08 19-03-00.mp4", 3 * HOUR);
        f.start(cx);

        assert_eq!(titles(cx), ["Deadlock", "Deadlock", "Hades II"]);
        assert_eq!(shown(match_id(0), cx), "Match 81038409");
        assert_eq!(shown(match_id(1), cx), "Match 81038410");
        assert!(!is_shown(match_id(2), cx));
    }

    #[gpui_kit::test]
    fn typing_in_the_search_box_narrows_the_cards_by_title_game_and_match_id(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        f.put(NEW_NAME, HOUR);
        f.put(OLD_NAME, 2 * HOUR);
        f.put("Hades II/first run.mp4", 3 * HOUR);
        f.put_screenshot("Hades II/shot.png", 4 * HOUR);
        f.start(cx);
        assert_eq!(titles(cx).len(), 4);

        type_in_search("81038410", cx);

        assert_eq!(titles(cx), ["Deadlock"]);
        assert_eq!(shown(match_id(1), cx), "Match 81038410");
        assert_eq!(label(SHOW_ALL, cx), "All (1)");

        type_in_search("hades", cx);

        assert_eq!(titles(cx), ["first run", "shot"]);

        type_in_search("FIRST", cx);

        assert_eq!(titles(cx), ["first run"]);

        type_in_search("nothing like this", cx);

        assert_eq!(titles(cx), [] as [&str; 0]);
        assert_eq!(shown(MESSAGE, cx), "Nothing here matches what is shown.");

        type_in_search("", cx);

        assert_eq!(titles(cx).len(), 4);
    }

    #[gpui_kit::test]
    fn the_search_narrows_as_each_letter_is_typed(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("pentakill.mp4", HOUR);
        f.put("pending.mp4", 2 * HOUR);
        f.put("other.mp4", 3 * HOUR);
        f.start(cx);
        let window = cx.windows()[0];
        let type_more = |text: &str, cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click(SEARCH, cx);
                window.input(text, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };

        type_more("pen", cx);

        assert_eq!(titles(cx), ["pentakill", "pending"]);

        type_more("t", cx);

        assert_eq!(titles(cx), ["pentakill"]);
    }

    #[gpui_kit::test]
    fn a_match_recording_s_menu_copies_its_match_id(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put(NEW_NAME, HOUR);
        f.put("Hades II/first run.mp4", 2 * HOUR);
        f.start(cx);
        assert!(
            !menu_has(1, MENU_COPY_MATCH_ID, cx),
            "a video of no match offers to copy a match id"
        );

        assert!(menu_has(0, MENU_COPY_MATCH_ID, cx));
        click_entry(MENU_COPY_MATCH_ID, cx);

        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("81038409"));
    }

    #[gpui_kit::test]
    fn playing_a_match_recording_shows_its_match_id_in_the_player(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video(NEW_NAME, HOUR);
        f.put_video("Hades II/first run.mp4", 2 * HOUR);
        f.start(cx);

        click(card_id(0), cx);

        until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));
        assert_eq!(shown(player::MATCH, cx), "Match 81038409");

        // The next video is of no match.
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| window.press("pagedown", cx))
            .unwrap();
        cx.run_until_parked();

        assert_eq!(shown(player::TITLE, cx), "first run");
        assert!(!is_shown(player::MATCH, cx));
    }
}
