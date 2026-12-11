//! Dragging a video out of the window into another app, from a card of
//! the library and from the share panel's handle.
//!
//! - What is handed over is the core's rule (`recorder_core::share::drag`):
//!   the video's own file when it plays anywhere, else a copy. A copy
//!   that is not there yet is made first, with its progress on the card
//!   or the handle, and the next drag hands it over.
//! - GPUI cannot drag a file out of its window, so the drag itself is the
//!   system's ([`SystemDrag`], `recorder_core::platform::drag_file_out`).
//!   It is started outside any update of the app: on Windows it runs its
//!   own loop of window messages until the mouse button is let go, and
//!   GPUI must be free to handle them.
//! - [`Press`] tells a drag from a click, and [`follow_mouse`] hears the
//!   mouse wherever it goes, which an element's own listener does not.
//! - [`Drags`] holds the copies being made for cards. The panel makes its
//!   own with the job Copy uses.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DispatchPhase, ElementId, Entity, Global, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas,
};
use recorder_core::share::drag::{self as rules, Picture};
use recorder_core::share::{CopySize, Cut};
use recorder_media::Codec;

use super::copy::{self, Job, Made, Order};
use super::{Open, Said, ShareView, read_source, remembered};

/// The share panel's handle: what is dragged to drag the copy out.
pub const HANDLE: &str = "share-drag";
/// What the handle says.
pub const HANDLE_TEXT: &str = "share-drag-text";
pub const DRAG_INTO_AN_APP: &str = "Drag into an app";
/// Said in the panel when the copy a drag asked for is there.
pub const READY: &str = "Ready to drag";

/// How far along the copy for the card at `place` is, as `42%`. Shown
/// only while one is being made.
pub fn progress_id(place: usize) -> ElementId {
    ("library-drag-progress", place).into()
}

/// How often a copy being made is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// The system's drag of one file: it returns when the user has let go,
/// with whether another app took the file. The default is the real one;
/// a test build has none unless the test gives one.
#[derive(Clone)]
pub struct SystemDrag(pub Rc<HandOver>);

pub type HandOver = dyn Fn(&Path) -> io::Result<bool>;

impl Global for SystemDrag {}

impl Default for SystemDrag {
    fn default() -> Self {
        if cfg!(test) {
            return Self(Rc::new(|_| Err(io::Error::other("a test has no drag"))));
        }
        Self(Rc::new(recorder_core::platform::drag_file_out))
    }
}

/// Hands `file` to the system's drag, on a later turn of the event loop.
/// `failed` is told why when the system could not drag it.
pub(crate) fn hand_over(
    file: PathBuf,
    failed: impl FnOnce(String, &mut App) + 'static,
    cx: &mut App,
) {
    let drag = cx.default_global::<SystemDrag>().clone();
    cx.spawn(async move |cx| {
        // Not inside an update: see the module's doc comment.
        match (drag.0)(&file) {
            Ok(true) => log::info!("a file was dragged into another app"),
            Ok(false) => {}
            Err(e) => {
                log::warn!("a file could not be dragged out: {e}");
                cx.update(|cx| failed(e.to_string(), cx));
            }
        }
    })
    .detach();
}

/// A press of the mouse that may become a drag out of the window.
pub struct Press<T> {
    /// What was pressed, and where.
    held: Option<(T, Point<Pixels>)>,
    dragged: bool,
}

impl<T> Default for Press<T> {
    fn default() -> Self {
        Self {
            held: None,
            dragged: false,
        }
    }
}

impl<T> Press<T> {
    /// The mouse went down on `what`.
    pub fn down(&mut self, what: T, at: Point<Pixels>) {
        self.held = Some((what, at));
        self.dragged = false;
    }

    /// The mouse moved. Answers what is dragged, once, when the press has
    /// moved far enough to be a drag.
    pub fn moved(&mut self, event: &MouseMoveEvent) -> Option<T> {
        // The system's drag takes the button's release for itself, so a
        // move with no button down is how a press is known to be over.
        if event.pressed_button != Some(MouseButton::Left) {
            self.held = None;
            return None;
        }
        let (_, from) = self.held.as_ref()?;
        let across = f32::from(event.position.x - from.x);
        let down = f32::from(event.position.y - from.y);
        if !rules::is_drag(across, down) {
            return None;
        }
        self.dragged = true;
        self.held.take().map(|(what, _)| what)
    }

    /// The mouse button was let go.
    pub fn up(&mut self) {
        self.held = None;
    }

    /// Whether the click that ends the press belongs to a drag, and so is
    /// no click. Asked once for each click.
    pub fn was_drag(&mut self) -> bool {
        std::mem::take(&mut self.dragged)
    }
}

/// An element that tells `view` of every move and release of the mouse
/// while it is drawn, also outside the element pressed and outside the
/// view. It takes no room and no clicks; its parent must be positioned.
pub fn follow_mouse<V: 'static>(
    view: Entity<V>,
    moved: fn(&mut V, &MouseMoveEvent, &mut Context<V>),
    up: fn(&mut V, &mut Context<V>),
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let mover = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    mover.update(cx, |view, cx| moved(view, event, cx));
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    view.update(cx, up);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// What decides whether `video` plays wherever it is dropped.
fn picture_of(video: &Path) -> Result<Picture, String> {
    let media = recorder_media::open(video).map_err(|e| e.to_string())?;
    let picture = media.facts().picture.as_ref().ok_or("it has no picture")?;
    Ok(Picture {
        h264: picture.codec == Codec::H264,
        hdr: picture.hdr,
    })
}

/// The copies being made for cards that were dragged, and what went
/// wrong with the last drag. The library page watches it.
#[derive(Default)]
pub struct Drags {
    making: HashMap<PathBuf, Job>,
    failed: Option<String>,
    looking: bool,
}

struct DragsGlobal(Entity<Drags>);

impl Global for DragsGlobal {}

/// The app's one [`Drags`].
pub fn drags(cx: &mut App) -> Entity<Drags> {
    if let Some(global) = cx.try_global::<DragsGlobal>() {
        return global.0.clone();
    }
    let drags = cx.new(|_| Drags::default());
    cx.set_global(DragsGlobal(drags.clone()));
    drags
}

/// How far along the copy being made of `video` is, in percent. `None`
/// when none is being made.
pub fn progress(video: &Path, cx: &App) -> Option<u32> {
    let drags = &cx.try_global::<DragsGlobal>()?.0;
    drags.read(cx).making.get(video).map(Job::progress)
}

impl Drags {
    /// Why the last drag failed, once.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failed.take()
    }

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.failed = Some(format!("Couldn't drag this file: {why}"));
        cx.notify();
    }

    /// Looks at the copies being made until none is left. Their threads
    /// never wake the window; the window looks.
    fn look(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.looking, true) {
            return;
        }
        cx.spawn(async move |drags, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let going = drags.update(cx, |drags, cx| {
                    let mut failed = None;
                    drags.making.retain(|_, job| match job.take_result() {
                        None => true,
                        Some(Ok(_)) => false,
                        Some(Err(e)) => {
                            log::warn!("a copy for a drag could not be made: {e}");
                            failed = Some(e);
                            false
                        }
                    });
                    if let Some(why) = failed {
                        drags.failed = Some(format!("Couldn't make a copy to drag: {why}"));
                    }
                    drags.looking = !drags.making.is_empty();
                    cx.notify();
                    drags.looking
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

/// A card of the library was dragged: hands `file` over, or first makes
/// the copy that the next drag hands over. A picture goes as it is.
pub fn drag_card(file: PathBuf, video: bool, recordings_folder: PathBuf, cx: &mut App) {
    let drags = drags(cx);
    let failed = {
        let drags = drags.clone();
        move |why: String, cx: &mut App| drags.update(cx, |drags, cx| drags.fail(why, cx))
    };
    if !video {
        return hand_over(file, failed, cx);
    }
    if drags.read(cx).making.contains_key(&file) {
        return;
    }
    cx.spawn(async move |cx| {
        let read = {
            let file = file.clone();
            cx.background_spawn(async move { Ok((read_source(&file)?, picture_of(&file)?)) })
                .await
        };
        cx.update(|cx| {
            let (source, picture) = match read {
                Ok(read) => read,
                Err(why) => return failed(why, cx),
            };
            let dragged = rules::dragged(
                &recordings_folder,
                &file,
                &source,
                picture,
                Cut::whole(source.length),
                CopySize::Original,
                None,
            );
            if let Some(ready) = dragged.ready(&file) {
                return hand_over(ready, failed, cx);
            }
            let Some(to) = dragged.copy else {
                return;
            };
            drags.update(cx, |drags, cx| {
                if drags.making.contains_key(&file) {
                    return;
                }
                let order = Order {
                    video: file.clone(),
                    source,
                    plan: dragged.plan,
                    limit: None,
                    to,
                };
                drags.making.insert(file, Job::start(order));
                drags.look(cx);
                cx.notify();
            });
        });
    })
    .detach();
}

/// The ring a card shows over its thumbnail while its copy is made.
pub fn card_progress(place: usize, percent: u32, cx: &App) -> impl IntoElement + use<> {
    h_flex()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .gap_2()
        .bg(gpui_kit::black().opacity(0.6))
        .child(
            ProgressCircle::new(("library-drag-ring", place))
                .large()
                .color(cx.theme().primary)
                .value(percent as f32)
                .accessibility_label("Making a copy to drag"),
        )
        .child(
            Label::new(format!("{percent}%"))
                .id(progress_id(place))
                .text_sm()
                .text_color(gpui_kit::white()),
        )
}

/// What became of a copy the panel made: `true` when it was made for a
/// drag, which is then told it is ready and not put on the clipboard.
pub(super) fn made_for_a_drag(open: Option<&mut Open>, result: &Result<Made, String>) -> bool {
    let for_drag = open.is_some_and(|open| std::mem::take(&mut open.for_drag));
    for_drag && matches!(result, Ok(Made::Copy(_)))
}

impl ShareView {
    /// The handle in the Copy tile: dragging it drags the copy out.
    pub(super) fn drag_handle(&self, open: &Open, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let making = open.job.as_ref().filter(|_| open.for_drag);
        let text = match making {
            Some(job) => format!("Making a copy ({}%)", job.progress()),
            None => DRAG_INTO_AN_APP.to_string(),
        };
        let sign = match making {
            Some(job) => ProgressCircle::new("share-drag-ring")
                .value(job.progress() as f32)
                .into_any_element(),
            None => Icon::new(IconName::GripVertical).small().into_any_element(),
        };
        h_flex()
            .id(HANDLE)
            .test_support()
            .relative()
            .gap_2()
            .p_2()
            .items_center()
            .rounded_md()
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.drag_out.down((), event.position);
                }),
            )
            .child(sign)
            .child(Label::new(text).id(HANDLE_TEXT).text_sm())
            .child(follow_mouse(
                cx.entity(),
                |this, event, cx| {
                    if this.drag_out.moved(event).is_some() {
                        this.drag_the_copy_out(cx);
                    }
                },
                |this, _| this.drag_out.up(),
            ))
    }

    /// The handle was dragged: hands over the copy Copy would make, or
    /// makes it first. A video that would not play where it is dropped is
    /// re-encoded even where Copy would not.
    fn drag_the_copy_out(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let (Some(source), None) = (open.source, &open.job) else {
            return;
        };
        let (video, cut) = (open.video.clone(), open.cut);
        let picture = match picture_of(&video) {
            Ok(picture) => picture,
            Err(why) => return self.say(Said::Failed(could_not_drag(&why)), cx),
        };
        let size = remembered(cx).size;
        let limit = copy::limit(size, cx);
        let folder = self
            .settings
            .read(cx)
            .recordings_folder()
            .or_else(|| video.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let dragged = rules::dragged(&folder, &video, &source, picture, cut, size, limit);
        if let Some(ready) = dragged.ready(&video) {
            let view = cx.weak_entity();
            let failed = move |why: String, cx: &mut App| {
                let _ = view.update(cx, |view, cx| {
                    view.say(Said::Failed(could_not_drag(&why)), cx);
                });
            };
            return hand_over(ready, failed, cx);
        }
        let (Some(to), Some(open)) = (dragged.copy, &mut self.open) else {
            return;
        };
        open.said = None;
        open.for_drag = true;
        open.job = Some(Job::start(Order {
            video,
            source,
            plan: dragged.plan,
            limit,
            to,
        }));
        self.follow_the_job(cx);
        cx.notify();
    }
}

fn could_not_drag(why: &str) -> String {
    format!("The file could not be dragged: {why}")
}
