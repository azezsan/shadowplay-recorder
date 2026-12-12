//! The picture editor (#72): one screenshot over the whole window, with
//! the tools that suit a picture: Crop, Text, Draw, Shapes, Blur and
//! Colours.
//!
//! The window holds one [`PictureEditor`] and draws it above the picture
//! viewer and the video editor. It shows nothing until a picture is asked
//! for with [`open`], from a screenshot's card or the viewer, and nothing
//! again once it is left.
//!
//! - The edit, its history and what each key asks for are the core's
//!   (`recorder_core::edit::picture`, `History`). Text, blur and colours
//!   are the same data as a video's.
//! - The preview and the saved picture are both drawn by the renderer's
//!   [`PictureCanvas`], through the draw that dresses a video's frame, so
//!   what is seen is what is saved. A draw runs off the main thread; the
//!   preview shows the last one drawn.
//! - Save writes a new picture beside the original, never over it
//!   (`save`).
//! - `tools` is each tool's panel beside the picture and what a drag over
//!   the picture does with it.

mod save;
#[cfg(test)]
mod tests;
mod tools;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, Global, KeyDownEvent, ObjectFit,
    Pixels, RenderImage, Subscription, Window, canvas, div, img,
};
use recorder_core::edit::History;
use recorder_core::edit::picture::{PictureEdit, PictureRequest, picture_key_request};
use recorder_media::Picture;
use recorder_render::{PictureCanvas, Size};

use crate::library::LibraryFiles;

/// Element ids of what the picture editor shows.
pub const EDITOR: &str = "picture-editor";
pub const BACK: &str = "picture-editor-back";
pub const TITLE: &str = "picture-editor-title";
pub const UNDO: &str = "picture-editor-undo";
pub const REDO: &str = "picture-editor-redo";
pub const SAVE: &str = "picture-editor-save";
/// What became of the last save: the new file's name, or why there is
/// none.
pub const SAID: &str = "picture-editor-said";
/// The area the picture is drawn in.
pub const PREVIEW: &str = "picture-editor-preview";
/// The picture as the edit makes it.
pub const PICTURE: &str = "picture-editor-picture";
pub const ERROR: &str = "picture-editor-error";

/// The largest the preview is drawn: what the window can show.
const PREVIEW_ROOM: Size = Size {
    width: 1920,
    height: 1080,
};

/// A picture another part of the app asked to be edited. It waits here
/// until a window's picture editor exists to take it.
#[derive(Default)]
pub struct Asked(Option<PathBuf>);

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

/// Opens the picture editor on `picture`, now or when the window next
/// opens. The file must be here: an online-only one is downloaded by
/// whoever asks.
pub fn open(picture: PathBuf, cx: &mut App) {
    asked(cx).update(cx, |asked, cx| {
        asked.0 = Some(picture);
        cx.notify();
    });
}

/// What the picture editor tells the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureEditorEvent {
    /// The editor was left: what was under it has the window again.
    Closed,
}

pub struct PictureEditor {
    focus: FocusHandle,
    files: LibraryFiles,
    open: Option<Open>,
    /// The editor was just opened and has not taken the keyboard yet.
    wants_focus: bool,
    /// Counts the pictures opened, so that work begun for an earlier one
    /// is told apart when it comes in.
    opened: u64,
    /// The renderer's canvas, shared by the draws made off the main
    /// thread one after another. `None` where no renderer can be made.
    canvas: Option<Arc<Mutex<PictureCanvas>>>,
    controls: tools::Controls,
    _subscriptions: [Subscription; 2],
}

/// The picture in the editor.
struct Open {
    path: PathBuf,
    title: String,
    /// The picture as it was read, once it has been.
    picture: Option<Arc<Picture>>,
    history: History<PictureEdit>,
    /// Why the picture cannot be edited, when it cannot.
    error: Option<String>,
    /// The picture as last drawn, and the edit it was drawn for.
    shown: Option<(Arc<RenderImage>, PictureEdit)>,
    /// Counts the draws asked for, so that only the last one is shown.
    draws: u64,
    /// Where the preview's area is in the window.
    place: Rc<Cell<Bounds<Pixels>>>,
    said: Option<Said>,
    saving: bool,
    tools: tools::Tools,
}

/// What became of the last save.
#[derive(Clone, Debug, PartialEq)]
enum Said {
    Saved(String),
    Failed(String),
}

impl EventEmitter<PictureEditorEvent> for PictureEditor {}

impl PictureEditor {
    pub fn new(files: LibraryFiles, cx: &mut Context<Self>) -> Self {
        let asked = asked(cx);
        let subscriptions = [
            cx.observe(&asked, |this, asked, cx| this.take_asked(&asked, cx)),
            cx.on_release(|this, cx| this.shut(cx)),
        ];
        let canvas = crate::renderer::shared()
            .map(|renderer| Arc::new(Mutex::new(PictureCanvas::new(&renderer))));
        let mut view = Self {
            focus: cx.focus_handle(),
            files,
            open: None,
            wants_focus: false,
            opened: 0,
            canvas,
            controls: tools::Controls::new(cx),
            _subscriptions: subscriptions,
        };
        #[cfg(test)]
        {
            let editor = cx.weak_entity();
            cx.set_global(ShownEditor(editor));
        }
        view.take_asked(&asked, cx);
        view
    }

    fn take_asked(&mut self, asked: &Entity<Asked>, cx: &mut Context<Self>) {
        if let Some(picture) = asked.update(cx, |asked, _| asked.0.take()) {
            self.open(picture, cx);
        }
    }

    /// Starts an edit of `path` in place of the current one. The picture
    /// is read off the main thread.
    fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.shut(cx);
        self.opened += 1;
        let opened = self.opened;
        let title = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let reading = cx.background_spawn({
            let path = path.clone();
            async move { read(&path) }
        });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                if this.opened != opened {
                    return;
                }
                let Some(open) = &mut this.open else {
                    return;
                };
                match read {
                    Ok(picture) => {
                        open.history = History::new(PictureEdit::of(
                            &open.path,
                            picture.width,
                            picture.height,
                        ));
                        open.picture = Some(Arc::new(picture));
                        if this.canvas.is_none() {
                            open.error = Some(
                                "Pictures can't be edited: no graphics card was found.".into(),
                            );
                        }
                    }
                    Err(e) => {
                        log::warn!("could not edit {}: {e}", open.path.display());
                        open.error = Some(format!("This picture can't be edited: {e}"));
                    }
                }
                this.redraw(cx);
            });
        })
        .detach();
        self.open = Some(Open {
            history: History::new(PictureEdit::of(&path, 0, 0)),
            path,
            title,
            picture: None,
            error: None,
            shown: None,
            draws: 0,
            place: Rc::default(),
            said: None,
            saving: false,
            tools: tools::Tools::default(),
        });
        self.wants_focus = true;
        cx.notify();
    }

    /// Lets go of the picture, if one is open, and of what GPUI holds of
    /// it.
    fn shut(&mut self, cx: &mut App) {
        if let Some(open) = self.open.take()
            && let Some((shown, _)) = open.shown
        {
            cx.drop_image(shown, None);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        self.shut(cx);
        cx.emit(PictureEditorEvent::Closed);
        cx.notify();
    }

    /// Carries out what a key or a click asked for.
    fn ask(&mut self, request: PictureRequest, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        match request {
            PictureRequest::Undo => self.change(|history| history.undo(), cx),
            PictureRequest::Redo => self.change(|history| history.redo(), cx),
            PictureRequest::Save => self.save(cx),
            PictureRequest::StepBack => self.step_back(window, cx),
            PictureRequest::Delete => self.delete_chosen(cx),
        }
    }

    /// Changes the edit through its history, and draws it again if it
    /// changed.
    fn change(
        &mut self,
        change: impl FnOnce(&mut History<PictureEdit>) -> bool,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open.picture.is_none() || open.error.is_some() {
            return;
        }
        if change(&mut open.history) {
            open.said = None;
            open.tools.edited(open.history.edit());
            self.redraw(cx);
        }
        cx.notify();
    }

    /// The edit as the preview draws it: while the crop is worked on, the
    /// whole picture, so that what is left out can be taken back in.
    fn edit_to_show(open: &Open) -> PictureEdit {
        let edit = open.history.edit().clone();
        if open.tools.is_cropping() {
            PictureEdit { crop: None, ..edit }
        } else {
            edit
        }
    }

    /// Draws the picture as the edit now makes it, off the main thread,
    /// and shows it when it is drawn, unless another draw was asked for
    /// meanwhile.
    fn redraw(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let (Some(picture), Some(canvas)) = (open.picture.clone(), self.canvas.clone()) else {
            return;
        };
        let edit = Self::edit_to_show(open);
        if open.shown.as_ref().is_some_and(|(_, shown)| *shown == edit) {
            return;
        }
        open.draws += 1;
        let (draws, opened) = (open.draws, self.opened);
        let drawing = cx.background_spawn({
            let edit = edit.clone();
            async move {
                let mut canvas = canvas.lock().unwrap_or_else(PoisonError::into_inner);
                canvas
                    .draw(&picture, &edit, PREVIEW_ROOM)
                    .map(render_image)
                    .map_err(|e| e.to_string())
            }
        });
        cx.spawn(async move |this, cx| {
            let drawn = drawing.await;
            let _ = this.update(cx, |this, cx| {
                let Some(open) = this.open.as_mut().filter(|_| this.opened == opened) else {
                    return;
                };
                if open.draws != draws {
                    return;
                }
                match drawn {
                    Ok(image) => {
                        if let Some((old, _)) = open.shown.replace((image, edit)) {
                            cx.drop_image(old, None);
                        }
                    }
                    Err(e) => {
                        log::warn!("could not draw {}: {e}", open.path.display());
                        open.error = Some(format!("This picture can't be drawn: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Escape: out of typing, then out of the tool. It never leaves.
    fn step_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_typing(window, cx) {
            window.focus(&self.focus, cx);
            return;
        }
        if let Some(open) = &mut self.open
            && open.tools.step_back()
        {
            self.redraw(cx);
        }
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // While words are typed only Escape is the editor's.
        if self.is_typing(window, cx) && keystroke.key != "escape" {
            return;
        }
        let modifiers = keystroke.modifiers;
        if modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let Some(request) =
            picture_key_request(keystroke.key.as_str(), modifiers.control, modifiers.shift)
        else {
            return;
        };
        cx.stop_propagation();
        self.ask(request, window, cx);
    }
}

/// Reads the picture in `path` as the renderer takes it.
fn read(path: &Path) -> Result<Picture, String> {
    let picture = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    let (width, height) = picture.dimensions();
    let mut bgra = picture.into_raw();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Picture {
        at: std::time::Duration::ZERO,
        starts: std::time::Duration::ZERO,
        width,
        height,
        bgra,
        hdr: None,
    })
}

/// Wraps a drawn frame for GPUI, which draws BGRA bytes held in the
/// `image` crate's RGBA type.
fn render_image(frame: Picture) -> Arc<RenderImage> {
    let picture = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra)
        .expect("a frame holds its own size");
    Arc::new(RenderImage::new([image::Frame::new(picture)]))
}

impl Render for PictureEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.open.is_none() {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        self.ready_controls(window, cx);
        let open = self.open.as_ref().expect("checked above");
        let editable = open.picture.is_some() && open.error.is_none();
        let ask = |request: PictureRequest| {
            cx.listener(move |this, _, window, cx| this.ask(request, window, cx))
        };

        let said = open.said.as_ref().map(|said| {
            let (text, colour) = match said {
                Said::Saved(text) => (text.clone(), cx.theme().success),
                Said::Failed(text) => (text.clone(), cx.theme().danger),
            };
            Label::new(text).id(SAID).text_sm().text_color(colour)
        });
        let top_bar = h_flex()
            .gap_2()
            .p_2()
            .items_center()
            .child(
                Button::new(BACK)
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .accessibility_label("Back")
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .child(
                Label::new(format!("Edit {}", open.title))
                    .id(TITLE)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .children(said)
            .child(
                Button::new(UNDO)
                    .ghost()
                    .label("Undo")
                    .disabled(!open.history.can_undo())
                    .on_click(ask(PictureRequest::Undo)),
            )
            .child(
                Button::new(REDO)
                    .ghost()
                    .label("Redo")
                    .disabled(!open.history.can_redo())
                    .on_click(ask(PictureRequest::Redo)),
            )
            .child(
                Button::new(SAVE)
                    .primary()
                    .label(if open.saving { "Saving…" } else { "Save" })
                    .disabled(!editable || open.saving || !open.history.edit().changes_anything())
                    .on_click(ask(PictureRequest::Save)),
            );

        let picture = open.shown.as_ref().map(|(image, _)| {
            img(image.clone())
                .id(PICTURE)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .test_support()
        });
        let error = open.error.clone().map(|error| {
            div()
                .p_4()
                .child(Label::new(error).id(ERROR).text_color(cx.theme().danger))
        });
        let place = open.place.clone();
        let preview = div()
            .id(PREVIEW)
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .rounded_md()
            .overflow_hidden()
            .bg(gpui_kit::black())
            .child(
                canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .children(picture)
            .children(error);
        let preview = self.tool_over_the_picture(preview, open, cx);
        let middle = h_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(preview)
            .children(self.tool_panel(open, cx));

        v_flex()
            .id(EDITOR)
            .test_support()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key_pressed))
            .absolute()
            .inset_0()
            // Nothing under the editor is hovered, clicked or scrolled.
            .occlude()
            .bg(cx.theme().background)
            .child(top_bar)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .px_4()
                    .pb_4()
                    .child(middle)
                    .child(self.tiles(editable, cx)),
            )
            .into_any_element()
    }
}

/// The picture editor of the window under test, for a test that must
/// read what its preview shows.
#[cfg(test)]
struct ShownEditor(gpui_kit::WeakEntity<PictureEditor>);

#[cfg(test)]
impl Global for ShownEditor {}

#[cfg(test)]
fn shown_editor(cx: &App) -> Option<Entity<PictureEditor>> {
    cx.try_global::<ShownEditor>()?.0.upgrade()
}
