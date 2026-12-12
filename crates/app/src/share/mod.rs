//! The share panel: one video over the whole window, with the part to
//! share cut out on a trim strip, and the places it can go.
//!
//! The window holds one [`ShareView`] and draws it above its pages and
//! the player. It shows nothing until a video is asked for with
//! [`open`], from a card of the library, the player or the tray's "Share
//! last" ([`open_last`]), and nothing again once it is closed.
//!
//! - The cut, the sizes and the plan for a copy are the core's
//!   (`recorder_core::share`). The panel shows what the plan says: the
//!   estimate beside the strip, and the note when only the end fits.
//! - `copy` makes the copy on a thread of its own and puts it on the
//!   clipboard.
//! - `drag` drags the copy out of the window into another app, from the
//!   handle in the Copy tile and from a card of the library.
//! - The places a video can go today are Copy, the phone (`phone`) and
//!   the sites. The tile for the temporary link comes with its own
//!   ticket, and is not drawn until then.
//! - `site` draws a tile for each site a video can be posted to, with the
//!   caption box and the main button. The post itself is `crate::posting`'s.

pub(crate) mod copy;
// #50: dragging the copy, or a card, out of the window into another app.
pub mod drag;
// Send to phone (#51).
pub mod phone;
#[cfg(test)]
mod tests;

// #58: the Temporary link tile.
pub mod link;

// The sites' tiles (#53).
pub(crate) mod site;
// Vertical 9:16 (#67).
pub mod vertical;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{
    ActiveTheme, Disableable, Selectable, Sizable, StyledExt, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ClickEvent, Context, DispatchPhase, ElementId, Entity, EventEmitter, FocusHandle,
    Global, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    Pixels, Point, RenderImage, Subscription, Window, canvas, div, img, px, relative,
};
use recorder_core::library::{scan, size_text};
use recorder_core::share::{
    self, COPIED_STAYS, CopySize, Cut, Picture, Plan, Remembered, STRIP_THUMBNAILS, Source,
    SourceSound, Work,
};
use recorder_media::Codec;

#[cfg(test)]
pub use copy::{Clipboard, Limits};
use copy::{Job, Made, Order};

use crate::player::Playback;
use crate::settings::SettingsStore;

/// Element ids of what the panel shows.
pub const PANEL: &str = "share";
/// The dimmed window around the panel. A click on it closes the panel.
pub const AROUND: &str = "share-around";
pub const CLOSE: &str = "share-close";
pub const TITLE: &str = "share-title";
/// The area the preview is drawn in: a click plays the cut or pauses it.
pub const PREVIEW: &str = "share-preview";
pub const PICTURE: &str = "share-picture";
/// The preview's state for a test: `Playing` or `Paused`, and where.
pub const PREVIEW_STATE: &str = "share-preview-state";
/// The trim strip.
pub const STRIP: &str = "share-strip";
pub const START_HANDLE: &str = "share-start";
pub const END_HANDLE: &str = "share-end";
/// The part between the handles, which a drag moves whole.
pub const MIDDLE: &str = "share-middle";
/// The cut in words: `0:05.0 to 0:17.3 (12.3 s)`.
pub const CUT: &str = "share-cut";
/// About how big the copy will be.
pub const ESTIMATE: &str = "share-estimate";
/// Said when the part is too long for the size.
pub const NOTE: &str = "share-note";
pub const TRIM_TO_FIT: &str = "share-trim-to-fit";
pub const WHERE_TO: &str = "share-where-to";
/// The Copy button. While a copy is being made a press of it cancels.
pub const COPY: &str = "share-copy";
/// What became of the last Copy: `Copied`, or why not.
pub const COPY_STATE: &str = "share-copy-state";
pub const ERROR: &str = "share-error";

/// The button that chooses `size` for Copy.
pub fn size_id(size: CopySize) -> ElementId {
    ElementId::Name(format!("share-size-{}", size.label()).into())
}

/// The strip's thumbnail at `place`, counted from the left.
pub fn thumbnail_id(place: usize) -> ElementId {
    ("share-thumbnail", place).into()
}

pub const COPIED: &str = "Copied";
/// Said when the copy is there and the clipboard would not take it.
pub const NOT_ON_CLIPBOARD: &str = "The clipboard did not take the copy.";
const NO_PICTURE: &str = "This file has no picture to share.";

/// How often the panel looks at a copy being made.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// The dimmed edge of the window left around the panel, in pixels.
const EDGE: f32 = 28.;
/// How wide a handle is drawn, and how near a press must be to take it.
const HANDLE: f32 = 8.;
const HANDLE_REACH: f32 = 10.;
/// How wide the strip's thumbnails are decoded.
const THUMBNAIL_WIDTH: u32 = 160;

/// A video another part of the app asked to be shared. It waits here
/// until a window's panel exists to take it.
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

/// Opens the share panel on `video`, now or when the window next opens.
pub fn open(video: PathBuf, cx: &mut App) {
    asked(cx).update(cx, |asked, cx| {
        asked.0 = Some(video);
        cx.notify();
    });
}

/// Opens the share panel on the newest video under `recordings_folder`:
/// the tray's "Share last". Copies made for sharing are passed over.
pub fn open_last(recordings_folder: PathBuf, cx: &mut App) {
    cx.spawn(async move |cx| {
        let newest = cx
            .background_spawn(async move {
                let files = scan(&recordings_folder).unwrap_or_default();
                files
                    .into_iter()
                    .filter(|file| !file.picture && file.group.as_deref() != Some(share::FOLDER))
                    .max_by_key(|file| file.modified)
            })
            .await;
        cx.update(|cx| match newest {
            Some(file) => open(file.path, cx),
            None => log::warn!("there is no video to share yet"),
        });
    })
    .detach();
}

#[derive(Default)]
struct Kept {
    remembered: Remembered,
    /// `None` keeps the choice for this run only.
    file: Option<PathBuf>,
}

impl Global for Kept {}

/// Keeps what the panel remembers in `file`, starting with what is there.
pub fn remember_in(file: PathBuf, cx: &mut App) {
    cx.set_global(Kept {
        remembered: Remembered::load(&file),
        file: Some(file),
    });
}

fn remembered(cx: &mut App) -> Remembered {
    cx.default_global::<Kept>().remembered
}

fn remember(remembered: Remembered, cx: &mut App) {
    let kept = cx.default_global::<Kept>();
    if kept.remembered == remembered {
        return;
    }
    kept.remembered = remembered;
    if let Some(file) = &kept.file
        && let Err(e) = remembered.save(file)
    {
        log::warn!("the size for a copy could not be remembered: {e}");
    }
}

/// What the panel tells the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareEvent {
    /// The panel closed: what was under it has the window again.
    Closed,
}

pub struct ShareView {
    focus: FocusHandle,
    settings: Entity<SettingsStore>,
    open: Option<Open>,
    /// The panel was just opened and has not taken the keyboard yet.
    wants_focus: bool,
    /// Counts the videos opened, so that work begun for an earlier one is
    /// told apart when it comes in.
    opened: u64,
    /// Where the strip was last drawn.
    strip: Bounds<Pixels>,
    drag: Option<Drag>,
    _subscriptions: [Subscription; 2],

    // #50: the press on the handle that drags the copy out of the window.
    drag_out: drag::Press<()>,
    // Posting to a site (#53).
    site: site::Choice,
    _posting_changed: Subscription,
}

/// What of the strip is being dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Start,
    End,
    /// The whole cut, held this far after its start.
    Middle {
        held: Duration,
    },
}

/// The video in the panel.
struct Open {
    video: PathBuf,
    title: String,
    /// `None` when the file could not be read: `error` says why.
    source: Option<Source>,
    /// Whether it plays everywhere as it is; read with `source`.
    picture: Option<Picture>,
    error: Option<String>,
    playback: Option<Playback>,
    cut: Cut,
    thumbnails: Vec<Option<Arc<RenderImage>>>,
    /// The copy being made.
    job: Option<Job>,
    said: Option<Said>,
    /// Counts what was said, so that only the last "Copied" clears itself.
    says: u64,

    // #50: the copy being made was asked for by a drag, not by Copy.
    for_drag: bool,
}

/// What became of the last Copy.
#[derive(Clone, Debug, PartialEq)]
enum Said {
    Copied,
    Failed(String),
    /// Still over the size after the rewrite. This much of the end fits.
    TooLong {
        fits: Duration,
    },

    // #50: the copy a drag asked for is there, for the next drag.
    ReadyToDrag,
}

impl EventEmitter<ShareEvent> for ShareView {}

impl ShareView {
    pub fn new(settings: Entity<SettingsStore>, cx: &mut Context<Self>) -> Self {
        let asked = asked(cx);
        let subscriptions = [
            cx.observe(&asked, |this, asked, cx| this.take_asked(&asked, cx)),
            // A window closed on an open panel must leave nothing behind.
            cx.on_release(|this, cx| this.shut(cx)),
        ];
        let mut view = Self {
            focus: cx.focus_handle(),
            settings,
            open: None,
            wants_focus: false,
            opened: 0,
            strip: Bounds::default(),
            drag: None,
            _subscriptions: subscriptions,
            drag_out: drag::Press::default(),
            site: site::Choice::default(),
            _posting_changed: {
                let posting = crate::posting::posting(cx);
                cx.observe(&posting, |_, _, cx| cx.notify())
            },
        };
        view.take_asked(&asked, cx);
        view
    }

    fn take_asked(&mut self, asked: &Entity<Asked>, cx: &mut Context<Self>) {
        if let Some(video) = asked.update(cx, |asked, _| asked.0.take()) {
            self.open(video, cx);
        }
    }

    /// Shows `video` in place of the current one.
    fn open(&mut self, video: PathBuf, cx: &mut Context<Self>) {
        self.shut(cx);
        self.opened += 1;
        let title = video
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let read = read_source(&video).and_then(|source| Ok((source, picture_of(&video)?)));
        let (source, picture, error) = match read {
            Ok((source, picture)) => (Some(source), Some(picture), None),
            Err(e) => {
                log::warn!("{e}");
                (None, None, Some(e))
            }
        };
        let playback = source.and_then(|_| {
            Playback::open(&video, true, cx)
                .inspect_err(|e| log::warn!("{e}"))
                .ok()
        });
        if source.is_some() {
            self.make_thumbnails(&video, cx);
        }
        self.open = Some(Open {
            cut: Cut::whole(source.map_or(Duration::ZERO, |source| source.length)),
            video,
            title,
            source,
            picture,
            error,
            playback,
            thumbnails: vec![None; STRIP_THUMBNAILS],
            job: None,
            said: None,
            says: 0,
            for_drag: false,
        });
        self.drag = None;
        self.wants_focus = true;
        self.site.opened();
        // #58: a link is copied by itself only while the panel is open.
        link::panel_is_open(true, cx);
        cx.notify();
    }

    /// Takes the strip's pictures from the video, one after another, off
    /// the main thread.
    fn make_thumbnails(&mut self, video: &Path, cx: &mut Context<Self>) {
        let (video, opened) = (video.to_path_buf(), self.opened);
        cx.spawn(async move |this, cx| {
            for place in 0..STRIP_THUMBNAILS {
                let video = video.clone();
                let picture = cx
                    .background_spawn(async move { thumbnail(&video, place) })
                    .await;
                let wanted = this.update(cx, |this, cx| {
                    let Some(open) = this.open.as_mut().filter(|_| this.opened == opened) else {
                        return false;
                    };
                    open.thumbnails[place] = picture;
                    cx.notify();
                    true
                });
                if !matches!(wanted, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Lets go of the video, if one is open: its copy in the making, its
    /// preview and its pictures.
    fn shut(&mut self, cx: &mut App) {
        let Some(open) = self.open.take() else {
            return;
        };
        // The temporary link (#58).
        link::panel_is_open(false, cx);
        // Dropping the job cancels it.
        drop(open.job);
        if let Some(playback) = open.playback {
            playback.close(cx);
        }
        for picture in open.thumbnails.into_iter().flatten() {
            cx.drop_image(picture, None);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        self.shut(cx);
        cx.emit(ShareEvent::Closed);
        cx.notify();
    }

    /// The plan for a copy of the cut at the remembered size, and the
    /// file it is kept in (`None` when the video's own file is the copy).
    fn plan(&self, cx: &mut App) -> Option<(Source, Plan, CopySize, Option<PathBuf>)> {
        let open = self.open.as_ref()?;
        let (source, picture) = (open.source?, open.picture?);
        let size = remembered(cx).size;
        let folder = self
            .settings
            .read(cx)
            .recordings_folder()
            .or_else(|| open.video.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        let limit = copy::limit(size, cx);
        let (plan, file) = share::copied(
            &folder,
            &open.video,
            &source,
            picture,
            open.cut,
            size,
            limit,
        );
        Some((source, plan, size, file))
    }

    fn choose(&mut self, size: CopySize, cx: &mut Context<Self>) {
        remember(Remembered { size }, cx);
        if let Some(open) = &mut self.open {
            open.said = None;
        }
        cx.notify();
    }

    /// Changes the cut, and shows where it now starts or ends.
    fn set_cut(&mut self, cut: Cut, show: Duration, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open.cut == cut {
            return;
        }
        open.cut = cut;
        open.said = None;
        if let Some(playback) = &open.playback {
            playback.player().pause();
            playback.player().seek(show);
        }
        self.site.cut_moved();
        cx.notify();
    }

    /// Cuts the part down to what the size has room for, keeping the end.
    fn trim_to_fit(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let cut = match open.said {
            Some(Said::TooLong { fits }) => open.cut.last(fits),
            _ => match self.plan(cx) {
                Some((_, plan, _, _)) => plan.cut,
                None => return,
            },
        };
        self.set_cut(cut, cut.start, cx);
    }

    /// Plays the cut from its start, or pauses it.
    fn play_or_pause(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let Some(playback) = &open.playback else {
            return;
        };
        let player = playback.player();
        if player.is_playing() {
            player.pause();
        } else {
            let at = player.position();
            if at < open.cut.start || at + Duration::from_millis(50) >= open.cut.end {
                player.seek(open.cut.start);
            }
            player.play();
        }
        cx.notify();
    }

    /// Copy was pressed: makes the copy and puts it on the clipboard, or
    /// cancels the one being made.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if let Some(job) = &open.job {
            job.cancel();
            return;
        }
        open.said = None;
        let video = open.video.clone();
        let Some((source, plan, size, file)) = self.plan(cx) else {
            return;
        };
        match file {
            // The video's own file is the copy.
            None => self.put_on_clipboard(&video, cx),
            Some(to) => {
                let order = Order {
                    video,
                    source,
                    plan,
                    limit: copy::limit(size, cx),
                    to,
                };
                if let Some(open) = &mut self.open {
                    open.job = Some(Job::start(order));
                }
                self.follow_the_job(cx);
            }
        }
        cx.notify();
    }

    /// Looks at the copy being made until it is done. The job's thread
    /// never wakes the window; the window looks.
    fn follow_the_job(&mut self, cx: &mut Context<Self>) {
        let opened = self.opened;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let going = this.update(cx, |this, cx| {
                    let Some(open) = this.open.as_mut().filter(|_| this.opened == opened) else {
                        return false;
                    };
                    let Some(job) = &open.job else {
                        return false;
                    };
                    cx.notify();
                    match job.take_result() {
                        Some(result) => {
                            open.job = None;
                            this.made(result, cx);
                            false
                        }
                        None => true,
                    }
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn made(&mut self, result: Result<Made, String>, cx: &mut Context<Self>) {
        // #50: a copy made for a drag waits for the next drag.
        if drag::made_for_a_drag(self.open.as_mut(), &result) {
            return self.say(Said::ReadyToDrag, cx);
        }
        match result {
            Ok(Made::Copy(file)) => self.put_on_clipboard(&file, cx),
            Ok(Made::TooLong { fits }) => self.say(Said::TooLong { fits }, cx),
            Ok(Made::Cancelled) => {}
            Err(e) => {
                log::warn!("a copy could not be made: {e}");
                self.say(Said::Failed(format!("The copy could not be made: {e}")), cx);
            }
        }
    }

    /// "Copied" is said only when the clipboard took the file.
    fn put_on_clipboard(&mut self, file: &Path, cx: &mut Context<Self>) {
        match copy::put_on_clipboard(file, cx) {
            Ok(()) => self.say(Said::Copied, cx),
            Err(e) => {
                log::warn!("the clipboard did not take a copy: {e}");
                self.say(Said::Failed(NOT_ON_CLIPBOARD.into()), cx);
            }
        }
    }

    fn say(&mut self, said: Said, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        open.says += 1;
        let (says, opened) = (open.says, self.opened);
        let passes = said == Said::Copied;
        open.said = Some(said);
        cx.notify();
        if !passes {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_STAYS).await;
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

    /// The time in the video that `position` on the strip stands for.
    fn time_at(&self, position: Point<Pixels>) -> Option<Duration> {
        let length = self.open.as_ref()?.source?.length;
        let width = f32::from(self.strip.size.width);
        if width <= 0. {
            return None;
        }
        let along = f32::from(position.x - self.strip.origin.x) / width;
        Some(length.mul_f32(along.clamp(0., 1.)))
    }

    /// The mouse went down on the strip: on a handle, between them, or
    /// outside the cut, where the nearer handle comes to the mouse.
    fn pressed_on_strip(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let (Some(source), Some(at)) = (open.source, self.time_at(position)) else {
            return;
        };
        let cut = open.cut;
        let a_second = f32::from(self.strip.size.width) / source.length.as_secs_f32().max(0.1);
        let pixels =
            |from: Duration, to: Duration| (to.as_secs_f32() - from.as_secs_f32()) * a_second;
        let (to_start, to_end) = (pixels(cut.start, at), pixels(at, cut.end));
        let drag = if to_start.abs() <= HANDLE_REACH && to_start <= to_end {
            Drag::Start
        } else if to_end.abs() <= HANDLE_REACH {
            Drag::End
        } else if to_start > 0. && to_end > 0. {
            Drag::Middle {
                held: at - cut.start,
            }
        } else if to_start < 0. {
            Drag::Start
        } else {
            Drag::End
        };
        self.drag = Some(drag);
        self.dragged_to(position, cx);
    }

    fn dragged_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(drag), Some(open)) = (self.drag, &self.open) else {
            return;
        };
        let (Some(source), Some(at)) = (open.source, self.time_at(position)) else {
            return;
        };
        let (cut, show) = match drag {
            Drag::Start => {
                let cut = open.cut.with_start(at);
                (cut, cut.start)
            }
            Drag::End => {
                let cut = open.cut.with_end(at, source.length);
                (cut, cut.end)
            }
            Drag::Middle { held } => {
                let cut = open.cut.moved_to(at.saturating_sub(held), source.length);
                (cut, cut.start)
            }
        };
        // A chosen site takes only so long a part (#53).
        let cut = self.held_to_the_site(cut, drag, cx);
        self.set_cut(cut, show, cx);
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // In the caption box a space is a space (#53).
        if keystroke.key == "space" && self.site.is_typing(window, cx) {
            return;
        }
        let modifiers = keystroke.modifiers;
        if modifiers.alt || modifiers.platform || modifiers.function || modifiers.control {
            return;
        }
        match keystroke.key.as_str() {
            "escape" => self.close(cx),
            "space" => self.play_or_pause(cx),
            _ => return,
        }
        // Before the control that has the keyboard sees the key: Space
        // must not also press the button last clicked.
        cx.stop_propagation();
    }

    /// Brings the preview up to its clock, and stops it at the cut's end.
    fn follow_the_clock(&mut self, window: &mut Window) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(playback) = &mut open.playback else {
            return;
        };
        playback.follow_the_clock(window);
        let player = playback.player();
        if player.is_playing() && (player.position() >= open.cut.end || player.ended()) {
            player.pause();
            player.seek(open.cut.start);
            window.request_animation_frame();
        }
    }

    /// The trim strip: the thumbnails, the part outside the cut dimmed,
    /// and the two handles.
    fn strip(&self, open: &Open, source: &Source, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let length = source.length.as_secs_f32().max(0.1);
        let start = open.cut.start.as_secs_f32() / length;
        let end = (open.cut.end.as_secs_f32() / length).min(1.);
        let thumbnails = open.thumbnails.iter().enumerate().map(|(place, picture)| {
            div()
                .flex_1()
                .h_full()
                .overflow_hidden()
                .children(picture.clone().map(|picture| {
                    img(picture)
                        .id(thumbnail_id(place))
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .test_support()
                }))
        });
        let dim = || {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .bg(gpui_kit::black().opacity(0.65))
        };
        let handle = |id: &'static str| {
            div()
                .id(id)
                .test_support()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(HANDLE))
                .bg(theme.primary)
                .cursor_ew_resize()
        };
        let view = cx.entity();
        // Where the strip is, for turning a place on it into a time; and
        // the mouse wherever it goes while something is dragged, also
        // off the strip and off the panel.
        let follow = canvas(
            {
                let view = view.clone();
                move |bounds, _, cx| view.update(cx, |view, _| view.strip = bounds)
            },
            move |_, _, window, _| {
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        moved.update(cx, |view, cx| view.dragged_to(event.position, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        view.update(cx, |view, cx| {
                            if view.drag.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .id(STRIP)
            .test_support()
            .relative()
            .w_full()
            .h(px(56.))
            .rounded_md()
            .overflow_hidden()
            .bg(theme.muted)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.pressed_on_strip(event.position, cx);
                }),
            )
            .child(h_flex().size_full().children(thumbnails))
            .child(dim().left_0().w(relative(start)))
            .child(dim().right_0().w(relative(1. - end)))
            .child(
                div()
                    .id(MIDDLE)
                    .test_support()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(start))
                    .w(relative(end - start))
                    .border_2()
                    .border_color(theme.primary)
                    .cursor_grab(),
            )
            .child(handle(START_HANDLE).left(relative(start)))
            .child(handle(END_HANDLE).right(relative(1. - end)))
            .child(follow)
    }
}

/// What the plan needs to know of `video`, read from the file.
/// What decides whether `video` plays everywhere as it is.
fn picture_of(video: &Path) -> Result<Picture, String> {
    let media = recorder_media::open(video).map_err(|e| e.to_string())?;
    let picture = media.facts().picture.as_ref().ok_or("it has no picture")?;
    Ok(Picture {
        h264: picture.codec == Codec::H264,
        hdr: picture.hdr,
    })
}

fn read_source(video: &Path) -> Result<Source, String> {
    let media = recorder_media::open(video).map_err(|e| e.to_string())?;
    let facts = media.facts();
    let picture = facts.picture.as_ref().ok_or(NO_PICTURE)?;
    let bytes = std::fs::metadata(video).map_err(|e| e.to_string())?.len();
    let sound = recorder_media::copy::first_sound(video).map_err(|e| e.to_string())?;
    Ok(Source {
        bytes,
        length: facts.length,
        width: picture.width,
        height: picture.height,
        frames_per_second: picture.frame_rate.per_second(),
        sound: sound.map(|sound| SourceSound {
            aac: sound.aac,
            bits_per_second: sound.bits_per_second,
        }),
    })
}

/// The picture for the strip's thumbnail at `place`: the one in the
/// middle of that tenth of the video.
fn thumbnail(video: &Path, place: usize) -> Option<Arc<RenderImage>> {
    let media = recorder_media::open(video).ok()?;
    let at = media
        .facts()
        .length
        .mul_f64((place as f64 + 0.5) / STRIP_THUMBNAILS as f64);
    let picture = media.still(at, THUMBNAIL_WIDTH).ok()?;
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

impl Render for ShareView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_the_clock(window);
        if self.open.is_none() {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        let planned = self.plan(cx);
        let chosen = remembered(cx).size;
        // The sites' tiles, and the line that follows a post (#53).
        let site_tiles = self.site_tiles(window, cx);
        // Vertical 9:16 (#67): under the trim strip once a site is picked.
        let vertical = self.vertical_for_the_site(cx);
        let post_line = self.post_line(cx);
        let open = self.open.as_ref().expect("checked above");
        let muted = cx.theme().muted_foreground;

        let top_bar = h_flex()
            .gap_3()
            .p_2()
            .items_center()
            .child(
                Label::new(format!("Share {}", open.title))
                    .id(TITLE)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(
                Button::new(CLOSE)
                    .ghost()
                    .icon(IconName::X)
                    .accessibility_label("Close")
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );

        let player = open.playback.as_ref().map(Playback::player);
        let preview_state = player.map(|player| {
            let state = if player.is_playing() {
                "Playing"
            } else {
                "Paused"
            };
            let text = format!("{state} at {}", share::time_text(player.position()));
            div().absolute().bottom_1().left_2().child(
                Label::new(text)
                    .id(PREVIEW_STATE)
                    .text_xs()
                    .text_color(muted),
            )
        });
        let picture = open
            .playback
            .as_ref()
            .and_then(Playback::picture)
            .map(|picture| {
                img(picture)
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
        let preview = div()
            .id(PREVIEW)
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_md()
            .overflow_hidden()
            .bg(gpui_kit::black())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.play_or_pause(cx)))
            .children(picture)
            .children(error)
            .children(preview_state);

        // Beside the strip: the cut, the estimate, and what to do when
        // the part is too long for the size.
        let under_strip = planned.as_ref().map(|(source, plan, size, _)| {
            let note = match &open.said {
                Some(Said::TooLong { .. }) => Some(share::TOO_LONG.to_string()),
                _ => plan.only_the_end_text(*size),
            };
            let estimate = format!("About {}", size_text(plan.estimate(source)));
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_3()
                        .child(Label::new(open.cut.text()).id(CUT).text_sm())
                        .child(
                            Label::new(estimate)
                                .id(ESTIMATE)
                                .text_sm()
                                .text_color(muted),
                        ),
                )
                .children(note.map(|note| {
                    h_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            Label::new(note)
                                .id(NOTE)
                                .text_sm()
                                .text_color(cx.theme().warning),
                        )
                        .child(
                            Button::new(TRIM_TO_FIT)
                                .small()
                                .label("Trim to fit")
                                .on_click(cx.listener(|this, _, _, cx| this.trim_to_fit(cx))),
                        )
                }))
        });
        let strip = planned
            .as_ref()
            .map(|(source, _, _, _)| self.strip(open, source, cx));

        // The one tile there is. A size is chosen in it, and Copy acts at
        // once.
        let sizes = CopySize::ALL.into_iter().map(|size| {
            // The button draws the choice; the element around it says it,
            // because a button's selected look is not told to a screen
            // reader.
            div()
                .id(size_id(size))
                .role(gpui_kit::Role::RadioButton)
                .aria_label(size.label())
                .aria_selected(size == chosen)
                .test_support()
                .child(
                    Button::new(("share-size-button", size as usize))
                        .small()
                        .label(size.label())
                        .selected(size == chosen)
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(size, cx))),
                )
        });
        let copy_label = match &open.job {
            Some(job) => format!("Cancel ({}%)", job.progress()),
            None => "Copy".to_string(),
        };
        let re_encodes = planned
            .as_ref()
            .is_some_and(|(_, plan, _, _)| matches!(plan.work, Work::Encode(_)));
        let copy_help = if re_encodes {
            "Makes a smaller copy and puts it on the clipboard."
        } else {
            "Puts the video on the clipboard as it is."
        };
        let copy_state = open.said.as_ref().and_then(|said| match said {
            Said::Copied => Some((COPIED.to_string(), cx.theme().success)),
            Said::Failed(why) => Some((why.clone(), cx.theme().danger)),
            Said::TooLong { .. } => None,
            Said::ReadyToDrag => Some((drag::READY.to_string(), cx.theme().success)),
        });
        let copy_tile = v_flex()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(h_flex().gap_1().flex_wrap().children(sizes))
            .child(
                Button::new(COPY)
                    .primary()
                    .icon(IconName::Copy)
                    .label(copy_label)
                    .disabled(planned.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(Label::new(copy_help).text_xs().text_color(muted))
            // #50: the handle that drags the copy into another app.
            .children(planned.as_ref().map(|_| self.drag_handle(open, cx)))
            .children(copy_state.map(|(text, colour)| {
                Label::new(text).id(COPY_STATE).text_sm().text_color(colour)
            }));
        let where_to = v_flex()
            .w(px(230.))
            .flex_shrink_0()
            .gap_2()
            .child(Label::new("Where to?").id(WHERE_TO).font_semibold())
            .child(copy_tile)
            // Send to phone (#51).
            .child(self.phone_tile(cx))
            // The sites' tiles (#53).
            .child(site_tiles);

        let left = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_2()
            .child(preview)
            .children(strip)
            .children(under_strip)
            // Vertical 9:16 (#67).
            .children(vertical);
        div()
            .id(PANEL)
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
                    // Nothing under the panel is hovered, clicked or
                    // scrolled.
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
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
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_start()
                            .gap_4()
                            .px_4()
                            .pb_4()
                            .child(left)
                            .child(where_to),
                    )
                    // The line that follows a post (#53).
                    .children(post_line),
            )
            .into_any_element()
    }
}
