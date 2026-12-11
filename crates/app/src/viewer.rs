//! The picture viewer: one screenshot over the whole window, the way the
//! player shows a video.
//!
//! The window holds one [`PictureView`] and draws it above its pages. It
//! shows nothing until a picture is asked for with [`show`], and nothing
//! again once it is closed.
//!
//! - The library's thumbnail of the picture is shown at once, and the
//!   picture itself takes its place when it has been read: a large
//!   screenshot takes a moment to decode.
//! - Copy puts the picture on the clipboard both as a picture and as its
//!   file. On Windows that is `recorder_core::platform::copy_picture`,
//!   because GPUI's clipboard carries no file there; elsewhere GPUI's
//!   clipboard takes both.
//! - What is asked about the item (the one before or after, keep, show in
//!   folder, recycle) leaves as a [`PlayerEvent`], as it does from the
//!   player; the window hands it to the library page. The keys are the
//!   core's (`recorder_core::pictures::viewer_key_request`).
//!
//! There is no zoom.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Selectable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AppContext, ClickEvent, ClipboardEntry, ClipboardItem, Context, Entity, EventEmitter,
    ExternalPaths, FocusHandle, Global, Image, ImageFormat, KeyDownEvent, ObjectFit, RenderImage,
    Subscription, Window, div, img, px,
};
use recorder_core::library::size_text;
use recorder_core::pictures::{ViewerRequest, viewer_key_request};
use recorder_core::platform;

use crate::player::{ItemRequest, PlayerEvent, made_text};

/// Element ids of what the viewer shows.
pub const VIEWER: &str = "viewer";
/// The dimmed library around the viewer. A click on it closes the viewer.
pub const AROUND: &str = "viewer-around";
pub const BACK: &str = "viewer-back";
pub const TITLE: &str = "viewer-title";
/// When the picture was made, its size as a file, and its size in pixels.
pub const DETAILS: &str = "viewer-details";
/// The star. Its name says what a press does: `Keep` or `Stop keeping`.
pub const KEEP: &str = "viewer-keep";
pub const COPY: &str = "viewer-copy";
pub const SHOW_IN_FOLDER: &str = "viewer-show-in-folder";
pub const RECYCLE: &str = "viewer-recycle";
/// Opens the picture in the picture editor (#72).
pub const EDIT: &str = "viewer-edit";
pub const PREVIOUS: &str = "viewer-previous";
pub const NEXT: &str = "viewer-next";
/// The library's thumbnail, on show until the picture itself is read.
pub const THUMBNAIL: &str = "viewer-thumbnail";
/// The picture itself.
pub const PICTURE: &str = "viewer-picture";
/// What the viewer says for a moment: that the picture was copied, or why
/// it was not.
pub const SAID: &str = "viewer-said";
/// Why the picture cannot be shown.
pub const ERROR: &str = "viewer-error";

/// The dimmed edge of the window left around the viewer, in pixels.
const EDGE: f32 = 28.;
/// How long the viewer says something for.
const SAID_FOR: Duration = Duration::from_secs(4);

/// A picture to show and what the viewer says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub path: PathBuf,
    pub title: String,
    /// When it was made.
    pub made: SystemTime,
    /// The file's size in bytes.
    pub size: u64,
    /// Whether the item is marked kept: the star's state.
    pub kept: bool,
    /// The library's cached thumbnail of it, shown first. The file need
    /// not be there.
    pub thumbnail: Option<PathBuf>,
}

/// What another part of the app asked of the viewer. It waits here until
/// a window's viewer exists to take it.
#[derive(Default)]
pub struct Asked(Vec<Ask>);

enum Ask {
    Show(Picture),
    Close,
    /// The item of this file was marked kept, or the mark was taken off.
    Kept(PathBuf, bool),
}

struct AskedGlobal(Entity<Asked>);

impl Global for AskedGlobal {}

fn asked(cx: &mut App) -> Entity<Asked> {
    if let Some(global) = cx.try_global::<AskedGlobal>() {
        return global.0.clone();
    }
    let asked = cx.new(|_| Asked::default());
    cx.set_global(AskedGlobal(asked.clone()));
    asked
}

fn ask(ask: Ask, cx: &mut App) {
    asked(cx).update(cx, |asked, cx| {
        asked.0.push(ask);
        cx.notify();
    });
}

/// Shows `picture` in the viewer, now or when the window next opens.
pub fn show(picture: Picture, cx: &mut App) {
    ask(Ask::Show(picture), cx);
}

/// Closes the viewer, if a picture is open in it.
pub fn close(cx: &mut App) {
    ask(Ask::Close, cx);
}

/// Tells the viewer that the item of `file` is now kept, or no longer:
/// its star follows if that is the picture it shows.
pub fn set_kept(file: &Path, kept: bool, cx: &mut App) {
    ask(Ask::Kept(file.to_path_buf(), kept), cx);
}

pub struct PictureView {
    focus: FocusHandle,
    open: Option<Open>,
    /// The viewer was just opened and has not taken the keyboard yet.
    wants_focus: bool,
    /// Counts the pictures opened, so that what was read or said for an
    /// earlier one is not taken for this one's.
    opened: u64,
    _subscriptions: [Subscription; 2],
}

/// The picture in the viewer.
struct Open {
    picture: Picture,
    /// The library's thumbnail, until `full` is there.
    small: Option<Arc<RenderImage>>,
    full: Option<Arc<RenderImage>>,
    /// Why the picture itself could not be read.
    error: Option<String>,
    said: Option<String>,
    /// Counts what was said, so that only the last one's timer clears it.
    says: u64,
}

impl Open {
    /// Gives back the pictures GPUI holds.
    fn give_back(self, cx: &mut App) {
        for picture in [self.small, self.full].into_iter().flatten() {
            cx.drop_image(picture, None);
        }
    }

    /// The line under the title.
    fn details(&self) -> String {
        let mut details = vec![made_text(self.picture.made), size_text(self.picture.size)];
        if let Some(full) = &self.full {
            let size = full.size(0);
            details.push(format!("{}×{}", size.width.0, size.height.0));
        }
        details.join(" · ")
    }
}

impl EventEmitter<PlayerEvent> for PictureView {}

impl PictureView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let asked = asked(cx);
        let subscriptions = [
            cx.observe(&asked, |this, asked, cx| this.take_asked(&asked, cx)),
            cx.on_release(|this, cx| {
                if let Some(open) = this.open.take() {
                    open.give_back(cx);
                }
            }),
        ];
        let mut view = Self {
            focus: cx.focus_handle(),
            open: None,
            wants_focus: false,
            opened: 0,
            _subscriptions: subscriptions,
        };
        view.take_asked(&asked, cx);
        view
    }

    /// The file of the picture in the viewer, if one is open.
    pub fn showing(&self) -> Option<&Path> {
        self.open.as_ref().map(|open| open.picture.path.as_path())
    }

    fn take_asked(&mut self, asked: &Entity<Asked>, cx: &mut Context<Self>) {
        for ask in asked.update(cx, |asked, _| std::mem::take(&mut asked.0)) {
            match ask {
                Ask::Show(picture) => self.open(picture, cx),
                Ask::Close => self.shut(cx),
                Ask::Kept(file, kept) => {
                    if let Some(open) = &mut self.open
                        && open.picture.path == file
                    {
                        open.picture.kept = kept;
                        cx.notify();
                    }
                }
            }
        }
    }

    /// Shows `picture` in place of the current one: its thumbnail now, and
    /// the picture itself once it is read.
    fn open(&mut self, picture: Picture, cx: &mut Context<Self>) {
        self.shut(cx);
        self.opened += 1;
        let opened = self.opened;
        // A thumbnail is a few kilobytes: read here, so that the first
        // draw already has it.
        let small = picture
            .thumbnail
            .as_ref()
            .and_then(|file| image::open(file).ok())
            .map(render_image);
        let file = picture.path.clone();
        let reading = cx.background_spawn(async move {
            image::open(&file)
                .map(render_image)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                let Some(open) = this.open.as_mut().filter(|_| this.opened == opened) else {
                    // Closed or replaced meanwhile: nobody draws it.
                    return;
                };
                match read {
                    Ok(full) => {
                        open.full = Some(full);
                        if let Some(small) = open.small.take() {
                            cx.drop_image(small, None);
                        }
                    }
                    Err(e) => {
                        log::warn!("could not show {}: {e}", open.picture.path.display());
                        open.error = Some(format!("This picture can't be shown: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        self.open = Some(Open {
            picture,
            small,
            full: None,
            error: None,
            said: None,
            says: 0,
        });
        self.wants_focus = true;
        cx.notify();
    }

    /// What was over the viewer was left: the viewer has the keyboard
    /// again (#72).
    pub fn uncovered(&mut self, cx: &mut Context<Self>) {
        if self.open.is_some() {
            self.wants_focus = true;
            cx.notify();
        }
    }

    /// Takes the picture away, if one is open, and gives back what it held.
    fn shut(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.open.take() {
            open.give_back(cx);
            cx.notify();
        }
    }

    /// Closes the viewer: the library is shown again, and has the
    /// keyboard.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shut(cx);
        window.blur(cx);
    }

    /// Carries out what a key or a button asked for.
    pub fn ask(&mut self, request: ViewerRequest, window: &mut Window, cx: &mut Context<Self>) {
        let about_the_item = match request {
            ViewerRequest::Previous => ItemRequest::Previous,
            ViewerRequest::Next => ItemRequest::Next,
            ViewerRequest::KeepOrNot => ItemRequest::KeepOrNot,
            ViewerRequest::ShowInFolder => ItemRequest::ShowInFolder,
            ViewerRequest::Recycle => ItemRequest::Recycle,
            ViewerRequest::Copy => return self.copy(cx),
            ViewerRequest::Leave => return self.close(window, cx),
        };
        if let Some(path) = self.showing() {
            let path = path.to_path_buf();
            cx.emit(PlayerEvent {
                request: about_the_item,
                path,
            });
        }
    }

    /// Says `what` over the picture for a moment.
    fn say(&mut self, what: String, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        open.said = Some(what);
        open.says += 1;
        let (says, opened) = (open.says, self.opened);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAID_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(open) = this.open.as_mut().filter(|_| this.opened == opened)
                    && open.says == says
                {
                    open.said = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Puts the picture and its file on the clipboard.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.showing().map(Path::to_path_buf) else {
            return;
        };
        let opened = self.opened;
        let copying = cx.background_spawn({
            let file = file.clone();
            async move { copy(&file) }
        });
        cx.spawn(async move |this, cx| {
            let copied = copying.await;
            let _ = this.update(cx, |this, cx| {
                let said = match copied {
                    Ok(Copied::Done) => "Copied".to_string(),
                    Ok(Copied::ForTheWindow(png)) => {
                        // The picture first: an app that takes either
                        // pastes the picture.
                        cx.write_to_clipboard(ClipboardItem {
                            entries: vec![
                                ClipboardEntry::Image(Image::from_bytes(ImageFormat::Png, png)),
                                ClipboardEntry::ExternalPaths(ExternalPaths(vec![file].into())),
                            ],
                        });
                        "Copied".to_string()
                    }
                    Err(e) => {
                        log::warn!("could not copy {}: {e}", file.display());
                        format!("Couldn't copy the picture: {e}")
                    }
                };
                if this.opened == opened {
                    this.say(said, cx);
                }
            });
        })
        .detach();
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        if let Some(request) = viewer_key_request(&event.keystroke.key, modifiers.control) {
            // Before the control that has the keyboard sees the key.
            cx.stop_propagation();
            self.ask(request, window, cx);
        }
    }
}

/// What became of a copy.
enum Copied {
    /// The picture and its file are on the clipboard.
    Done,
    /// This system's clipboard is the window's to write: the picture as a
    /// PNG file's bytes.
    ForTheWindow(Vec<u8>),
}

/// Reads the picture in `file` and puts it on the clipboard with its file,
/// where the system's clipboard is reached from here.
fn copy(file: &Path) -> Result<Copied, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let picture = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let is_png = image::guess_format(&bytes).is_ok_and(|format| format == image::ImageFormat::Png);
    let png = if is_png {
        bytes
    } else {
        let mut png = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut png, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        png.into_inner()
    };
    let mut pixels = picture.into_rgba8();
    let (width, height) = pixels.dimensions();
    // Windows wants blue first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    if cfg!(test) {
        // A test never writes the PC's clipboard: it reads what was copied
        // from the test window's.
        return Ok(Copied::ForTheWindow(png));
    }
    match platform::copy_picture(file, width, height, &pixels, &png) {
        Ok(()) => Ok(Copied::Done),
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => Ok(Copied::ForTheWindow(png)),
        Err(e) => Err(e.to_string()),
    }
}

/// Wraps a picture for GPUI, which draws BGRA bytes held in the `image`
/// crate's RGBA type.
fn render_image(picture: image::DynamicImage) -> Arc<RenderImage> {
    let mut picture = picture.into_rgba8();
    for pixel in picture.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(picture)]))
}

impl Render for PictureView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(open) = &self.open else {
            return div().into_any_element();
        };
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        let muted = cx.theme().muted_foreground;
        let ask = |request: ViewerRequest| {
            cx.listener(move |this, _: &ClickEvent, window, cx| this.ask(request, window, cx))
        };
        let (star, star_name) = if open.picture.kept {
            (IconName::StarOff, "Stop keeping")
        } else {
            (IconName::Star, "Keep")
        };
        let top_bar = h_flex()
            .gap_3()
            .p_2()
            .items_center()
            .child(
                Button::new(BACK)
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .label("Back")
                    .on_click(ask(ViewerRequest::Leave)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(open.picture.title.clone()).id(TITLE))
                    .child(
                        Label::new(open.details())
                            .id(DETAILS)
                            .text_sm()
                            .text_color(muted),
                    ),
            )
            .child(
                Button::new(COPY)
                    .ghost()
                    .icon(IconName::Copy)
                    .label("Copy")
                    .on_click(ask(ViewerRequest::Copy)),
            )
            // The picture editor (#72).
            .child(
                Button::new(EDIT)
                    .ghost()
                    .icon(IconName::Scissors)
                    .label("Edit")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(path) = this.showing() {
                            let path = path.to_path_buf();
                            cx.emit(PlayerEvent {
                                request: ItemRequest::Edit,
                                path,
                            });
                        }
                    })),
            )
            .child(
                Button::new(KEEP)
                    .ghost()
                    .icon(star)
                    .selected(open.picture.kept)
                    .tooltip(star_name)
                    .accessibility_label(star_name)
                    .on_click(ask(ViewerRequest::KeepOrNot)),
            )
            .child(
                Button::new(SHOW_IN_FOLDER)
                    .ghost()
                    .icon(IconName::FolderOpen)
                    .label("Show in folder")
                    .on_click(ask(ViewerRequest::ShowInFolder)),
            )
            .child(
                Button::new(RECYCLE)
                    .ghost()
                    .icon(IconName::Trash)
                    .tooltip("Move to Recycle Bin")
                    .accessibility_label("Move to Recycle Bin")
                    .on_click(ask(ViewerRequest::Recycle)),
            );

        let shown = match (&open.full, &open.small) {
            (Some(full), _) => Some((PICTURE, full.clone())),
            (None, Some(small)) => Some((THUMBNAIL, small.clone())),
            (None, None) => None,
        };
        let picture = shown.map(|(id, picture)| {
            img(picture)
                .id(id)
                .size_full()
                .object_fit(ObjectFit::Contain)
                // Lets a test see which picture is on show.
                .test_support()
        });
        let over_the_picture = |id: &'static str, text: String| {
            div()
                .absolute()
                .top_2()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px_2()
                        .rounded_md()
                        .bg(gpui_kit::black().opacity(0.6))
                        .child(Label::new(text).id(id).text_sm()),
                )
        };
        let said = open.said.clone().map(|said| over_the_picture(SAID, said));
        let error = open
            .error
            .clone()
            .filter(|_| open.said.is_none())
            .map(|error| over_the_picture(ERROR, error));
        let beside = |id: &'static str, icon: IconName, name: &'static str, request| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(
                    Button::new(id)
                        .ghost()
                        .icon(icon)
                        .tooltip(name)
                        .accessibility_label(name)
                        .on_click(ask(request)),
                )
        };
        let screen = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(gpui_kit::black())
            .children(picture)
            .children(said)
            .children(error)
            .child(
                beside(
                    PREVIOUS,
                    IconName::ChevronLeft,
                    "Previous",
                    ViewerRequest::Previous,
                )
                .left_2(),
            )
            .child(beside(NEXT, IconName::ChevronRight, "Next", ViewerRequest::Next).right_2());

        div()
            .id(VIEWER)
            .test_support()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key_pressed))
            .absolute()
            .inset_0()
            .child(
                div()
                    .id(AROUND)
                    .test_support()
                    .absolute()
                    .inset_0()
                    .bg(gpui_kit::black().opacity(0.8))
                    // Nothing under the viewer is hovered, clicked or
                    // scrolled.
                    .occlude()
                    .on_click(ask(ViewerRequest::Leave)),
            )
            .child(
                v_flex()
                    .absolute()
                    .top(px(EDGE))
                    .bottom(px(EDGE))
                    .left(px(EDGE))
                    .right(px(EDGE))
                    .overflow_hidden()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .occlude()
                    .child(top_bar)
                    .child(screen),
            )
            .into_any_element()
    }
}
