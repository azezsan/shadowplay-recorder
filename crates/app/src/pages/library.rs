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
//! Clicking a video's card plays it in the player, over the page, and a
//! screenshot's opens it in the picture viewer. Previous and next in
//! either are the item's neighbours among the cards shown, whichever kind
//! they are. The star, Show in folder and the bin in the player and the
//! viewer are the page's own actions on that item
//! ([`LibraryPage::asked_in_the_player`]).
//!
//! A card under the pointer shows its controls: a checkbox, Edit and Share
//! (a video's; a screenshot's are off), the star that keeps the item,
//! Show in folder and Move to Recycle Bin. A right click opens a menu of
//! the same. F2, a double click on the title, or the menu renames an item
//! where its title is. Checkboxes, Ctrl+click and Select all build a
//! selection, which a bar at the foot of the page acts on. What is allowed
//! to happen to a file is the core's (`library::recycle`,
//! `library::delete_permanently`, `library::rename`): the page only asks
//! and shows the answer. Deleting for good is asked about in the bar
//! first, always.
//!
//! A card dragged with the mouse goes into another app as a file
//! (`crate::share::drag`): a press that moves is a drag and no click.
//!
//! A match recording's card says which match it is of, and its right-click
//! menu copies that match id. The search box narrows the cards as the user
//! types, by title, game and match id (`library::Filter::finds`).
//!
//! A video's card plays a hover preview, silent and looping, once the
//! pointer has rested on it (`library::HoverPreview` is the rule, the
//! player's `Playback` the video). It is decoded at the card's width, one
//! at a time, and a scroll, a press or the pointer leaving stops it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, StyledExt, VirtualListScrollHandle,
    h_flex, v_flex, v_virtual_list,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, ElementId, Entity, FocusHandle,
    KeyDownEvent, ObjectFit, Pixels, RenderImage, Size, Stateful, Subscription, Window, div, img,
    px, size,
};
// #43, and #50: for the press that drags a card out of the window.
use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, Point, Task};
use jiff::tz::TimeZone;
use recorder_core::library::{
    self, Heading, Item, Listing, Removed, RenameError, Row, Show, THUMBNAILS_HELD, Watcher,
    length_text, match_text, size_text, when_text,
};

use crate::library::{LibraryFiles, Made, thumbnail};
use crate::player::{self, ItemRequest, PlayerEvent};
// The hover preview (#43).
use crate::player::Playback;
use crate::settings::SettingsStore;
use crate::share::drag;
use crate::viewer;
use crate::window::SIDEBAR_WIDTH;
use recorder_core::cloud;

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

/// The controls a card shows under the pointer.
pub fn select_id(place: usize) -> ElementId {
    ("library-select", place).into()
}
/// Off on a screenshot.
pub fn edit_id(place: usize) -> ElementId {
    ("library-edit", place).into()
}
pub fn share_id(place: usize) -> ElementId {
    ("library-share", place).into()
}
/// The star. It stays on the card of a kept item.
pub fn keep_id(place: usize) -> ElementId {
    ("library-keep", place).into()
}
pub fn show_in_folder_id(place: usize) -> ElementId {
    ("library-show-in-folder", place).into()
}
pub fn recycle_id(place: usize) -> ElementId {
    ("library-recycle", place).into()
}
/// The field a title is renamed in.
pub fn rename_id(place: usize) -> ElementId {
    ("library-rename", place).into()
}
/// Selects everything shown, or clears the selection when it is all
/// selected.
pub const SELECT_ALL: &str = "library-select-all";
/// The bar at the foot of the page, shown while items are selected or a
/// question is open. `BAR_TEXT` is its count and size, or its question.
pub const BAR_TEXT: &str = "library-bar-text";
pub const BAR_RECYCLE: &str = "library-bar-recycle";
pub const BAR_DELETE: &str = "library-bar-delete";
pub const BAR_CLEAR: &str = "library-bar-clear";
/// Send to phone (#51): sends the selection to a phone.
pub const BAR_PHONE: &str = "library-bar-phone";
/// The answers to the bar's question about deleting for good.
pub const DELETE_YES: &str = "library-delete-yes";
pub const DELETE_NO: &str = "library-delete-no";
/// What went wrong with the last thing asked for, and its close button.
pub const NOTICE: &str = "library-notice";
pub const NOTICE_CLOSE: &str = "library-notice-close";

/// The labels of a card's right-click menu, in order. Keep reads
/// `MENU_LET_GO` on a kept item, and Play reads `MENU_OPEN` on a
/// screenshot.
pub const MENU_PLAY: &str = "Play";
pub const MENU_OPEN: &str = "Open";
pub const MENU_SHARE: &str = "Share";
pub const MENU_EDIT: &str = "Edit";
pub const MENU_RENAME: &str = "Rename";
pub const MENU_KEEP: &str = "Keep";
pub const MENU_LET_GO: &str = "Stop keeping";
pub const MENU_SHOW_IN_FOLDER: &str = "Show in folder";
pub const MENU_RECYCLE: &str = "Move to Recycle Bin";

/// What Share says on a screenshot, which the app cannot share. Edit opens
/// the picture editor (#72).
const NOT_YET: &str = "not in this version yet";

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
/// #43: the picture of the card's hover preview, there while it plays.
pub fn hover_preview_id(place: usize) -> ElementId {
    ("library-hover-preview", place).into()
}

/// The search box's width, in pixels.
const SEARCH_WIDTH: f32 = 220.;

// #47: cloud folders.
/// The mark on the thumbnail of an item whose content is only in the
/// cloud.
pub fn online_only_id(place: usize) -> ElementId {
    ("library-online-only", place).into()
}
const ONLINE_ONLY: &str = "Online only";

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
    /// The selected items, by their files.
    selected: HashSet<PathBuf>,
    /// The item under the pointer: the one that shows its controls.
    hovered: Option<PathBuf>,
    renaming: Option<Renaming>,
    /// The question about deleting for good that the bar is asking.
    asking: Option<Asking>,
    /// What went wrong with the last thing asked for.
    notice: Option<String>,
    /// Holds the keyboard for the page, so that F2 reaches it.
    focus: FocusHandle,
    _settings_changed: Subscription,
    /// The search box (#44), made by the first draw, which has the window
    /// a text field needs.
    search: Option<(Entity<InputState>, Subscription)>,

    // #50: the press on a card that may drag its file out of the window.
    press: drag::Press<PathBuf>,
    /// The online-only video being downloaded to be played (#47).
    downloading: Option<PathBuf>,
    /// The video being downloaded is to be edited, not played (#61).
    edit_the_download: bool,
    /// #43: which card previews, and the video it plays.
    hover_preview: library::HoverPreview,
    preview: Option<Playback>,
    /// Waits out the pointer's rest on a card.
    resting: Option<Task<()>>,
    /// Where the list was scrolled to at the last draw.
    scrolled_to: Point<Pixels>,
    _released: Subscription,
}

/// Whether an item's card may play a hover preview: a video on this PC
/// that pictures can be read from. A screenshot has nothing to play, and
/// playing an online-only file would make its provider download it.
fn plays_a_hover_preview(item: &Item) -> bool {
    let no_picture = item.facts.is_some_and(|facts| facts.picture.is_none());
    item.kind.is_video() && !item.is_online_only() && !no_picture
}

/// An item whose title is being typed.
struct Renaming {
    file: PathBuf,
    title: Entity<InputState>,
    _typed: Subscription,
}

/// Files the user is being asked about deleting for good.
struct Asking {
    files: Vec<PathBuf>,
    /// In bytes, all together.
    size: u64,
    why: Why,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    /// The user chose Delete permanently.
    Chosen,
    /// The Recycle Bin would not take the files.
    BinRefused,
}

/// A row of a card's controls. A click that lands in it is the control's
/// alone: it does not go on to the card and open the item.
fn controls(id: impl Into<ElementId>) -> Stateful<Div> {
    h_flex().id(id).on_click(|_, _, cx| cx.stop_propagation())
}

/// Closes the player and the picture viewer, whichever is open.
fn close_what_is_open(cx: &mut App) {
    player::close(cx);
    viewer::close(cx);
}

/// Turns the star of the player or the viewer, if `file` is open there.
fn tell_what_is_open(file: &Path, kept: bool, cx: &mut App) {
    player::set_kept(file, kept, cx);
    viewer::set_kept(file, kept, cx);
}

/// "1 file" or "3 files".
fn files_text(count: usize) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    }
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
            selected: HashSet::new(),
            hovered: None,
            renaming: None,
            asking: None,
            notice: None,
            focus: cx.focus_handle(),
            _settings_changed,
            search: None,
            press: drag::Press::default(),
            downloading: None,
            edit_the_download: false,
            hover_preview: library::HoverPreview::default(),
            preview: None,
            resting: None,
            scrolled_to: Point::default(),
            // A window closed while a card previews gives its picture back.
            _released: cx.on_release(|page, cx| {
                if let Some(preview) = page.preview.take() {
                    preview.close(cx);
                }
            }),
        };
        // #50: a copy being made for a dragged card shows on the card, and
        // a drag that failed is said.
        let drags = drag::drags(cx);
        cx.observe(&drags, |page, drags, cx| {
            if let Some(why) = drags.update(cx, |drags, _| drags.take_failure()) {
                page.notice = Some(why);
            }
            cx.notify();
        })
        .detach();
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
        self.stop_the_hover_preview(cx);
        self.listing = Listing::default();
        // #44: the search box keeps its text, so the new listing keeps
        // the search.
        if let Some((search, _)) = &self.search {
            let text = search.read(cx).value().to_string();
            self.listing.search(&text);
        }
        self.layout.current = false;
        self.unreadable = None;
        self.selected.clear();
        self.hovered = None;
        self.renaming = None;
        self.asking = None;
        self.notice = None;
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
                let items = files.list(&folder, found);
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
                            page.forget_what_is_gone();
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

    /// Does what was asked in the player, or in the picture viewer, about
    /// the item it shows.
    pub fn asked_in_the_player(&mut self, event: &PlayerEvent, cx: &mut Context<Self>) {
        let shown = self.listing.shown();
        let at = shown
            .iter()
            .position(|place| self.listing.items()[*place].path == event.path);
        // The cards shown are the items of the current filter, in order.
        let before = at.and_then(|at| at.checked_sub(1)).map(|at| shown[at]);
        let after = at.and_then(|at| shown.get(at + 1).copied());
        let file = event.path.clone();
        match event.request {
            ItemRequest::Previous => {
                if let Some(place) = before {
                    self.open(place, cx);
                }
            }
            ItemRequest::Next => {
                if let Some(place) = after {
                    self.open(place, cx);
                }
            }
            ItemRequest::KeepOrNot => self.keep(file, cx),
            ItemRequest::ShowInFolder => self.show_in_folder(file, cx),
            ItemRequest::Recycle => {
                // What comes next takes the item's place, as it does in
                // the list; after the last item, the one before.
                match after.or(before) {
                    Some(place) => self.open(place, cx),
                    None => close_what_is_open(cx),
                }
                // Once the player has let go of the file: Windows moves
                // no file that is open.
                cx.spawn(async move |page, cx| {
                    let _ = page.update(cx, |page, cx| page.recycle(vec![file], cx));
                })
                .detach();
            }
            // Edit and share are the window's to pass on.
            ItemRequest::Edit | ItemRequest::Share => {}
        }
    }

    fn show(&mut self, show: Show, cx: &mut Context<Self>) {
        self.stop_the_hover_preview(cx);
        self.listing.show(show);
        self.layout.current = false;
        cx.notify();
    }

    fn show_group(&mut self, group: Option<String>, cx: &mut Context<Self>) {
        self.stop_the_hover_preview(cx);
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
                page.stop_the_hover_preview(cx);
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
        // One item is open at a time: a video in the player, or a
        // screenshot in the viewer.
        if item.kind.is_video() && item.is_online_only() {
            let (file, title) = (item.path.clone(), item.title.clone());
            self.edit_the_download = false;
            self.download_and_play(file, title, cx);
        } else if item.kind.is_video() {
            viewer::close(cx);
            let video = player::Video {
                path: item.path.clone(),
                title: item.title.clone(),
                made: item.modified,
                size: item.size,
                match_id: item.match_id.clone(),
                kept: item.kept,
            };
            player::play(video, cx);
        } else {
            player::close(cx);
            let picture = viewer::Picture {
                path: item.path.clone(),
                title: item.title.clone(),
                made: item.modified,
                size: item.size,
                kept: item.kept,
                thumbnail: Some(self.files.thumbnails.file(item)),
            };
            viewer::show(picture, cx);
        }
    }

    /// Downloads an online-only video, off the main thread, and plays it
    /// once all of it is here (#47): played as it is, the player would
    /// wait on the provider at every read. Only the last video asked for
    /// plays.
    fn download_and_play(&mut self, file: PathBuf, title: String, cx: &mut Context<Self>) {
        if self.downloading.as_ref() == Some(&file) {
            return;
        }
        self.downloading = Some(file.clone());
        let downloading = format!("Downloading \"{title}\"…");
        self.notice = Some(downloading.clone());
        cx.notify();
        let pc = self.files.cloud.clone();
        let download = cx.background_spawn({
            let file = file.clone();
            async move { cloud::download(&*pc, &file) }
        });
        cx.spawn(async move |page, cx| {
            let downloaded = download.await;
            let _ = page.update(cx, |page, cx| {
                if page.notice.as_ref() == Some(&downloading) {
                    page.notice = None;
                }
                let asked_for = page.downloading.as_ref() == Some(&file);
                if asked_for {
                    page.downloading = None;
                }
                match downloaded {
                    Ok(()) => {
                        // Its thumbnail can be made now, if it had none.
                        if let Some(item) = page.item(&file)
                            && page.thumbnails.get(&item.key()) == Some(&None)
                        {
                            page.thumbnails.remove(&item.key());
                        }
                        page.listing.downloaded(&file);
                        let place = page.listing.items().iter().position(|i| i.path == file);
                        if let (true, Some(place)) = (asked_for, place) {
                            let is_video = page.item(&file).is_some_and(|i| i.kind.is_video());
                            if std::mem::take(&mut page.edit_the_download) {
                                if is_video {
                                    crate::editor::open(file.clone(), cx);
                                } else {
                                    // A screenshot's editor (#72).
                                    crate::editor::picture::open(file.clone(), cx);
                                }
                            } else {
                                page.open(place, cx);
                            }
                        }
                    }
                    Err(e) => {
                        page.notice = Some(format!("\"{title}\" could not be downloaded: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the editor on the video `file` (#61). An online-only one is
    /// downloaded first, as it is before it plays: the editor reads its
    /// video at every step.
    ///
    /// A screenshot opens in the picture editor (#72), downloaded first
    /// the same way.
    fn edit(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let Some(item) = self.item(&file) else {
            return;
        };
        if item.is_online_only() {
            let title = item.title.clone();
            self.edit_the_download = true;
            self.download_and_play(file, title, cx);
        } else if item.kind.is_video() {
            crate::editor::open(file, cx);
        } else {
            crate::editor::picture::open(file, cx);
        }
    }

    /// Drops what the page held about files that are no longer listed.
    fn forget_what_is_gone(&mut self) {
        let listed: HashSet<&PathBuf> = self.listing.items().iter().map(|i| &i.path).collect();
        self.selected.retain(|file| listed.contains(file));
        if self.hovered.as_ref().is_some_and(|f| !listed.contains(f)) {
            self.hovered = None;
        }
        // #43: a file that is gone, or that its provider has since freed,
        // stops previewing. The next draw closes its video.
        let previewing = self.hover_preview.playing();
        if previewing.is_some_and(|f| !self.item(f).is_some_and(plays_a_hover_preview)) {
            self.hover_preview.stop();
        }
        if let Some(asking) = &mut self.asking {
            asking.files.retain(|file| listed.contains(file));
            if asking.files.is_empty() {
                self.asking = None;
            }
        }
    }

    fn item(&self, file: &Path) -> Option<&Item> {
        self.listing.items().iter().find(|item| item.path == file)
    }

    /// A click on a card: with Ctrl held it selects, otherwise it opens.
    fn clicked(&mut self, place: usize, select: bool, cx: &mut Context<Self>) {
        if select {
            if let Some(item) = self.listing.items().get(place) {
                self.select(item.path.clone(), None, cx);
            }
        } else {
            self.open(place, cx);
        }
    }

    /// Selects `file` or not; `None` turns it over.
    fn select(&mut self, file: PathBuf, selected: Option<bool>, cx: &mut Context<Self>) {
        let selected = selected.unwrap_or(!self.selected.contains(&file));
        if selected {
            self.selected.insert(file);
        } else {
            self.selected.remove(&file);
        }
        // A question was about the selection as it was.
        self.stop_asking_about_the_selection();
        cx.notify();
    }

    fn stop_asking_about_the_selection(&mut self) {
        if self.asking.as_ref().is_some_and(|a| a.why == Why::Chosen) {
            self.asking = None;
        }
    }

    /// The files shown under the filter.
    fn shown_files(&self) -> Vec<PathBuf> {
        let items = self.listing.items();
        let shown = self.listing.shown();
        shown.into_iter().map(|p| items[p].path.clone()).collect()
    }

    fn all_shown_are_selected(&self) -> bool {
        let shown = self.shown_files();
        !shown.is_empty() && shown.iter().all(|file| self.selected.contains(file))
    }

    /// Selects everything the filter shows, or clears the selection when
    /// all of that is selected already.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.all_shown_are_selected() {
            self.selected.clear();
        } else {
            self.selected.extend(self.shown_files());
        }
        self.stop_asking_about_the_selection();
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected.clear();
        self.stop_asking_about_the_selection();
        cx.notify();
    }

    /// The selected files in the order of the library, and their size.
    fn selection(&self) -> (Vec<PathBuf>, u64) {
        let selected = |item: &&Item| self.selected.contains(&item.path);
        let items: Vec<&Item> = self.listing.items().iter().filter(selected).collect();
        let size = items.iter().map(|item| item.size).sum();
        (items.into_iter().map(|i| i.path.clone()).collect(), size)
    }

    /// Marks `file` as kept, or takes the mark off. The star turns at
    /// once, and turns back if the mark could not be written.
    fn keep(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let Some(kept) = self.item(&file).map(|item| !item.kept) else {
            return;
        };
        self.listing.set_kept(&file, kept);
        tell_what_is_open(&file, kept, cx);
        cx.notify();
        let files = self.files.clone();
        let writing = cx.background_spawn({
            let file = file.clone();
            async move { files.index(|index| index.keep(&file, kept)) }
        });
        cx.spawn(async move |page, cx| {
            let Err(why) = writing.await else {
                return;
            };
            let _ = page.update(cx, |page, cx| {
                log::warn!("could not mark {} as kept: {why}", file.display());
                page.listing.set_kept(&file, !kept);
                tell_what_is_open(&file, !kept, cx);
                let what = if kept { "keep" } else { "stop keeping" };
                page.notice = Some(format!("Couldn't {what} this item: {why}"));
                cx.notify();
            });
        })
        .detach();
    }

    fn show_in_folder(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        // GPUI's test platform cannot do it and keeps no record of the
        // call, so a test reads the file from here.
        #[cfg(not(test))]
        cx.reveal_path(&file);
        #[cfg(test)]
        cx.set_global(tests::Revealed(file));
    }

    /// Puts a field where `file`'s title is, with the title selected.
    fn start_renaming(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // #43: a file that plays cannot be renamed on Windows.
        self.stop_the_hover_preview(cx);
        let Some(item) = self.item(&file) else {
            return;
        };
        let title = cx.new(|cx| InputState::new(window, cx).default_value(item.title.clone()));
        let _typed = cx.subscribe(&title, |page, _, event: &InputEvent, cx| match event {
            // Clicking elsewhere takes the title as it stands, as Enter does.
            InputEvent::PressEnter { .. } | InputEvent::Blur => page.finish_renaming(cx),
            _ => {}
        });
        title.update(cx, |title, cx| {
            title.focus(window, cx);
            title.select_all(window, cx);
        });
        self.renaming = Some(Renaming {
            file,
            title,
            _typed,
        });
        cx.notify();
    }

    /// F2 renames the item under the pointer, or the one selected item.
    fn rename_by_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let one_selected = || (self.selected.len() == 1).then(|| self.selected.iter().next());
        let file = self.hovered.as_ref().or_else(|| one_selected().flatten());
        if let Some(file) = file.cloned() {
            self.start_renaming(file, window, cx);
        }
    }

    fn cancel_renaming(&mut self, cx: &mut Context<Self>) {
        self.renaming = None;
        cx.notify();
    }

    /// Renames the file to what was typed.
    fn finish_renaming(&mut self, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        cx.notify();
        let title = renaming.title.read(cx).value().to_string();
        let file = renaming.file;
        if self.item(&file).is_none_or(|item| item.title == title) {
            return;
        }
        let files = self.files.clone();
        let renamed = cx.background_spawn({
            let file = file.clone();
            async move { files.index(|index| library::rename(index, &file, &title)) }
        });
        cx.spawn(async move |page, cx| {
            let renamed = renamed.await;
            let _ = page.update(cx, |page, cx| {
                match renamed {
                    Ok(now) => {
                        page.listing.renamed(&file, &now);
                        if page.selected.remove(&file) {
                            page.selected.insert(now.clone());
                        }
                        if page.hovered.as_ref() == Some(&file) {
                            page.hovered = Some(now);
                        }
                        page.layout.current = false;
                        page.rescan(cx);
                    }
                    Err(RenameError::InUse) => {
                        page.notice = Some("Couldn't rename. The file is in use.".into());
                    }
                    Err(RenameError::Failed(why)) => {
                        log::warn!("could not rename {}: {why}", file.display());
                        page.notice = Some(format!("Couldn't rename: {why}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Sends `files` to the Recycle Bin. Nothing is asked: the bin is the
    /// way back.
    fn recycle(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let bin = self.files.bin.clone();
        self.remove(files, cx, move |files| library::recycle(&*bin, files));
    }

    /// Opens the bar's question about deleting the selection for good.
    fn ask_to_delete_selection(&mut self, cx: &mut Context<Self>) {
        let (files, size) = self.selection();
        if !files.is_empty() {
            self.asking = Some(Asking {
                files,
                size,
                why: Why::Chosen,
            });
            cx.notify();
        }
    }

    /// The answer to the bar's question. Only a yes here deletes a file
    /// for good.
    fn answer(&mut self, delete: bool, cx: &mut Context<Self>) {
        let Some(asking) = self.asking.take() else {
            return;
        };
        cx.notify();
        if delete {
            self.remove(asking.files, cx, library::delete_permanently);
        }
    }

    /// Removes `files` on a background thread and shows what became of
    /// them.
    fn remove(
        &mut self,
        files: Vec<PathBuf>,
        cx: &mut Context<Self>,
        how: impl FnOnce(&[PathBuf]) -> Removed + Send + 'static,
    ) {
        self.notice = None;
        // #43: a file that plays is in use on Windows.
        self.stop_the_hover_preview(cx);
        let removing = cx.background_spawn(async move { how(&files) });
        cx.spawn(async move |page, cx| {
            let removed = removing.await;
            let _ = page.update(cx, |page, cx| page.removed(removed, cx));
        })
        .detach();
    }

    fn removed(&mut self, removed: Removed, cx: &mut Context<Self>) {
        for file in &removed.gone {
            self.selected.remove(file);
        }
        let mut notice = Vec::new();
        if !removed.in_use.is_empty() {
            let count = removed.in_use.len();
            let verb = if count == 1 { "is" } else { "are" };
            notice.push(format!(
                "{} {verb} in use and stayed where {} was.",
                files_text(count),
                if count == 1 { "it" } else { "each" },
            ));
        }
        for (file, why) in &removed.failed {
            log::warn!("could not remove {}: {why}", file.display());
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            notice.push(format!("Couldn't remove {name}: {why}"));
        }
        self.notice = (!notice.is_empty()).then(|| notice.join(" "));
        if !removed.refused.is_empty() {
            // The bin would not take these. They are still there, and
            // only a yes to the bar's question deletes them. The bar is
            // the page's, so nothing may stay open over it.
            close_what_is_open(cx);
            let size = |file: &PathBuf| self.item(file).map_or(0, |item| item.size);
            self.asking = Some(Asking {
                size: removed.refused.iter().map(size).sum(),
                files: removed.refused,
                why: Why::BinRefused,
            });
        }
        self.rescan(cx);
        cx.notify();
    }

    /// #43: the pointer moved on the card of `file`. Its hover preview
    /// starts once the pointer has rested there.
    fn pointer_on_card(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let plays = self.item(file).is_some_and(plays_a_hover_preview);
        let rest = self.hover_preview.pointer_on(file, plays);
        self.follow_the_hover_preview(cx);
        let Some(rest) = rest else {
            return;
        };
        // The rest before this one is dropped with its task.
        self.resting = Some(cx.spawn_in(window, async move |page, cx| {
            cx.background_executor().timer(library::REST).await;
            let _ = page.update_in(cx, |page, window, cx| page.rested(rest, window, cx));
        }));
    }

    /// The pointer has rested on a card: its hover preview starts, unless
    /// the pointer has moved since.
    fn rested(&mut self, rest: library::Rest, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.hover_preview.rested(rest).map(Path::to_path_buf) else {
            return;
        };
        // As wide as the card is on this screen, so that a picture costs
        // little to hand to the window.
        let card = (self.layout.card_width * window.scale_factor()).ceil() as u32;
        let widest = card.clamp(1, library::HOVER_PREVIEW_WIDTH);
        #[cfg(test)]
        cx.set_global(tests::Previewed {
            file: file.clone(),
            widest,
        });
        match Playback::open_hover_preview(&file, widest, cx) {
            Ok(preview) => self.preview = Some(preview),
            Err(e) => {
                log::debug!("no hover preview of {}: {e}", file.display());
                self.hover_preview.stop();
            }
        }
        cx.notify();
    }

    /// Stops the hover preview: the page scrolled, a button was pressed,
    /// or the file is about to be needed closed.
    fn stop_the_hover_preview(&mut self, cx: &mut Context<Self>) {
        self.hover_preview.stop();
        self.resting = None;
        self.follow_the_hover_preview(cx);
    }

    /// Closes the video of a hover preview that the rule has ended.
    fn follow_the_hover_preview(&mut self, cx: &mut Context<Self>) {
        if self.hover_preview.playing().is_some() {
            return;
        }
        if let Some(preview) = self.preview.take() {
            preview.close(cx);
            cx.notify();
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
                            .into_any_element()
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
        let file = item.path.clone();
        let hovered = self.hovered.as_ref() == Some(&file);
        let selected = self.selected.contains(&file);
        let kept = item.kept;
        // A listener that acts on this card's file.
        macro_rules! on_file {
            (|$page:ident, $file:ident, $cx:ident| $body:expr) => {{
                let $file = file.clone();
                cx.listener(move |$page, _, _, $cx| {
                    let $file = $file.clone();
                    $body
                })
            }};
        }
        let checkbox = (hovered || selected).then(|| {
            let page = cx.entity();
            let file = file.clone();
            controls(("library-select-area", place))
                .absolute()
                .top_1()
                .left_1()
                .child(Checkbox::new(select_id(place)).checked(selected).on_click(
                    move |checked, _, cx| {
                        let file = file.clone();
                        page.update(cx, |page, cx| page.select(file, Some(*checked), cx));
                    },
                ))
        });
        // A video's Edit opens the editor (#61) and its Share the share
        // panel (#49). A screenshot's are shown so that their place is
        // known, and are off: nothing happens on a click.
        let is_video = item.kind.is_video();
        let not_yet = hovered.then(|| {
            let off = |id: ElementId, icon: IconName, name: &str| {
                Button::new(id)
                    .icon(icon)
                    .xsmall()
                    .disabled(true)
                    .tooltip(format!("{name}: {NOT_YET}"))
            };
            controls(("library-not-yet", place))
                .absolute()
                .top_1()
                .right_1()
                .gap_1()
                // A screenshot's opens the picture editor (#72).
                .child(
                    Button::new(edit_id(place))
                        .icon(IconName::Scissors)
                        .xsmall()
                        .tooltip(MENU_EDIT)
                        .on_click(on_file!(|page, file, cx| page.edit(file, cx))),
                )
                .child(if is_video {
                    Button::new(share_id(place))
                        .icon(IconName::Share2)
                        .xsmall()
                        .tooltip(MENU_SHARE)
                        .on_click(on_file!(|_page, file, cx| crate::share::open(file, cx)))
                } else {
                    off(share_id(place), IconName::Share2, "Share")
                })
        });
        let star = (hovered || kept).then(|| {
            controls(("library-keep-area", place)).child(
                Button::new(keep_id(place))
                    .icon(if kept {
                        IconName::StarOff
                    } else {
                        IconName::Star
                    })
                    .xsmall()
                    .ghost()
                    .selected(kept)
                    .tooltip(if kept { MENU_LET_GO } else { MENU_KEEP })
                    .on_click(on_file!(|page, file, cx| page.keep(file, cx))),
            )
        });
        let more = hovered.then(|| {
            controls(("library-more", place))
                .gap_1()
                .child(
                    Button::new(show_in_folder_id(place))
                        .icon(IconName::FolderOpen)
                        .xsmall()
                        .ghost()
                        .tooltip(MENU_SHOW_IN_FOLDER)
                        .on_click(on_file!(|page, file, cx| page.show_in_folder(file, cx))),
                )
                .child(
                    Button::new(recycle_id(place))
                        .icon(IconName::Trash)
                        .xsmall()
                        .ghost()
                        .tooltip(MENU_RECYCLE)
                        .on_click(on_file!(|page, file, cx| page.recycle(vec![file], cx))),
                )
        });
        let renaming = self.renaming.as_ref().filter(|r| r.file == file);
        let title = match renaming {
            Some(renaming) => div()
                .flex_1()
                .min_w_0()
                .on_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        page.cancel_renaming(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(Input::new(&renaming.title).id(rename_id(place)).xsmall())
                .into_any_element(),
            None => div()
                .id(("library-title-area", place))
                .flex_1()
                .min_w_0()
                // A click on the title does not open the item, so that a
                // double click can rename it.
                .on_click({
                    let file = file.clone();
                    cx.listener(move |page, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 2 {
                            page.start_renaming(file.clone(), window, cx);
                        }
                    })
                })
                .child(
                    Label::new(item.title.clone())
                        .id(title_id(place))
                        .text_sm()
                        .font_medium()
                        .truncate(),
                )
                .into_any_element(),
        };
        let menu = {
            let page = cx.entity();
            let file = file.clone();
            let video = item.kind.is_video();
            let match_id = item.match_id.clone();
            move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                let entry = |label: &'static str,
                             act: fn(&mut Self, PathBuf, &mut Window, &mut Context<Self>)| {
                    let (page, file) = (page.clone(), file.clone());
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let file = file.clone();
                        page.update(cx, |page, cx| act(page, file, window, cx));
                    })
                };
                let off = |label: &'static str| PopupMenuItem::new(label).disabled(true);
                menu.item(entry(
                    if video { MENU_PLAY } else { MENU_OPEN },
                    |page, file, _, cx| {
                        let place = page.listing.items().iter().position(|i| i.path == file);
                        if let Some(place) = place {
                            page.open(place, cx);
                        }
                    },
                ))
                .item(if video {
                    entry(MENU_SHARE, |_, file, _, cx| crate::share::open(file, cx))
                } else {
                    off(MENU_SHARE)
                })
                // A screenshot's opens the picture editor (#72).
                .item(entry(MENU_EDIT, |page, file, _, cx| page.edit(file, cx)))
                .item(entry(MENU_RENAME, |_, file, window, cx| {
                    // The menu takes the keyboard back as it closes, so
                    // the field is put up once it has.
                    cx.spawn_in(window, async move |page, cx| {
                        let _ = page.update_in(cx, |page, window, cx| {
                            page.start_renaming(file, window, cx);
                        });
                    })
                    .detach();
                }))
                .item(entry(
                    if kept { MENU_LET_GO } else { MENU_KEEP },
                    |page, file, _, cx| page.keep(file, cx),
                ))
                .item(entry(MENU_SHOW_IN_FOLDER, |page, file, _, cx| {
                    page.show_in_folder(file, cx);
                }))
                // #44: a match recording's menu copies its match id.
                .when_some(match_id.clone(), |menu, id| {
                    menu.item(
                        PopupMenuItem::new(MENU_COPY_MATCH_ID).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                        }),
                    )
                })
                .separator()
                .item(entry(MENU_RECYCLE, |page, file, _, cx| {
                    page.recycle(vec![file], cx);
                }))
            }
        };
        let picture = self.thumbnails.get(&item.key()).cloned().flatten();
        // #43: the hover preview's picture, over the thumbnail.
        let previewing = self.hover_preview.playing() == Some(&file);
        let preview = self.preview.as_ref().filter(|_| previewing);
        let preview = preview.and_then(Playback::picture).map(|picture| {
            img(picture)
                .id(hover_preview_id(place))
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover)
                .test_support()
        });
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
                // Beside the checkbox.
                .left_8()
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
        // #50: the copy being made because the card was dragged.
        let making_a_copy =
            drag::progress(&file, cx).map(|percent| drag::card_progress(place, percent, cx));
        // #47: the file's content is only in the cloud.
        let online_only = item.is_online_only().then(|| {
            // Above the match's badge, which has the corner.
            let above_the_match = item.match_id.is_some();
            div()
                .absolute()
                .when(above_the_match, |mark| mark.bottom_6())
                .when(!above_the_match, |mark| mark.bottom_1())
                .left_1()
                .px_1()
                .rounded_sm()
                .bg(gpui_kit::black().opacity(0.7))
                .child(
                    Label::new(ONLINE_ONLY)
                        .id(online_only_id(place))
                        .text_xs()
                        .text_color(gpui_kit::white()),
                )
        });
        v_flex()
            .id(card_id(place))
            .test_support()
            .w(px(width))
            .flex_shrink_0()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener(move |page, event: &ClickEvent, _, cx| {
                // #50: letting go after a drag out of the window is no click.
                if page.press.was_drag() {
                    return;
                }
                page.clicked(place, event.modifiers().secondary(cx), cx);
            }))
            .on_mouse_down(MouseButton::Left, {
                let file = file.clone();
                cx.listener(move |page, event: &MouseDownEvent, _, _| {
                    page.press.down(file.clone(), event.position);
                })
            })
            .on_hover({
                let file = file.clone();
                cx.listener(move |page, hovered: &bool, _, cx| {
                    if *hovered {
                        page.hovered = Some(file.clone());
                    } else if page.hovered.as_ref() == Some(&file) {
                        page.hovered = None;
                    }
                    // The hover preview (#43).
                    if !*hovered {
                        page.hover_preview.pointer_left(&file);
                        page.follow_the_hover_preview(cx);
                    }
                    cx.notify();
                })
            })
            // #43: the hover preview waits for the pointer to rest, and a
            // press of any button stops it.
            .on_mouse_move({
                let file = file.clone();
                cx.listener(move |page, _: &MouseMoveEvent, window, cx| {
                    page.pointer_on_card(&file, window, cx);
                })
            })
            .capture_any_mouse_down(cx.listener(|page, _: &MouseDownEvent, _, cx| {
                page.stop_the_hover_preview(cx);
            }))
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
                    .children(preview)
                    .children(badge)
                    .children(new)
                    .children(checkbox)
                    .children(not_yet)
                    .children(of_match)
                    .children(online_only)
                    .children(making_a_copy),
            )
            .child(
                h_flex()
                    .h_6()
                    .gap_1()
                    .child(title)
                    .children(star)
                    .children(more),
            )
            .child(
                Label::new(details)
                    .id(details_id(place))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate(),
            )
            .context_menu(menu)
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
            .child(
                Button::new(SELECT_ALL)
                    .label(if self.all_shown_are_selected() {
                        "Clear selection"
                    } else {
                        "Select all"
                    })
                    .small()
                    .ghost()
                    .on_click(cx.listener(|page, _, _, cx| page.select_all(cx))),
            )
            .child(games)
            // Match id search (#44).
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

    /// The bar at the foot of the page: the selection and what can be done
    /// with it, or the question about deleting for good.
    fn bar(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let theme = cx.theme();
        let content = if let Some(asking) = &self.asking {
            let count = files_text(asking.files.len());
            let question = match asking.why {
                Why::Chosen => format!("Permanently delete {count}? This cannot be undone."),
                Why::BinRefused => format!(
                    "The Recycle Bin will not take {count} ({}). Delete permanently? \
                     This cannot be undone.",
                    size_text(asking.size)
                ),
            };
            h_flex()
                .gap_2()
                .child(Label::new(question).id(BAR_TEXT).text_sm())
                .child(
                    Button::new(DELETE_YES)
                        .label("Delete permanently")
                        .small()
                        .danger()
                        .on_click(cx.listener(|page, _, _, cx| page.answer(true, cx))),
                )
                .child(
                    Button::new(DELETE_NO)
                        .label("Cancel")
                        .small()
                        .outline()
                        .on_click(cx.listener(|page, _, _, cx| page.answer(false, cx))),
                )
        } else if !self.selected.is_empty() {
            let (files, size) = self.selection();
            let text = format!("{} selected · {}", files.len(), size_text(size));
            h_flex()
                .gap_2()
                .child(Label::new(text).id(BAR_TEXT).text_sm())
                .child(
                    Button::new(BAR_RECYCLE)
                        .label(MENU_RECYCLE)
                        .small()
                        .outline()
                        .on_click(cx.listener(|page, _, _, cx| {
                            let (files, _) = page.selection();
                            page.recycle(files, cx);
                        })),
                )
                .child(
                    Button::new(BAR_DELETE)
                        .label("Delete permanently")
                        .small()
                        .outline()
                        .on_click(cx.listener(|page, _, _, cx| page.ask_to_delete_selection(cx))),
                )
                // Send to phone (#51).
                .child(
                    Button::new(BAR_PHONE)
                        .label("Send to phone")
                        .small()
                        .outline()
                        .on_click(cx.listener(|page, _, _, cx| {
                            let (files, _) = page.selection();
                            let files = files
                                .iter()
                                .map(|file| crate::share::phone::Sending::whole(file))
                                .collect();
                            crate::share::phone::open(files, cx);
                        })),
                )
                .child(
                    Button::new(BAR_CLEAR)
                        .icon(IconName::X)
                        .small()
                        .ghost()
                        .tooltip("Clear selection")
                        .on_click(cx.listener(|page, _, _, cx| page.clear_selection(cx))),
                )
        } else {
            return None;
        };
        Some(
            content
                // A long question folds instead of pushing its answers
                // out of a narrow window.
                .flex_wrap()
                .justify_center()
                .max_w(px(620.))
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_lg(),
        )
    }

    fn notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let theme = cx.theme();
        let notice = self.notice.clone()?;
        Some(
            h_flex()
                .gap_2()
                .px_3()
                .py_1()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .child(Label::new(notice).id(NOTICE).text_sm())
                .child(
                    Button::new(NOTICE_CLOSE)
                        .icon(IconName::X)
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.notice = None;
                            cx.notify();
                        })),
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
        // #43: a scroll stops the hover preview; while one plays, its
        // next picture is taken and the next refresh asked for.
        let scrolled_to = self.scroll.offset();
        if scrolled_to != self.scrolled_to {
            self.scrolled_to = scrolled_to;
            self.stop_the_hover_preview(cx);
        }
        if self.hover_preview.playing().is_none()
            && let Some(preview) = self.preview.take()
        {
            preview.close(cx);
        }
        if let Some(preview) = &mut self.preview {
            preview.follow_the_clock(window);
        }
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
        // The page takes the keyboard when nothing has it, so that F2
        // reaches it without a click first.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let notice = self.notice(cx);
        let bar = self.bar(cx);
        let foot = (notice.is_some() || bar.is_some()).then(|| {
            v_flex()
                .absolute()
                .bottom(px(PADDING))
                .left_0()
                .right_0()
                .items_center()
                .gap_2()
                .children(notice)
                .children(bar)
        });
        v_flex()
            .relative()
            .size_full()
            .p(px(PADDING))
            .gap_2()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "f2" && page.renaming.is_none() {
                    page.rename_by_key(window, cx);
                }
            }))
            .children(listed.then(|| self.filters(search, cx)))
            .children(message)
            .children(list)
            .children(foot)
            // #50: the mouse, wherever a press on a card takes it.
            .child(drag::follow_mouse(
                cx.entity(),
                Self::mouse_moved,
                |page, _| page.press.up(),
            ))
    }
}

// #50: dragging a card into another app.
impl LibraryPage {
    fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        // A title being typed is dragged over to select its letters.
        if self.renaming.is_some() {
            return self.press.up();
        }
        let Some(file) = self.press.moved(event) else {
            return;
        };
        // A video whose content is only in the cloud goes as it is: to
        // tell whether it needs a copy, its provider would have to
        // download it first.
        let reads = |item: &Item| item.kind.is_video() && !item.is_online_only();
        let Some(video) = self.item(&file).map(reads) else {
            return;
        };
        let folder = self
            .settings
            .read(cx)
            .recordings_folder()
            .or_else(|| file.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        drag::drag_card(file, video, folder, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Instant;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{Modifiers, MouseButton, ScrollDelta, point};
    use recorder_core::cloud::testing::FakePc;
    use recorder_core::cloud::{Presence, Provider};
    use recorder_core::library::testing::FakeBin;
    use recorder_core::settings::Settings;
    use recorder_media::testing::{TestCodec, TestVideo};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{click, open_page, shown, start_app_with, try_shown};

    /// The app with its window on the library page, a recordings folder
    /// and a data folder in a temp folder.
    struct Fixture {
        dir: TempDir,
        bin: FakeBin,
        /// What the library is told about cloud folders (#47).
        pc: FakePc,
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
            let bin = FakeBin::new(dir.path().join("bin"));
            let pc = FakePc::new();
            Self { dir, bin, pc }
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
            let files = files.with_bin(self.bin.clone());
            let files = files.with_pc(self.pc.clone());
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

    /// The file last shown in its folder.
    pub(super) struct Revealed(pub PathBuf);

    impl gpui_kit::Global for Revealed {}

    fn revealed(cx: &mut TestAppContext) -> Option<PathBuf> {
        cx.update(|cx| cx.try_global::<Revealed>().map(|shown| shown.0.clone()))
    }

    /// Does something in the window, as a person would, and lets what
    /// follows from it finish.
    fn act<R>(cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let window = cx.windows()[0];
        let result = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        result
    }

    /// Puts the pointer on the card at `place`.
    fn hover(place: usize, cx: &mut TestAppContext) {
        act(cx, |window, cx| window.hover(card_id(place), cx));
    }

    /// Clicks a control that a card shows under the pointer.
    fn click_on_card(place: usize, control: ElementId, cx: &mut TestAppContext) {
        hover(place, cx);
        click(control, cx);
    }

    /// Opens the card's right-click menu and chooses the entry `label`.
    fn choose_from_menu(place: usize, label: &str, cx: &mut TestAppContext) {
        act(cx, |window, cx| window.right_click(card_id(place), cx));
        act(cx, |window, cx| {
            let middle = window.find_by_label(label).bounds().center();
            window.pointer_down(middle, MouseButton::Left, cx);
            window.pointer_up(middle, MouseButton::Left, cx);
        });
    }

    fn press(key: &str, cx: &mut TestAppContext) {
        act(cx, |window, cx| window.press(key, cx));
    }

    /// Types a title over the one in the field and presses Enter.
    fn type_title(title: &str, cx: &mut TestAppContext) {
        act(cx, |window, cx| {
            window.press("secondary-a", cx);
            window.press("backspace", cx);
            window.input(title, cx);
        });
        press("enter", cx);
    }

    fn is_disabled(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
        act(cx, |window, _| window.find(id).disabled() == Some(true))
    }

    fn is_checked(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
        act(cx, |window, _| window.find(id).checked() == Some(true))
    }

    /// The names of the files in the recordings folder's `folder`.
    fn names(f: &Fixture, folder: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(f.folder().join(folder))
            .unwrap()
            .map(|file| file.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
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

    #[gpui_kit::test]
    fn a_card_under_the_pointer_shows_its_controls(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        for control in [
            select_id(0),
            keep_id(0),
            show_in_folder_id(0),
            recycle_id(0),
        ] {
            assert!(
                !is_shown(control.clone(), cx),
                "{control} before the pointer"
            );
        }

        hover(0, cx);

        for control in [
            select_id(0),
            keep_id(0),
            show_in_folder_id(0),
            recycle_id(0),
        ] {
            assert!(is_shown(control.clone(), cx), "{control} under the pointer");
        }
    }

    #[gpui_kit::test]
    fn share_is_there_and_off_on_a_screenshot(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let video = f.put_screenshot("Deadlock/a.png", HOUR);
        f.start(cx);
        hover(0, cx);

        assert!(is_disabled(share_id(0), cx));
        // A click on it does nothing at all: the card is not opened
        // either.
        click(share_id(0), cx);

        assert!(!is_shown(crate::share::PANEL, cx));
        assert_eq!(cx.opened_path(), None);
        assert!(video.exists());
        assert_eq!(f.bin.holds(), [] as [&str; 0]);
    }

    #[gpui_kit::test]
    fn a_right_click_opens_a_menu_of_the_same_actions(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);

        act(cx, |window, cx| window.right_click(card_id(0), cx));

        let entries = [
            (MENU_PLAY, false),
            (MENU_SHARE, false),
            (MENU_EDIT, false),
            (MENU_RENAME, false),
            (MENU_KEEP, false),
            (MENU_SHOW_IN_FOLDER, false),
            (MENU_RECYCLE, false),
        ];
        for (label, off) in entries {
            let disabled = act(cx, |window, _| {
                let entry = window.try_find_by_label(label);
                entry
                    .unwrap_or_else(|| panic!("no {label} in the menu"))
                    .disabled()
            });
            assert_eq!(disabled == Some(true), off, "{label}");
        }
    }

    #[gpui_kit::test]
    fn the_menu_s_actions_act_on_its_card(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/newer.mp4", HOUR);
        let older = f.put("Deadlock/older.mp4", 2 * HOUR);
        f.start(cx);

        choose_from_menu(1, MENU_SHOW_IN_FOLDER, cx);
        assert_eq!(revealed(cx), Some(older));

        choose_from_menu(1, MENU_KEEP, cx);
        assert!(is_shown(keep_id(1), cx), "a kept card shows its star");

        choose_from_menu(1, MENU_RECYCLE, cx);
        assert_eq!(titles(cx), ["newer"]);
        assert_eq!(f.bin.holds(), ["older.mp4"]);
    }

    #[gpui_kit::test]
    fn the_star_keeps_an_item_and_lets_it_go(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let file = f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        let kept = |f: &Fixture| {
            let index = LibraryFiles::in_folder(&f.dir.path().join("data"));
            let items =
                index.index(|index| index.list(&f.folder(), library::scan(&f.folder()).unwrap()));
            items.iter().any(|item| item.path == file && item.kept)
        };

        click_on_card(0, keep_id(0), cx);

        assert!(kept(&f));
        // The star stays on the card when the pointer has gone.
        act(cx, |window, cx| window.hover(SHOW_ALL, cx));
        assert!(is_shown(keep_id(0), cx));
        assert!(!is_shown(recycle_id(0), cx));

        click_on_card(0, keep_id(0), cx);

        assert!(!kept(&f));
        act(cx, |window, cx| window.hover(SHOW_ALL, cx));
        assert!(!is_shown(keep_id(0), cx));
    }

    #[gpui_kit::test]
    fn a_star_that_could_not_be_written_turns_back(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let file = f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        // The file goes behind the app's back: there is nothing to mark.
        fs::remove_file(file).unwrap();

        click_on_card(0, keep_id(0), cx);

        let notice = shown(NOTICE, cx);
        assert!(notice.starts_with("Couldn't keep this item"), "{notice}");
        act(cx, |window, cx| window.hover(SHOW_ALL, cx));
        assert!(!is_shown(keep_id(0), cx), "the star stayed on");
    }

    #[gpui_kit::test]
    fn f2_renames_the_item_under_the_pointer(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/Deadlock 2026-12-09 21-03-11.mp4", HOUR);
        f.start(cx);
        hover(0, cx);

        press("f2", cx);
        assert!(is_shown(rename_id(0), cx));
        type_title("the pentakill", cx);

        assert_eq!(titles(cx), ["the pentakill"]);
        assert_eq!(
            names(&f, "Deadlock"),
            ["the pentakill 2026-12-09 21-03-11.mp4"]
        );
        assert!(!is_shown(rename_id(0), cx));
        assert!(!is_shown(new_id(0), cx), "a renamed item is not a new one");
    }

    #[gpui_kit::test]
    fn a_double_click_on_the_title_renames_and_a_taken_name_gets_a_number(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/ace.mp4", HOUR);
        f.put_video("Deadlock/other.mp4", 2 * HOUR);
        f.start(cx);

        act(cx, |window, cx| window.double_click(title_id(1), cx));
        assert!(!is_shown(player::PICTURE, cx), "the click opened the video");
        type_title("ace", cx);

        assert_eq!(names(&f, "Deadlock"), ["ace (2).mp4", "ace.mp4"]);
    }

    #[gpui_kit::test]
    fn the_menu_renames_and_what_was_kept_stays_kept(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        click_on_card(0, keep_id(0), cx);

        choose_from_menu(0, MENU_RENAME, cx);
        assert!(is_shown(rename_id(0), cx));
        type_title("b", cx);

        assert_eq!(names(&f, "Deadlock"), ["b.mp4"]);
        assert_eq!(titles(cx), ["b"]);
        // Read again from the folder and the index, the star is still on.
        open_page(PAGE, cx);
        act(cx, |window, cx| window.hover(SHOW_ALL, cx));
        assert!(is_shown(keep_id(0), cx));
    }

    #[gpui_kit::test]
    fn escape_leaves_the_title_as_it_was(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        hover(0, cx);
        press("f2", cx);
        act(cx, |window, cx| window.input("zzz", cx));

        press("escape", cx);

        assert!(!is_shown(rename_id(0), cx));
        assert_eq!(titles(cx), ["a"]);
        assert_eq!(names(&f, "Deadlock"), ["a.mp4"]);
    }

    #[gpui_kit::test]
    fn a_rename_that_fails_says_so_and_changes_nothing(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let file = f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        hover(0, cx);
        press("f2", cx);
        fs::remove_file(file).unwrap();

        type_title("b", cx);

        let notice = shown(NOTICE, cx);
        assert!(notice.starts_with("Couldn't rename"), "{notice}");
        assert_eq!(names(&f, "Deadlock"), [] as [&str; 0]);
    }

    #[gpui_kit::test]
    fn a_card_s_bin_button_sends_the_file_to_the_recycle_bin_without_asking(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        f.put("Deadlock/going.mp4", HOUR);
        f.put("Deadlock/staying.mp4", 2 * HOUR);
        f.start(cx);

        click_on_card(0, recycle_id(0), cx);

        assert_eq!(titles(cx), ["staying"]);
        assert_eq!(names(&f, "Deadlock"), ["staying.mp4"]);
        assert_eq!(f.bin.holds(), ["going.mp4"]);
        assert!(!is_shown(BAR_TEXT, cx));
    }

    #[gpui_kit::test]
    fn a_file_the_bin_will_not_take_is_deleted_only_after_a_yes(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let huge = f.put("Deadlock/huge.mp4", HOUR);
        f.bin.refuse("huge.mp4");
        f.start(cx);

        click_on_card(0, recycle_id(0), cx);

        // It is still there, and the bar asks.
        assert!(huge.exists());
        assert_eq!(titles(cx), ["huge"]);
        let question = shown(BAR_TEXT, cx);
        assert!(
            question.starts_with("The Recycle Bin will not take 1 file (")
                && question.ends_with("Delete permanently? This cannot be undone."),
            "{question}"
        );

        click(DELETE_NO, cx);

        assert!(huge.exists());
        assert!(!is_shown(BAR_TEXT, cx));

        click_on_card(0, recycle_id(0), cx);
        click(DELETE_YES, cx);

        assert!(!huge.exists());
        assert_eq!(shown(MESSAGE, cx), EMPTY);
        assert_eq!(f.bin.holds(), [] as [&str; 0]);
    }

    #[gpui_kit::test]
    fn a_file_in_use_is_skipped_and_stays_listed(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let playing = f.put("Deadlock/playing.mp4", HOUR);
        f.put("Deadlock/idle.mp4", 2 * HOUR);
        f.bin.hold("playing.mp4", true);
        f.start(cx);
        click(SELECT_ALL, cx);

        click(BAR_RECYCLE, cx);

        assert!(playing.exists());
        assert_eq!(titles(cx), ["playing"]);
        assert_eq!(f.bin.holds(), ["idle.mp4"]);
        assert_eq!(
            shown(NOTICE, cx),
            "1 file is in use and stayed where it was."
        );
        // It is still selected, and nothing asks about deleting it.
        assert!(shown(BAR_TEXT, cx).starts_with("1 selected"));

        click(NOTICE_CLOSE, cx);

        assert!(!is_shown(NOTICE, cx));
    }

    #[gpui_kit::test]
    fn checkboxes_and_ctrl_clicks_build_a_selection_the_bar_counts(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let a = f.put_video("Deadlock/a.mp4", HOUR);
        let b = f.put("Deadlock/b.mp4", 2 * HOUR);
        f.put("Deadlock/c.mp4", 3 * HOUR);
        f.start(cx);
        assert!(!is_shown(BAR_TEXT, cx));
        let size = |files: &[&PathBuf]| {
            size_text(files.iter().map(|f| fs::metadata(f).unwrap().len()).sum())
        };

        click_on_card(1, select_id(1), cx);

        assert_eq!(shown(BAR_TEXT, cx), format!("1 selected · {}", size(&[&b])));
        // A selected card keeps its checkbox when the pointer has gone.
        act(cx, |window, cx| window.hover(SHOW_ALL, cx));
        assert!(is_checked(select_id(1), cx));

        let ctrl = cx.update(|cx| Modifiers::secondary_key(cx));
        act(cx, |window, cx| {
            window.click_with_modifiers(card_id(0), ctrl, cx)
        });

        assert!(!is_shown(player::PICTURE, cx), "the click opened the video");
        assert_eq!(
            shown(BAR_TEXT, cx),
            format!("2 selected · {}", size(&[&a, &b]))
        );

        act(cx, |window, cx| {
            window.click_with_modifiers(card_id(0), ctrl, cx)
        });

        assert_eq!(shown(BAR_TEXT, cx), format!("1 selected · {}", size(&[&b])));

        click(BAR_CLEAR, cx);

        assert!(!is_shown(BAR_TEXT, cx));
        assert!(!is_shown(select_id(1), cx));
    }

    #[gpui_kit::test]
    fn select_all_takes_what_the_filter_shows_and_then_clears(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.put("Deadlock/b.mp4", 2 * HOUR);
        f.put_screenshot("Deadlock/c.png", 3 * HOUR);
        f.start(cx);
        click(SHOW_VIDEOS, cx);
        assert_eq!(label(SELECT_ALL, cx), "Select all");

        click(SELECT_ALL, cx);

        assert!(shown(BAR_TEXT, cx).starts_with("2 selected"));
        assert_eq!(label(SELECT_ALL, cx), "Clear selection");

        click(SELECT_ALL, cx);

        assert!(!is_shown(BAR_TEXT, cx));
    }

    #[gpui_kit::test]
    fn the_bar_sends_the_selection_to_the_recycle_bin(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.put("Deadlock/b.mp4", 2 * HOUR);
        f.put_screenshot("Deadlock/c.png", 3 * HOUR);
        f.start(cx);
        click(SHOW_VIDEOS, cx);
        click(SELECT_ALL, cx);

        click(BAR_RECYCLE, cx);

        assert_eq!(names(&f, "Deadlock"), ["c.png"]);
        assert_eq!(f.bin.holds(), ["a.mp4", "b.mp4"]);
        assert!(!is_shown(BAR_TEXT, cx));
    }

    #[gpui_kit::test]
    fn delete_permanently_asks_in_the_bar_first(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put("Deadlock/a.mp4", HOUR);
        f.put("Deadlock/b.mp4", 2 * HOUR);
        f.put("Deadlock/c.mp4", 3 * HOUR);
        f.start(cx);
        click_on_card(0, select_id(0), cx);
        click_on_card(1, select_id(1), cx);

        click(BAR_DELETE, cx);

        assert_eq!(
            shown(BAR_TEXT, cx),
            "Permanently delete 2 files? This cannot be undone."
        );
        assert_eq!(names(&f, "Deadlock").len(), 3, "deleted before the answer");

        click(DELETE_NO, cx);

        assert_eq!(names(&f, "Deadlock").len(), 3);
        assert!(shown(BAR_TEXT, cx).starts_with("2 selected"));

        click(BAR_DELETE, cx);
        click(DELETE_YES, cx);

        assert_eq!(names(&f, "Deadlock"), ["c.mp4"]);
        assert_eq!(titles(cx), ["c"]);
        assert_eq!(f.bin.holds(), [] as [&str; 0]);
        assert!(!is_shown(BAR_TEXT, cx));
    }

    #[gpui_kit::test]
    fn show_in_folder_shows_the_file_in_its_folder(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let file = f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);

        click_on_card(0, show_in_folder_id(0), cx);

        assert_eq!(revealed(cx), Some(file));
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

        assert!(menu_has(0, MENU_COPY_MATCH_ID, cx));
        click_entry(MENU_COPY_MATCH_ID, cx);

        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("81038409"));
        // A video of no match has the menu without the entry.
        assert!(menu_has(1, MENU_RECYCLE, cx));
        assert!(!menu_has(1, MENU_COPY_MATCH_ID, cx));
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

    // Cloud folders (#47).

    /// A fixture whose recordings folder is OneDrive's.
    fn in_onedrive() -> Fixture {
        let f = Fixture::new();
        f.pc.set_variable("OneDrive", f.folder());
        f.pc.run(Provider::OneDrive, true);
        f
    }

    /// Closes the window and opens it again: another page, the same files.
    fn open_the_window_again(cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.update(crate::app::show_window);
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn an_online_only_item_shows_its_cached_thumbnail_and_is_never_opened_for_one(
        cx: &mut TestAppContext,
    ) {
        let f = in_onedrive();
        let seen = f.put_video("Deadlock/seen.mp4", HOUR);
        let unseen = f.put_video("Deadlock/unseen.mp4", 2 * HOUR);
        f.pc.set_presence(&unseen, Presence::OnlineOnly);
        f.start(cx);

        // Newest first: "seen" is here, and "unseen" was never read.
        assert!(is_shown(thumbnail_id(0), cx));
        assert!(!is_shown(online_only_id(0), cx));
        assert!(!is_shown(thumbnail_id(1), cx));
        assert!(is_shown(online_only_id(1), cx));
        assert_eq!(f.thumbnails_cached(), 1, "the online-only file was opened");

        // The provider frees the one and the other is downloaded.
        f.pc.set_presence(&seen, Presence::OnlineOnly);
        f.pc.set_presence(&unseen, Presence::Here);
        open_the_window_again(cx);

        assert!(is_shown(thumbnail_id(0), cx), "from the cache");
        assert_eq!(shown(length_id(0), cx), "0:02");
        assert!(is_shown(online_only_id(0), cx));
        assert!(is_shown(thumbnail_id(1), cx), "read now that it is here");
        assert_eq!(f.thumbnails_cached(), 2);
    }

    #[gpui_kit::test]
    fn an_online_only_video_is_downloaded_before_it_plays(cx: &mut TestAppContext) {
        let f = in_onedrive();
        let video = f.put_video("Deadlock/a.mp4", HOUR);
        f.pc.set_presence(&video, Presence::OnlineOnly);
        f.start(cx);
        assert!(!is_shown(thumbnail_id(0), cx));

        click(card_id(0), cx);

        until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));
        assert_eq!(f.pc.downloaded(), [video]);
        assert_eq!(shown(player::TITLE, cx), "a");
        assert!(!is_shown(online_only_id(0), cx));
        assert!(!is_shown(NOTICE, cx));
    }

    #[gpui_kit::test]
    fn a_video_that_cannot_be_downloaded_says_so_and_does_not_play(cx: &mut TestAppContext) {
        let f = in_onedrive();
        let video = f.put_video("Deadlock/a.mp4", HOUR);
        f.pc.set_presence(&video, Presence::OnlineOnly);
        f.pc.refuse(&video);
        f.start(cx);

        click(card_id(0), cx);

        until("said so", cx, |cx| {
            is_shown(NOTICE, cx) && shown(NOTICE, cx).contains("could not")
        });
        assert_eq!(
            shown(NOTICE, cx),
            "\"a\" could not be downloaded: the provider said no"
        );
        assert!(!is_shown(player::PICTURE, cx));
        assert!(is_shown(online_only_id(0), cx));
    }

    #[gpui_kit::test]
    fn a_video_that_is_here_plays_without_a_download(cx: &mut TestAppContext) {
        let f = in_onedrive();
        f.put_video("Deadlock/a.mp4", HOUR);
        f.start(cx);

        click(card_id(0), cx);

        until("showed the video", cx, |cx| is_shown(player::PICTURE, cx));
        assert_eq!(f.pc.downloaded(), [] as [PathBuf; 0]);
    }

    // #43: the hover preview.

    /// What the last hover preview was opened with.
    pub(super) struct Previewed {
        pub file: PathBuf,
        pub widest: u32,
    }

    impl gpui_kit::Global for Previewed {}

    /// Lets `time` pass on the page's clock.
    fn wait(time: Duration, cx: &mut TestAppContext) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    /// Whether the card at `place` shows a hover preview's picture.
    fn previews(place: usize, cx: &mut TestAppContext) -> bool {
        is_shown(hover_preview_id(place), cx)
    }

    /// Gives a hover preview that should not be there the time to show a
    /// picture, and says whether the card at `place` stayed without one.
    fn stays_still(place: usize, cx: &mut TestAppContext) -> bool {
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(10));
            if previews(place, cx) {
                return false;
            }
        }
        true
    }

    /// Rests the pointer on the card at `place` until it previews.
    fn rest_on(place: usize, cx: &mut TestAppContext) {
        hover(place, cx);
        wait(library::REST, cx);
        until("previewing", cx, |cx| previews(place, cx));
    }

    #[gpui_kit::test]
    fn a_card_previews_once_the_pointer_has_rested_on_it_for_600_ms(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/a.mp4", HOUR);
        f.start(cx);
        until("thumbnailed", cx, |cx| is_shown(thumbnail_id(0), cx));

        hover(0, cx);
        wait(Duration::from_millis(599), cx);
        assert!(stays_still(0, cx), "it previewed before 600 ms had passed");

        wait(Duration::from_millis(1), cx);
        until("previewing", cx, |cx| previews(0, cx));
    }

    #[gpui_kit::test]
    fn the_preview_stops_when_the_pointer_leaves_the_card(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/a.mp4", HOUR);
        f.start(cx);
        rest_on(0, cx);

        act(cx, |window, cx| window.hover(SHOW_ALL, cx));

        assert!(stays_still(0, cx));
        // And a pointer that left during the rest starts nothing.
        hover(0, cx);
        wait(Duration::from_millis(300), cx);
        act(cx, |window, cx| window.hover(SHOW_ALL, cx));
        wait(library::REST, cx);
        assert!(stays_still(0, cx));
    }

    #[gpui_kit::test]
    fn the_preview_stops_on_a_press(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/a.mp4", HOUR);
        f.start(cx);
        rest_on(0, cx);

        act(cx, |window, cx| {
            let on_the_card = window.find(card_id(0)).bounds().center();
            window.pointer_down(on_the_card, MouseButton::Right, cx);
        });

        assert!(stays_still(0, cx));
    }

    #[gpui_kit::test]
    fn the_preview_stops_on_a_scroll(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/a.mp4", HOUR);
        for number in 0..60u32 {
            f.put(
                &format!("Deadlock/video {number:02}.mp4"),
                (2 + number) * HOUR,
            );
        }
        f.start(cx);
        rest_on(0, cx);

        act(cx, |window, cx| {
            let down = ScrollDelta::Pixels(point(px(0.), px(-40.)));
            window.scroll(card_id(0), down, cx);
        });

        assert!(is_shown(title_id(0), cx), "the card is still in view");
        assert!(stays_still(0, cx));
    }

    #[gpui_kit::test]
    fn one_card_previews_at_a_time(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/a.mp4", HOUR);
        f.put_video("Deadlock/b.mp4", 2 * HOUR);
        f.start(cx);
        rest_on(0, cx);

        hover(1, cx);

        assert!(stays_still(0, cx), "the first stops as the pointer goes");
        wait(library::REST, cx);
        until("previewing the second", cx, |cx| previews(1, cx));
        assert!(!previews(0, cx));
    }

    #[gpui_kit::test]
    fn a_screenshot_never_previews(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_screenshot("Deadlock/a screenshot.png", HOUR);
        f.start(cx);

        hover(0, cx);
        wait(library::REST, cx);

        assert!(stays_still(0, cx));
        assert!(cx.update(|cx| cx.try_global::<Previewed>().is_none()));
    }

    #[gpui_kit::test]
    fn a_preview_is_decoded_at_the_card_s_width(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let big = TestVideo {
            width: 1920,
            height: 1080,
            seconds: 1,
            ..TestVideo::new(TestCodec::H264)
        }
        .make();
        f.write("Deadlock/a.mp4", &fs::read(big.path()).unwrap(), HOUR);
        f.start(cx);

        rest_on(0, cx);

        let card = act(cx, |window, _| {
            let width = window.find(card_id(0)).bounds().size.width;
            (width.as_f32() * window.scale_factor()).ceil() as u32
        });
        let (file, widest) = cx.update(|cx| {
            let previewed = cx.global::<Previewed>();
            (previewed.file.clone(), previewed.widest)
        });
        assert_eq!(file, f.folder().join("Deadlock/a.mp4"));
        assert_eq!(widest, card);
        assert!(widest < 1280, "a card is {widest} pixels wide");
    }

    #[gpui_kit::test]
    fn renaming_stops_the_preview_so_the_file_is_free(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_video("Deadlock/a.mp4", HOUR);
        f.start(cx);
        rest_on(0, cx);

        press("f2", cx);

        assert!(is_shown(rename_id(0), cx));
        assert!(stays_still(0, cx));
    }

    #[gpui_kit::test]
    fn an_online_only_video_never_previews(cx: &mut TestAppContext) {
        let f = in_onedrive();
        let video = f.put_video("Deadlock/a.mp4", HOUR);
        f.start(cx);
        until("thumbnailed", cx, |cx| is_shown(thumbnail_id(0), cx));
        // The provider frees the file once the app knows all about it.
        f.pc.set_presence(&video, Presence::OnlineOnly);
        open_the_window_again(cx);
        assert!(is_shown(online_only_id(0), cx));

        hover(0, cx);
        wait(library::REST, cx);

        assert!(stays_still(0, cx));
        assert!(
            cx.update(|cx| cx.try_global::<Previewed>().is_none()),
            "the file was opened, which downloads it"
        );
        assert_eq!(f.pc.downloaded(), [] as [PathBuf; 0]);
    }

    // The player's extras and the picture viewer (#41).

    /// Whether the index marks `file` as kept.
    fn is_kept(f: &Fixture, file: &Path) -> bool {
        let index = LibraryFiles::in_folder(&f.dir.path().join("data"));
        let items =
            index.index(|index| index.list(&f.folder(), library::scan(&f.folder()).unwrap()));
        items.iter().any(|item| item.path == file && item.kept)
    }

    /// The name a button goes by, which says what a press of it does.
    fn name(id: &'static str, cx: &mut TestAppContext) -> String {
        act(cx, |window, _| {
            window.find(id).label().unwrap_or_default().to_string()
        })
    }

    /// What is open over the page: the player's title, or the viewer's.
    fn open_over_the_page(cx: &mut TestAppContext) -> Option<(&'static str, String)> {
        let playing = try_shown(player::TITLE, cx).map(|title| ("player", title));
        let viewing = try_shown(viewer::TITLE, cx).map(|title| ("viewer", title));
        assert!(playing.is_none() || viewing.is_none(), "both are open");
        playing.or(viewing)
    }

    fn playing(title: &str) -> Option<(&'static str, String)> {
        Some(("player", title.to_string()))
    }

    fn viewing(title: &str) -> Option<(&'static str, String)> {
        Some(("viewer", title.to_string()))
    }

    /// Newest first: a video, a screenshot, and two more videos.
    fn four_items(f: &Fixture) -> [PathBuf; 4] {
        [
            f.put("Deadlock/newest.mp4", HOUR),
            f.put_screenshot("Deadlock/shot.png", 2 * HOUR),
            f.put("Deadlock/middle.mp4", 3 * HOUR),
            f.put("Deadlock/oldest.mp4", 4 * HOUR),
        ]
    }

    #[gpui_kit::test]
    fn previous_and_next_move_through_the_items_shown_whatever_their_kind(cx: &mut TestAppContext) {
        let f = Fixture::new();
        // Videos that play: the player's buttons are on its floating bar.
        f.put_video("Deadlock/newest.mp4", HOUR);
        f.put_screenshot("Deadlock/shot.png", 2 * HOUR);
        f.put_video("Deadlock/middle.mp4", 3 * HOUR);
        f.put_video("Deadlock/oldest.mp4", 4 * HOUR);
        f.start(cx);
        click(card_id(2), cx);
        assert_eq!(open_over_the_page(cx), playing("middle"));

        press("pagedown", cx);
        assert_eq!(open_over_the_page(cx), playing("oldest"));
        // Nothing comes after the last one.
        click(player::NEXT, cx);
        assert_eq!(open_over_the_page(cx), playing("oldest"));

        click(player::PREVIOUS, cx);
        assert_eq!(open_over_the_page(cx), playing("middle"));
        // The item before it is a screenshot: the viewer takes over.
        press("pageup", cx);
        assert_eq!(open_over_the_page(cx), viewing("shot"));

        press("left", cx);
        assert_eq!(open_over_the_page(cx), playing("newest"));
        // Nothing comes before the first one.
        click(player::PREVIOUS, cx);
        assert_eq!(open_over_the_page(cx), playing("newest"));

        click(player::NEXT, cx);
        assert_eq!(open_over_the_page(cx), viewing("shot"));
        click(viewer::NEXT, cx);
        assert_eq!(open_over_the_page(cx), playing("middle"));
        click(player::PREVIOUS, cx);
        click(viewer::PREVIOUS, cx);
        assert_eq!(open_over_the_page(cx), playing("newest"));
    }

    #[gpui_kit::test]
    fn previous_and_next_stay_inside_the_filter_and_the_search(cx: &mut TestAppContext) {
        let f = Fixture::new();
        four_items(&f);
        f.put("Other Game/between.mp4", 2 * HOUR + HOUR / 2);
        f.start(cx);

        // Videos only: the screenshot is not among the items.
        click(SHOW_VIDEOS, cx);
        click(card_id(0), cx);
        assert_eq!(open_over_the_page(cx), playing("newest"));
        press("pagedown", cx);
        assert_eq!(open_over_the_page(cx), playing("between"));
        press("escape", cx);

        // One game: the other game's video is not among them either.
        choose_game("Deadlock (3)", cx);
        click(card_id(0), cx);
        press("pagedown", cx);
        assert_eq!(open_over_the_page(cx), playing("middle"));
        press("escape", cx);

        type_in_search("est", cx);
        click(card_id(0), cx);
        press("pagedown", cx);
        assert_eq!(open_over_the_page(cx), playing("oldest"));
    }

    #[gpui_kit::test]
    fn a_screenshot_opens_in_the_viewer_as_its_thumbnail_and_then_itself(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let shot = f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);
        until("made the thumbnail", cx, |cx| is_shown(thumbnail_id(0), cx));

        // Clicked without letting the reading of the picture run.
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(card_id(0), cx);
        })
        .unwrap();
        let (thumbnail, itself) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let visible = |id| window.try_find(id).is_some_and(|picture| picture.visible());
                (visible(viewer::THUMBNAIL), visible(viewer::PICTURE))
            })
            .unwrap();
        assert!(thumbnail && !itself, "the thumbnail comes first");

        cx.run_until_parked();

        assert!(is_shown(viewer::PICTURE, cx));
        assert!(!is_shown(viewer::THUMBNAIL, cx));
        assert_eq!(shown(viewer::TITLE, cx), "shot");
        let details = shown(viewer::DETAILS, cx);
        let size = size_text(fs::metadata(&shot).unwrap().len());
        assert!(
            details.ends_with(&format!(" · {size} · 640×360")),
            "{details}"
        );
        // Nothing was handed to another program.
        assert_eq!(cx.opened_path(), None);
    }

    #[gpui_kit::test]
    fn a_picture_that_cannot_be_read_says_so_over_its_thumbnail(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let shot = f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);
        until("made the thumbnail", cx, |cx| is_shown(thumbnail_id(0), cx));
        // Damaged after the library looked: the same size and time.
        let file = fs::metadata(&shot).unwrap();
        fs::write(&shot, vec![0u8; file.len() as usize]).unwrap();
        let damaged = fs::File::options().write(true).open(&shot).unwrap();
        damaged.set_modified(file.modified().unwrap()).unwrap();

        click(card_id(0), cx);

        assert!(is_shown(viewer::THUMBNAIL, cx));
        assert!(!is_shown(viewer::PICTURE, cx));
        let error = shown(viewer::ERROR, cx);
        assert!(error.starts_with("This picture can't be shown"), "{error}");
    }

    #[gpui_kit::test]
    fn back_escape_and_a_click_outside_each_close_the_viewer(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);

        click(card_id(0), cx);
        assert!(is_shown(viewer::VIEWER, cx));
        click(viewer::BACK, cx);
        assert!(!is_shown(viewer::VIEWER, cx));

        click(card_id(0), cx);
        press("escape", cx);
        assert!(!is_shown(viewer::VIEWER, cx));

        click(card_id(0), cx);
        act(cx, |window, cx| {
            let corner = window.find(viewer::AROUND).bounds().origin + point(px(5.), px(5.));
            window.pointer_down(corner, MouseButton::Left, cx);
            window.pointer_up(corner, MouseButton::Left, cx);
        });
        assert!(!is_shown(viewer::VIEWER, cx));
        assert_eq!(titles(cx), ["shot"]);
    }

    #[gpui_kit::test]
    fn copy_in_the_viewer_puts_the_picture_and_its_file_on_the_clipboard(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let shot = f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);
        click(card_id(0), cx);

        click(viewer::COPY, cx);

        assert_eq!(shown(viewer::SAID, cx), "Copied");
        let copied = cx.read_from_clipboard().expect("something was copied");
        let mut picture = None;
        let mut files = Vec::new();
        for entry in copied.entries() {
            match entry {
                gpui_kit::ClipboardEntry::Image(image) => picture = Some(image.clone()),
                gpui_kit::ClipboardEntry::ExternalPaths(paths) => files = paths.paths().to_vec(),
                gpui_kit::ClipboardEntry::String(_) => panic!("no text was copied"),
            }
        }
        assert_eq!(files, [shot]);
        let picture = picture.expect("the picture was copied");
        assert_eq!(picture.format, gpui_kit::ImageFormat::Png);
        let pixels = image::load_from_memory(&picture.bytes).unwrap().to_rgb8();
        assert_eq!(pixels.dimensions(), (640, 360));
        assert_eq!(pixels.get_pixel(320, 180).0, [0, 120, 255]);

        // Ctrl+C does the same.
        cx.write_to_clipboard(ClipboardItem::new_string("something else".into()));
        press("ctrl-c", cx);
        let copied = cx.read_from_clipboard().unwrap();
        assert_eq!(copied.entries().len(), 2);
    }

    #[gpui_kit::test]
    fn show_in_folder_in_the_viewer_shows_the_picture_s_file(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let shot = f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);
        click(card_id(0), cx);

        click(viewer::SHOW_IN_FOLDER, cx);

        assert_eq!(revealed(cx), Some(shot));
        assert!(is_shown(viewer::VIEWER, cx));
    }

    #[gpui_kit::test]
    fn the_bin_in_the_viewer_recycles_the_picture_and_shows_what_comes_next(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        f.put_screenshot("Deadlock/first.png", HOUR);
        f.put_screenshot("Deadlock/second.png", 2 * HOUR);
        f.put_screenshot("Deadlock/third.png", 3 * HOUR);
        f.start(cx);
        click(card_id(1), cx);

        click(viewer::RECYCLE, cx);

        assert_eq!(f.bin.holds(), ["second.png"]);
        assert_eq!(open_over_the_page(cx), viewing("third"));

        // After the last item comes the one before it, and Del is the
        // bin's key.
        press("delete", cx);
        assert_eq!(f.bin.holds(), ["second.png", "third.png"]);
        assert_eq!(open_over_the_page(cx), viewing("first"));

        // With nothing left, the viewer closes.
        press("delete", cx);
        assert_eq!(names(&f, "Deadlock"), [] as [&str; 0]);
        assert_eq!(open_over_the_page(cx), None);
        assert_eq!(shown(MESSAGE, cx), EMPTY);
    }

    #[gpui_kit::test]
    fn the_bin_in_the_player_recycles_the_video_and_plays_what_comes_next(cx: &mut TestAppContext) {
        let f = Fixture::new();
        four_items(&f);
        f.start(cx);
        click(card_id(2), cx);

        click(player::RECYCLE, cx);

        assert_eq!(f.bin.holds(), ["middle.mp4"]);
        assert_eq!(open_over_the_page(cx), playing("oldest"));

        press("delete", cx);
        assert_eq!(f.bin.holds(), ["middle.mp4", "oldest.mp4"]);
        assert_eq!(open_over_the_page(cx), viewing("shot"));
        press("escape", cx);
        assert_eq!(titles(cx), ["newest", "shot"]);
    }

    #[gpui_kit::test]
    fn a_video_the_bin_will_not_take_is_asked_about_with_the_player_out_of_the_way(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        let huge = f.put("Deadlock/huge.mp4", HOUR);
        f.put("Deadlock/other.mp4", 2 * HOUR);
        f.bin.refuse("huge.mp4");
        f.start(cx);
        click(card_id(0), cx);

        click(player::RECYCLE, cx);

        // Nothing was deleted, and the question can be seen and answered.
        assert!(huge.exists());
        assert_eq!(open_over_the_page(cx), None);
        assert!(shown(BAR_TEXT, cx).starts_with("The Recycle Bin will not take 1 file ("));
        click(DELETE_NO, cx);
        assert!(huge.exists());
    }

    #[gpui_kit::test]
    fn the_star_in_the_player_keeps_the_item_and_lets_it_go(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let file = f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        click(card_id(0), cx);
        assert_eq!(name(player::KEEP, cx), "Keep");

        click(player::KEEP, cx);

        assert_eq!(name(player::KEEP, cx), "Stop keeping");
        assert!(is_kept(&f, &file));

        // Ctrl+D is the star's key.
        press("ctrl-d", cx);
        assert_eq!(name(player::KEEP, cx), "Keep");
        assert!(!is_kept(&f, &file));

        // A kept item opens with its star on.
        press("ctrl-d", cx);
        press("escape", cx);
        click(card_id(0), cx);
        assert_eq!(name(player::KEEP, cx), "Stop keeping");
    }

    #[gpui_kit::test]
    fn the_star_in_the_viewer_keeps_the_picture(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let shot = f.put_screenshot("Deadlock/shot.png", HOUR);
        f.start(cx);
        click(card_id(0), cx);

        click(viewer::KEEP, cx);

        assert_eq!(name(viewer::KEEP, cx), "Stop keeping");
        assert!(is_kept(&f, &shot));
        press("ctrl-d", cx);
        assert_eq!(name(viewer::KEEP, cx), "Keep");
        assert!(!is_kept(&f, &shot));
    }

    #[gpui_kit::test]
    fn a_star_in_the_player_that_could_not_be_written_turns_back(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let file = f.put("Deadlock/a.mp4", HOUR);
        f.start(cx);
        click(card_id(0), cx);
        // Gone behind the page's back: the mark has no file to be for.
        fs::remove_file(&file).unwrap();

        click(player::KEEP, cx);

        assert_eq!(name(player::KEEP, cx), "Keep");
    }

    // The editor (#61).

    #[gpui_kit::test]
    fn an_online_only_video_is_downloaded_before_it_is_edited(cx: &mut TestAppContext) {
        let f = in_onedrive();
        let video = f.put_video("Deadlock/a.mp4", HOUR);
        f.pc.set_presence(&video, Presence::OnlineOnly);
        f.start(cx);

        hover(0, cx);
        click(edit_id(0), cx);

        until("opened the editor", cx, |cx| {
            is_shown(crate::editor::EDITOR, cx)
        });
        assert_eq!(f.pc.downloaded(), [video]);
        assert_eq!(shown(crate::editor::TITLE, cx), "Edit a");
        // It is edited, not played.
        assert!(!is_shown(player::PLAYER, cx));
        assert!(!is_shown(online_only_id(0), cx));
        assert!(!is_shown(NOTICE, cx));
    }

    #[gpui_kit::test]
    fn a_video_that_cannot_be_downloaded_is_not_edited(cx: &mut TestAppContext) {
        let f = in_onedrive();
        let video = f.put_video("Deadlock/a.mp4", HOUR);
        f.pc.set_presence(&video, Presence::OnlineOnly);
        f.pc.refuse(&video);
        f.start(cx);

        hover(0, cx);
        click(edit_id(0), cx);

        until("said so", cx, |cx| {
            is_shown(NOTICE, cx) && shown(NOTICE, cx).contains("could not")
        });
        assert!(!is_shown(crate::editor::EDITOR, cx));
    }

    // Editing a screenshot (#72).

    #[gpui_kit::test]
    fn edit_on_a_screenshot_s_card_opens_it_in_the_picture_editor(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_screenshot("Deadlock/a.png", HOUR);
        f.start(cx);
        hover(0, cx);
        assert!(!is_disabled(edit_id(0), cx));

        click(edit_id(0), cx);

        until("opened the picture editor", cx, |cx| {
            is_shown(crate::editor::picture::EDITOR, cx)
        });
        assert_eq!(shown(crate::editor::picture::TITLE, cx), "Edit a");
        // Not the video editor, nor the viewer.
        assert!(!is_shown(crate::editor::EDITOR, cx));
        assert!(!is_shown(viewer::VIEWER, cx));
    }

    #[gpui_kit::test]
    fn edit_in_a_screenshot_s_menu_opens_it_too(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_screenshot("Deadlock/a.png", HOUR);
        f.start(cx);

        act(cx, |window, cx| window.right_click(card_id(0), cx));
        let entry = act(cx, |window, _| {
            let entry = window.find_by_label(MENU_EDIT);
            (entry.disabled() != Some(true)).then(|| entry.bounds().center())
        });
        let entry = entry.expect("Edit is on in a screenshot's menu");
        act(cx, |window, cx| {
            window.pointer_down(entry, MouseButton::Left, cx);
            window.pointer_up(entry, MouseButton::Left, cx);
        });

        until("opened the picture editor", cx, |cx| {
            is_shown(crate::editor::picture::EDITOR, cx)
        });
    }

    #[gpui_kit::test]
    fn edit_in_the_picture_viewer_opens_the_picture_it_shows(cx: &mut TestAppContext) {
        let f = Fixture::new();
        f.put_screenshot("Deadlock/a.png", HOUR);
        f.start(cx);
        click(card_id(0), cx);
        assert!(is_shown(viewer::VIEWER, cx));

        click(viewer::EDIT, cx);

        until("opened the picture editor", cx, |cx| {
            is_shown(crate::editor::picture::EDITOR, cx)
        });
        assert_eq!(shown(crate::editor::picture::TITLE, cx), "Edit a");

        // Back is the viewer again, with the keyboard.
        click(crate::editor::picture::BACK, cx);
        assert!(!is_shown(crate::editor::picture::EDITOR, cx));
        assert!(is_shown(viewer::VIEWER, cx));
        press("escape", cx);
        assert!(!is_shown(viewer::VIEWER, cx));
    }

    #[gpui_kit::test]
    fn an_online_only_screenshot_is_downloaded_before_it_is_edited(cx: &mut TestAppContext) {
        let f = in_onedrive();
        let picture = f.put_screenshot("Deadlock/a.png", HOUR);
        f.pc.set_presence(&picture, Presence::OnlineOnly);
        f.start(cx);

        hover(0, cx);
        click(edit_id(0), cx);

        until("opened the picture editor", cx, |cx| {
            is_shown(crate::editor::picture::EDITOR, cx)
        });
        assert_eq!(f.pc.downloaded(), [picture]);
        assert!(!is_shown(viewer::VIEWER, cx));
    }
}
