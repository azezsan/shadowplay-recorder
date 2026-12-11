//! Look back (#89): the window a player opens over the game to see what
//! was just recorded, while the recording goes on.
//!
//! The engine decides what the window shows and when it opens and closes
//! (`recorder_core::engine`, `engine/look_back.rs`); its
//! [`News`](recorder_core::look_back::News) arrives here through
//! [`handle`]. The rules, the sentences and the key table are the core's
//! (`recorder_core::look_back`).
//!
//! - The window is the app's own, apart from the main one: always on top,
//!   kept out of every capture, and given the keyboard and mouse while it
//!   is open. Nothing is put into the game.
//! - A recording in progress is read while it is written
//!   ([`Playback::follow`]); what instant replay held is a whole file.
//! - Closing hands the keyboard and mouse back to the window that had
//!   them. A close the player makes in the window (Esc, the button) is
//!   told to the engine; one the engine asked for is not.
//! - What is asked of the screen is behind [`Screen`], so the tests need
//!   no real one.

#[cfg(test)]
mod tests;

use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, ClickEvent, Context, Entity, FocusHandle, Global, KeyDownEvent,
    ObjectFit, Subscription, Task, Window, WindowBounds, WindowKind, WindowOptions, div, img, px,
    size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use recorder_core::library::length_text;
use recorder_core::look_back::{
    FETCHING, News, RECORDING_ENDED, Request, Shown, WAITING, is_live, key_request, opens_at,
    replay_opens_at,
};
use recorder_core::platform::{self, ScreenWindow};
use recorder_core::playback::Request as Play;
use recorder_media::Direction;

use crate::pages::instant_replay::Confirmation;
use crate::player::{Playback, sound};

// Element ids of what the window shows.
pub const TITLE: &str = "look-back-title";
pub const PICTURE: &str = "look-back-picture";
/// The sentence shown in place of a picture.
pub const MESSAGE: &str = "look-back-message";
/// A sentence shown over a picture that stays: the recording has ended.
pub const NOTE: &str = "look-back-note";
pub const PLAY: &str = "look-back-play";
/// Where playback is and how much is written: `0:05 / 1:20`.
pub const TIME: &str = "look-back-time";
/// Whether playback is live or behind it.
pub const STATE: &str = "look-back-state";
/// The button back to live.
pub const LIVE: &str = "look-back-live";
/// Says the video plays without sound, and why.
pub const SILENT: &str = "look-back-silent";
pub const CLOSE: &str = "look-back-close";

/// What [`STATE`] says.
pub const IS_LIVE: &str = "Live";
pub const IS_BEHIND: &str = "Behind live";
/// What [`SILENT`] says.
pub const PLAYS_SILENT: &str = "No sound here: the app's own sounds are being recorded.";

/// The window's size as it opens, in pixels.
const SIZE: (f32, f32) = (960., 600.);
/// How often the window looks at how much more is written while nothing
/// else draws it.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// What the window asks of the screen it is on.
pub trait Screen {
    /// The window that has the keyboard now: the game, most often.
    fn in_front(&self) -> Option<ScreenWindow>;
    /// Keeps `window` out of every capture and recording.
    fn hide_from_capture(&self, window: &Window) -> io::Result<()>;
    /// Hands keyboard and mouse back to `window`.
    fn bring_to_front(&self, window: ScreenWindow);
}

/// The real screen, through the core's `platform` module. Off Windows
/// there is no window in front to name and nothing captures.
struct RealScreen;

impl Screen for RealScreen {
    fn in_front(&self) -> Option<ScreenWindow> {
        platform::window_in_front()
    }

    fn hide_from_capture(&self, window: &Window) -> io::Result<()> {
        let handle = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw());
        match handle {
            Ok(RawWindowHandle::Win32(handle)) => {
                match platform::hide_window_from_capture(handle.hwnd.get(), true) {
                    true => Ok(()),
                    false => Err(io::Error::other("Windows would not leave it out")),
                }
            }
            _ => Ok(()),
        }
    }

    fn bring_to_front(&self, window: ScreenWindow) {
        if !platform::bring_to_front(window) {
            log::warn!("the window that was in front did not take the keyboard back");
        }
    }
}

struct LookBack {
    slot: Slot,
    /// The window that had the keyboard when the look-back window opened.
    before: Option<ScreenWindow>,
    screen: Rc<dyn Screen>,
    /// Tells the engine that the player closed the window.
    closed: Rc<dyn Fn()>,
    _window_closed: Subscription,
}

impl Global for LookBack {}

enum Slot {
    Closed,
    /// Asked for; GPUI opens a window on a later turn of its loop. Holds
    /// what it shows once it is open.
    Opening(Shown),
    Open(AnyWindowHandle, Entity<LookBackView>),
}

/// Sets up look back. `closed` runs when the player closes the window by
/// themself; the engine is to be told.
pub fn install(closed: impl Fn() + 'static, cx: &mut App) {
    install_on(Rc::new(RealScreen), closed, cx);
}

fn install_on(screen: Rc<dyn Screen>, closed: impl Fn() + 'static, cx: &mut App) {
    // The window closed some way the view did not see, as with Alt+F4.
    let window_closed = cx.on_window_closed(|cx, gone| {
        let state = cx.global_mut::<LookBack>();
        if matches!(&state.slot, Slot::Open(window, _) if window.window_id() == gone) {
            state.slot = Slot::Closed;
            closed_by_the_player(cx);
        }
    });
    cx.set_global(LookBack {
        slot: Slot::Closed,
        before: None,
        screen,
        closed: Rc::new(closed),
        _window_closed: window_closed,
    });
}

/// Carries out what the engine said about the look-back window.
pub fn handle(news: News, cx: &mut App) {
    if cx.try_global::<LookBack>().is_none() {
        install(|| {}, cx);
    }
    match news {
        News::Show(shown) => show(shown, cx),
        News::Close => close(cx),
        // The engine wrote it to the activity; the window says it too.
        News::CannotShow { why } => Confirmation::say(why, cx),
    }
}

fn show(shown: Shown, cx: &mut App) {
    let state = cx.global_mut::<LookBack>();
    match &mut state.slot {
        Slot::Opening(pending) => *pending = shown,
        Slot::Open(_, view) => {
            let view = view.clone();
            view.update(cx, |view, cx| view.show(shown, cx));
        }
        Slot::Closed => open(shown, cx),
    }
}

/// How the window opens: over everything, the game too, without a title
/// bar of the system's.
fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(SIZE.0), px(SIZE.1)),
            cx,
        ))),
        titlebar: None,
        // On Windows a pop-up is a topmost window with no taskbar button.
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        ..WindowOptions::default()
    }
}

fn open(shown: Shown, cx: &mut App) {
    let state = cx.global_mut::<LookBack>();
    // Asked before the window takes the keyboard.
    state.before = state.screen.in_front();
    state.slot = Slot::Opening(shown);
    let screen = state.screen.clone();
    let opening = gpui_kit::open_window(options(cx), cx, move |window, cx| {
        if let Err(e) = screen.hide_from_capture(window) {
            log::warn!("the look-back window may show in recordings: {e}");
        }
        cx.new(LookBackView::new)
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let state = cx.global_mut::<LookBack>();
            let asked = std::mem::replace(&mut state.slot, Slot::Closed);
            match (opened, asked) {
                (Ok((window, view)), Slot::Opening(shown)) => {
                    view.update(cx, |view, cx| view.show(shown, cx));
                    let _ = window.update(cx, |_, window, cx| {
                        window.activate_window();
                        cx.activate(true);
                    });
                    cx.global_mut::<LookBack>().slot = Slot::Open(window, view);
                }
                // Closed again while it opened.
                (Ok((window, _)), _) => {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                    hand_back(cx);
                }
                (Err(e), _) => {
                    log::error!("could not open the look-back window: {e}");
                    closed_by_the_player(cx);
                }
            }
        });
    })
    .detach();
}

/// Closes the window because the engine said so.
fn close(cx: &mut App) {
    let state = cx.global_mut::<LookBack>();
    match std::mem::replace(&mut state.slot, Slot::Closed) {
        Slot::Open(window, view) => {
            view.update(cx, |view, cx| view.shut(cx));
            let _ = window.update(cx, |_, window, _| window.remove_window());
            hand_back(cx);
        }
        // The task that opens it closes it and hands back.
        Slot::Opening(_) | Slot::Closed => {}
    }
}

/// Hands keyboard and mouse back to the window that had them.
fn hand_back(cx: &mut App) {
    let state = cx.global_mut::<LookBack>();
    if let Some(before) = state.before.take() {
        state.screen.clone().bring_to_front(before);
    }
}

/// The window is gone and the engine did not ask for that.
fn closed_by_the_player(cx: &mut App) {
    hand_back(cx);
    (cx.global::<LookBack>().closed.clone())();
}

pub struct LookBackView {
    focus: FocusHandle,
    /// The window was just opened and its view has not taken the keys.
    wants_focus: bool,
    showing: Showing,
    seek: Entity<SliderState>,
    /// The seek bar is being dragged, so it must not follow the clock.
    seeking: bool,
    _subscriptions: [Subscription; 2],
    _looking: Task<()>,
}

enum Showing {
    /// No video, and the sentence that says why.
    Message(String),
    /// A recording whose first piece is not written yet.
    Waiting { file: PathBuf, heard: bool },
    Video {
        playback: Playback,
        heard: bool,
        /// A sentence shown over the picture.
        note: Option<String>,
    },
}

impl LookBackView {
    fn new(cx: &mut Context<Self>) -> Self {
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let subscriptions = [
            cx.subscribe(&seek, |this, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                this.seeking = matches!(event, SliderEvent::Change(_));
                if let Some(player) = this.player() {
                    player.seek(player.length().mul_f32(value.end().clamp(0., 1.)));
                }
                cx.notify();
            }),
            // A window closed while its video plays must not leave the
            // sound playing.
            cx.on_release(|this, cx| {
                let showing = std::mem::replace(&mut this.showing, Showing::Message(String::new()));
                if let Showing::Video { playback, .. } = showing {
                    playback.close(cx);
                }
            }),
        ];
        // A recording grows whether or not anything is drawn: the length
        // shown follows it, and a recording with no piece yet is tried
        // again.
        let looking = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                if this.update(cx, |this, cx| this.look(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            focus: cx.focus_handle(),
            wants_focus: true,
            showing: Showing::Message(String::new()),
            seek,
            seeking: false,
            _subscriptions: subscriptions,
            _looking: looking,
        }
    }

    fn player(&self) -> Option<&recorder_media::Player> {
        match &self.showing {
            Showing::Video { playback, .. } => Some(playback.player()),
            _ => None,
        }
    }

    /// Shows what the engine said to show, in place of what is there.
    fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        cx.notify();
        match shown {
            Shown::Recording { file, heard } => {
                self.shut(cx);
                self.showing = Showing::Waiting { file, heard };
                self.look(cx);
            }
            Shown::InstantReplay { file, heard } => {
                self.shut(cx);
                self.showing = match Playback::open(&file, heard, cx) {
                    Ok(playback) => {
                        let player = playback.player();
                        player.seek(replay_opens_at(player.length()));
                        player.play();
                        Showing::Video {
                            playback,
                            heard,
                            note: None,
                        }
                    }
                    Err(e) => {
                        log::warn!("what instant replay held cannot be shown: {e}");
                        Showing::Message(e.to_string())
                    }
                };
            }
            Shown::Fetching => {
                self.shut(cx);
                self.showing = Showing::Message(FETCHING.into());
            }
            Shown::Nothing { why } => {
                // A recording that was looked at stays to be looked at.
                if why == RECORDING_ENDED
                    && let Showing::Video { note, .. } = &mut self.showing
                {
                    *note = Some(why);
                    return;
                }
                self.shut(cx);
                self.showing = Showing::Message(why);
            }
        }
    }

    /// Opens a recording that waited for its first piece, and draws the
    /// window again for what was written meanwhile.
    fn look(&mut self, cx: &mut Context<Self>) {
        if let Showing::Waiting { file, heard } = &self.showing {
            let heard = *heard;
            // Fails until the recorder has written the recording's start.
            if let Ok(playback) = Playback::follow(file, heard, cx) {
                let player = playback.player();
                player.seek(opens_at(player.length()));
                player.play();
                self.showing = Showing::Video {
                    playback,
                    heard,
                    note: None,
                };
            }
        }
        cx.notify();
    }

    /// Stops the video, if one is open, and gives back what it held.
    fn shut(&mut self, cx: &mut Context<Self>) {
        let showing = std::mem::replace(&mut self.showing, Showing::Message(String::new()));
        if let Showing::Video { playback, .. } = showing {
            playback.close(cx);
        }
        self.seeking = false;
    }

    /// Carries out what a key or a button asked for.
    fn ask(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let request = match request {
            Request::Close => {
                self.shut(cx);
                cx.global_mut::<LookBack>().slot = Slot::Closed;
                window.remove_window();
                return closed_by_the_player(cx);
            }
            Request::Live => {
                if let Some(player) = self.player() {
                    let length = player.length();
                    // What instant replay held has an end and no live.
                    player.seek(match player.is_following() {
                        true => opens_at(length),
                        false => length,
                    });
                    if player.is_following() {
                        player.play();
                    }
                }
                return;
            }
            Request::Play(request) => request,
        };
        let loudness = sound::loudness(cx);
        let loudness = match request {
            Play::Louder => Some(loudness.louder()),
            Play::Quieter => Some(loudness.quieter()),
            Play::MuteOrUnmute => Some(loudness.mute_or_unmute()),
            _ => None,
        };
        if let Some(loudness) = loudness {
            sound::set_loudness(loudness, cx);
        }
        let Some(player) = self.player() else {
            return;
        };
        if let Some(loudness) = loudness {
            player.set_volume(loudness.volume);
            player.set_muted(loudness.muted);
            return;
        }
        let length = player.length();
        match request {
            Play::PlayOrPause if player.is_playing() => player.pause(),
            Play::PlayOrPause => player.play(),
            Play::Back(by) => player.seek(player.position().saturating_sub(by)),
            Play::Forward(by) => player.seek((player.position() + by).min(length)),
            Play::PictureBack => player.step(Direction::Back),
            Play::PictureForward => player.step(Direction::Forward),
            Play::ToTenth(tenths) => player.seek(length.mul_f32(f32::from(tenths) / 10.)),
            _ => {}
        }
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        if let Some(request) = key_request(&keystroke.key, modifiers.control) {
            // Before the control that has the keyboard sees the key: Space
            // must not also press the button last clicked.
            cx.stop_propagation();
            self.ask(request, window, cx);
        }
    }

    /// Brings the picture and the seek bar up to the video's clock. Runs
    /// before every draw.
    fn follow_the_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Showing::Video { playback, .. } = &mut self.showing else {
            return;
        };
        playback.follow_the_clock(window);
        let player = playback.player();
        if !self.seeking {
            let length = player.length().as_secs_f32();
            let at = (player.position().as_secs_f32() / length.max(f32::EPSILON)).min(1.);
            if (self.seek.read(cx).value().end() - at).abs() > 0.0005 {
                self.seek
                    .update(cx, |seek, cx| seek.set_value(at, window, cx));
            }
        }
    }
}

impl Render for LookBackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_the_clock(window, cx);
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        let muted = cx.theme().muted_foreground;
        let ask = |request: Request| {
            cx.listener(move |this, _: &ClickEvent, window, cx| this.ask(request, window, cx))
        };

        let top_bar = h_flex()
            .gap_3()
            .p_2()
            .items_center()
            .child(div().flex_1().child(Label::new("Look back").id(TITLE)))
            .child(
                Button::new(CLOSE)
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .accessibility_label("Close")
                    .on_click(ask(Request::Close)),
            );

        let message = |text: &str| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .child(Label::new(text.to_string()).id(MESSAGE).text_color(muted))
        };
        let (screen, controls) = match &self.showing {
            Showing::Message(text) => (message(text).into_any_element(), None),
            Showing::Waiting { .. } => (message(WAITING).into_any_element(), None),
            Showing::Video {
                playback,
                heard,
                note,
            } => {
                let player = playback.player();
                let (position, length) = (player.position(), player.length());
                let following = player.is_following();
                let picture = playback.picture().map(|picture| {
                    img(picture)
                        .id(PICTURE)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        // Lets a test see that a picture is on show.
                        .test_support()
                });
                let note = note.clone().map(|note| {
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
                                .bg(gpui_kit::black().opacity(0.7))
                                .child(Label::new(note).id(NOTE).text_sm()),
                        )
                });
                let screen = div()
                    .relative()
                    .size_full()
                    .children(picture)
                    .children(note)
                    .into_any_element();
                let (play_icon, play_name) = if player.is_playing() {
                    (IconName::Pause, "Pause")
                } else {
                    (IconName::Play, "Play")
                };
                let time = format!("{} / {}", length_text(position), length_text(length));
                let state = match is_live(position, length) {
                    true => IS_LIVE,
                    false => IS_BEHIND,
                };
                let controls = h_flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .items_center()
                    .child(
                        Button::new(PLAY)
                            .ghost()
                            .small()
                            .icon(play_icon)
                            .accessibility_label(play_name)
                            .on_click(ask(Request::Play(Play::PlayOrPause))),
                    )
                    .child(Label::new(time).id(TIME).text_sm())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Slider::new(&self.seek).accessibility_label("Seek")),
                    )
                    // Only a recording in progress has a live to be at.
                    .children(following.then(|| {
                        Label::new(state)
                            .id(STATE)
                            .text_sm()
                            .text_color(muted)
                            .into_any_element()
                    }))
                    .children(following.then(|| {
                        Button::new(LIVE)
                            .ghost()
                            .small()
                            .label("Go to live")
                            .on_click(ask(Request::Live))
                            .into_any_element()
                    }))
                    .children((!heard).then(|| {
                        Label::new(PLAYS_SILENT)
                            .id(SILENT)
                            .text_xs()
                            .text_color(muted)
                    }));
                (screen, Some(controls))
            }
        };

        v_flex()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key_pressed))
            .size_full()
            .bg(cx.theme().background)
            .child(top_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(gpui_kit::black())
                    .child(screen),
            )
            .children(controls)
    }
}
