//! Send to phone: the card with the QR code a phone scans to get videos
//! and screenshots over the home network.
//!
//! The window holds one [`PhoneView`] and draws it above everything,
//! the share panel too. It shows nothing until files are asked for with
//! [`open`]: by the tile in the share panel (the video in it, with its
//! cut) and by the selection bar of the library (what is selected).
//!
//! - The rules are the core's (`recorder_core::share::phone`): the
//!   PC's address on the home network, what is sent as it is and what is
//!   prepared first, the listener and what it tells of the phone.
//! - A video that is not H.264 at normal brightness, and a cut, is
//!   prepared with the share panel's copy job, into the Shared folder.
//! - The listener lives exactly as long as a code shows: it is dropped,
//!   and with that stopped, when the card closes, and it stops itself
//!   when its time runs out or everything was saved.
//! - While the code shows, the window is left out of screen captures.
//!
//! The address is never logged, and neither is a file's name.

#[cfg(test)]
mod tests;

// #58: a temporary link when the phone's page did not open.
pub mod link;

use std::collections::VecDeque;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Global, KeyDownEvent, ObjectFit, RenderImage,
    Subscription, Window, div, img, px,
};
use recorder_core::share::phone::{self, Options, Server, State, Video};
use recorder_core::share::{Cut, Work};
use recorder_media::Codec;

use super::copy::{Job, Made, Order};
use super::{LOOK_EVERY, ShareView};
use crate::settings::SettingsStore;

/// Element ids of what the card shows.
pub const CARD: &str = "phone-card";
/// The dimmed window around the card. A click on it closes the card.
pub const AROUND: &str = "phone-around";
pub const CLOSE: &str = "phone-close";
pub const TITLE: &str = "phone-title";
/// The QR code. It is there only while its address opens something.
pub const QR: &str = "phone-qr";
/// The address the code stands for, to type by hand.
pub const ADDRESS: &str = "phone-address";
/// What the card says: Preparing, what the phone is doing, or why not.
pub const STATE: &str = "phone-state";
pub const NEW_CODE: &str = "phone-new-code";
/// The tile in the share panel.
pub const TILE: &str = "share-phone";

/// How wide one square of the code is drawn into its picture, and how
/// many light squares are left around it.
const SQUARE: u32 = 8;
const QUIET: u32 = 4;
/// How wide the code is shown.
const QR_SIZE: f32 = 240.;

/// A file to send, and the part of it when it is a video cut in the
/// share panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Sending {
    pub file: PathBuf,
    pub cut: Option<Cut>,
}

impl Sending {
    pub fn whole(file: &Path) -> Self {
        Self {
            file: file.to_path_buf(),
            cut: None,
        }
    }
}

/// Files another part of the app asked to be sent. They wait here until
/// a window's card exists to take them.
#[derive(Default)]
pub struct Asked(Option<Vec<Sending>>);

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

/// Opens the card on `files`, now or when the window next opens.
pub fn open(files: Vec<Sending>, cx: &mut App) {
    if files.is_empty() {
        return;
    }
    asked(cx).update(cx, |asked, cx| {
        asked.0 = Some(files);
        cx.notify();
    });
}

/// How the PC's address on the home network is found. The default asks
/// the system; a test build has no network unless the test gives one.
#[derive(Clone)]
pub struct Network(pub Rc<dyn Fn() -> Option<IpAddr>>);

impl Global for Network {}

impl Default for Network {
    fn default() -> Self {
        if cfg!(test) {
            return Self(Rc::new(|| None));
        }
        Self(Rc::new(|| {
            let adapters = recorder_core::platform::network_adapters();
            phone::home_address(&adapters).map(IpAddr::V4)
        }))
    }
}

/// The times a share keeps: the app's, unless a test shortens them.
#[derive(Clone, Copy, Default)]
pub struct Times(pub Options);

impl Global for Times {}

/// Whether the window is left out of screen captures, as a test sees it.
#[cfg(test)]
#[derive(Clone, Copy, Default)]
pub struct Hidden(pub bool);

#[cfg(test)]
impl Global for Hidden {}

/// Leaves the app's window out of screen captures, or puts it back.
fn hide_from_capture(hidden: bool, window: &mut Window, cx: &mut App) {
    #[cfg(test)]
    {
        let _ = window;
        cx.set_global(Hidden(hidden));
    }
    #[cfg(not(test))]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let _ = cx;
        let handle = HasWindowHandle::window_handle(window)
            .ok()
            .map(|handle| handle.as_raw());
        // Only Windows has the call; elsewhere there is nothing to do.
        if let Some(RawWindowHandle::Win32(handle)) = handle
            && !recorder_core::platform::hide_window_from_capture(handle.hwnd.get(), hidden)
        {
            log::warn!("the window could not be hidden from screen capture");
        }
    }
}

/// What the card tells the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneEvent {
    /// The card closed: what was under it has the window again.
    Closed,
}

pub struct PhoneView {
    focus: FocusHandle,
    settings: Entity<SettingsStore>,
    card: Option<Card>,
    /// The card was just opened and has not taken the keyboard yet.
    wants_focus: bool,
    /// Counts the shares begun, so that a look at an earlier one is told
    /// apart.
    begun: u64,
    /// The window is left out of screen captures right now.
    hidden: bool,
    _subscriptions: [Subscription; 3],
}

struct Card {
    /// What was asked for, for "New code".
    asked: Vec<Sending>,
    stage: Stage,
}

enum Stage {
    /// Files are being made ready, one after another.
    Preparing {
        waiting: VecDeque<Sending>,
        ready: Vec<PathBuf>,
        /// The copy being made.
        job: Option<Job>,
    },
    /// The listener is up, or was: `state` says.
    Serving {
        /// Dropped, and so stopped, with the card.
        server: Server,
        qr: Option<Arc<RenderImage>>,
        state: State,
    },
    /// Nothing is sent, and this is why.
    Failed(String),
    // #58: a temporary link to this part of the video, in place of
    // sending.
    Link {
        video: PathBuf,
        cut: Cut,
        shown: link::Shown,
    },
}

impl Stage {
    /// The code is of use: it shows.
    fn shows_code(&self) -> bool {
        matches!(self, Stage::Serving { state, .. } if !state.over())
            // #58: a link's code is kept out of captures too.
            || matches!(
                self,
                Stage::Link {
                    shown: link::Shown::Ready { .. },
                    ..
                }
            )
    }
}

impl EventEmitter<PhoneEvent> for PhoneView {}

impl PhoneView {
    pub fn new(settings: Entity<SettingsStore>, cx: &mut Context<Self>) -> Self {
        let asked = asked(cx);
        let subscriptions = [
            cx.observe(&asked, |this, asked, cx| this.take_asked(&asked, cx)),
            // A window closed on an open card must leave nothing behind.
            cx.on_release(|this, cx| this.shut(cx)),
            // #58: the upload for a link is posting's.
            {
                let posting = crate::posting::posting(cx);
                cx.observe(&posting, |this, _, cx| this.look_at_the_link(cx))
            },
        ];
        let mut view = Self {
            focus: cx.focus_handle(),
            settings,
            card: None,
            wants_focus: false,
            begun: 0,
            hidden: false,
            _subscriptions: subscriptions,
        };
        view.take_asked(&asked, cx);
        view
    }

    fn take_asked(&mut self, asked: &Entity<Asked>, cx: &mut Context<Self>) {
        if let Some(files) = asked.update(cx, |asked, _| asked.0.take()) {
            self.begin(files, cx);
            self.wants_focus = true;
        }
    }

    /// Starts a share of `files`, in place of the current one.
    fn begin(&mut self, files: Vec<Sending>, cx: &mut Context<Self>) {
        self.shut(cx);
        self.begun += 1;
        // Before anything is prepared: without a network nothing is.
        let stage = if network(cx).is_none() {
            Stage::Failed(phone::NO_NETWORK.into())
        } else {
            Stage::Preparing {
                waiting: files.iter().cloned().collect(),
                ready: Vec::new(),
                job: None,
            }
        };
        self.card = Some(Card {
            asked: files,
            stage,
        });
        if self.step(cx) {
            self.follow(cx);
        }
        cx.notify();
    }

    /// Lets go of the share, if there is one: its copy in the making,
    /// its listener and its code.
    fn shut(&mut self, cx: &mut App) {
        let Some(card) = self.card.take() else {
            return;
        };
        match card.stage {
            // Dropping the job cancels it.
            Stage::Preparing { job, .. } => drop(job),
            Stage::Serving { server, qr, .. } => {
                // Dropping the listener stops it and closes its port.
                drop(server);
                if let Some(picture) = qr {
                    cx.drop_image(picture, None);
                }
            }
            Stage::Failed(_) => {}
            // #58: the upload goes on; only the code's picture is let go.
            Stage::Link { shown, .. } => {
                if let link::Shown::Ready {
                    qr: Some(picture), ..
                } = shown
                {
                    cx.drop_image(picture, None);
                }
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.card.is_none() {
            return;
        }
        self.shut(cx);
        cx.emit(PhoneEvent::Closed);
        cx.notify();
    }

    /// A new code for the same files, after the last one expired.
    fn new_code(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = &self.card {
            let asked = card.asked.clone();
            self.begin(asked, cx);
        }
    }

    /// Looks at the share until there is nothing more to wait for. The
    /// copy's and the listener's threads never wake the window; the
    /// window looks.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let begun = self.begun;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let going = this.update(cx, |this, cx| this.begun == begun && this.step(cx));
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Takes the share as far as it goes without waiting. False when
    /// there is nothing more to look for.
    fn step(&mut self, cx: &mut Context<Self>) -> bool {
        let folder = self.settings.read(cx).recordings_folder();
        let Some(card) = &mut self.card else {
            return false;
        };
        match &mut card.stage {
            Stage::Failed(_) => false,
            // #58: posting says when the link is there.
            Stage::Link { .. } => false,
            Stage::Serving { server, state, qr } => {
                let now = server.state();
                if now != *state {
                    *state = now;
                    if now.over()
                        && let Some(picture) = qr.take()
                    {
                        cx.drop_image(picture, None);
                    }
                    cx.notify();
                }
                !now.over()
            }
            Stage::Preparing {
                waiting,
                ready,
                job,
            } => {
                if let Some(running) = job {
                    // Its progress shows.
                    cx.notify();
                    match running.take_result() {
                        None => return true,
                        Some(Ok(Made::Copy(file))) => ready.push(file),
                        Some(Ok(Made::Cancelled)) => return false,
                        Some(Ok(Made::TooLong { .. })) | Some(Err(_)) => {
                            log::warn!("a copy for the phone could not be made");
                            card.stage = Stage::Failed("The video could not be prepared.".into());
                            return false;
                        }
                    }
                    *job = None;
                }
                while let Some(next) = waiting.pop_front() {
                    match prepare(&next, folder.as_deref()) {
                        Ok(Prepared::Ready(file)) => ready.push(file),
                        Ok(Prepared::Making(order)) => {
                            *job = Some(Job::start(*order));
                            return true;
                        }
                        Err(why) => {
                            card.stage = Stage::Failed(why);
                            return false;
                        }
                    }
                }
                let files = std::mem::take(ready);
                card.stage = serve(files, cx);
                cx.notify();
                matches!(card.stage, Stage::Serving { .. })
            }
        }
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key.as_str() == "escape" {
            self.close(cx);
            // Escape closes the card only, not what is under it too.
            cx.stop_propagation();
        }
    }
}

fn network(cx: &mut App) -> Option<IpAddr> {
    let network = cx.default_global::<Network>().clone();
    (network.0)()
}

/// Starts the listener for `files` and draws its code.
fn serve(files: Vec<PathBuf>, cx: &mut App) -> Stage {
    let Some(address) = network(cx) else {
        return Stage::Failed(phone::NO_NETWORK.into());
    };
    let options = cx.default_global::<Times>().0;
    match Server::start_with(files, address, options) {
        Ok(server) => Stage::Serving {
            qr: phone::qr(server.address()).map(|code| qr_picture(&code)),
            state: server.state(),
            server,
        },
        Err(e) => {
            log::warn!("sending to a phone could not be started: {e}");
            Stage::Failed(format!("Sending could not be started: {e}"))
        }
    }
}

/// A file made ready, or the order for the copy that makes it so.
enum Prepared {
    Ready(PathBuf),
    Making(Box<Order>),
}

/// Makes `sending` ready: a picture and a whole H.264 video at normal
/// brightness go as they are, any other video and any cut is prepared.
fn prepare(sending: &Sending, recordings_folder: Option<&Path>) -> Result<Prepared, String> {
    let file = &sending.file;
    if !phone::is_video(file) {
        return Ok(Prepared::Ready(file.clone()));
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let unread = |_why: String| {
        // The name is said in the window and kept out of the log, and so
        // is the reason, which may name the file.
        log::warn!("a video for the phone could not be read");
        format!("{name} could not be read, so nothing was sent.")
    };
    let source = super::read_source(file).map_err(unread)?;
    let media = recorder_media::open(file).map_err(|e| unread(e.to_string()))?;
    let picture = media.facts().picture.as_ref();
    let video = Video {
        h264: picture.is_some_and(|picture| picture.codec == Codec::H264),
        hdr: picture.is_some_and(|picture| picture.hdr),
        mp4: file
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4")),
    };
    let cut = sending.cut.unwrap_or(Cut::whole(source.length));
    let plan = phone::plan(&source, cut, video);
    if plan.work == Work::AsIs {
        return Ok(Prepared::Ready(file.clone()));
    }
    let folder = recordings_folder.or(file.parent()).unwrap_or(Path::new(""));
    let to = phone::copy_file(folder, file, &source, &plan)
        .ok_or_else(|| unread("it has no name".into()))?;
    Ok(Prepared::Making(Box::new(Order {
        video: file.clone(),
        source,
        plan,
        limit: None,
        to,
    })))
}

/// The code as a picture: dark squares on white, with the light edge a
/// camera needs around it.
fn qr_picture(code: &phone::Qr) -> Arc<RenderImage> {
    let side = (code.side as u32 + 2 * QUIET) * SQUARE;
    let buffer = image::RgbaImage::from_fn(side, side, |x, y| {
        let square = |at: u32| (at / SQUARE).checked_sub(QUIET).map(|at| at as usize);
        let dark = match (square(x), square(y)) {
            (Some(x), Some(y)) => code.is_dark(x, y),
            _ => false,
        };
        image::Rgba(if dark {
            [0, 0, 0, 255]
        } else {
            [255, 255, 255, 255]
        })
    });
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

impl Render for PhoneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The window is out of screen captures exactly while a code shows.
        let shows_code = self
            .card
            .as_ref()
            .is_some_and(|card| card.stage.shows_code());
        if shows_code != self.hidden {
            self.hidden = shows_code;
            hide_from_capture(shows_code, window, cx);
        }
        let Some(card) = &self.card else {
            return div().into_any_element();
        };
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        let muted = cx.theme().muted_foreground;
        let title = match card.asked.as_slice() {
            [one] => format!(
                "Send {} to your phone",
                one.file.file_name().unwrap_or_default().to_string_lossy()
            ),
            several => format!("Send {} files to your phone", several.len()),
        };
        let top_bar = h_flex()
            .gap_3()
            .items_center()
            .child(
                Label::new(title)
                    .id(TITLE)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold(),
            )
            .child(
                Button::new(CLOSE)
                    .ghost()
                    .icon(IconName::X)
                    .accessibility_label("Close")
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );

        let (said, colour) = match &card.stage {
            Stage::Preparing { job, .. } => (
                format!("Preparing {}%", job.as_ref().map_or(0, Job::progress)),
                muted,
            ),
            Stage::Serving { state, .. } => (
                state.text(),
                match state {
                    State::Saved => cx.theme().success,
                    State::Expired => cx.theme().warning,
                    _ => cx.theme().foreground,
                },
            ),
            Stage::Failed(why) => (why.clone(), cx.theme().danger),
            // The temporary link (#58).
            Stage::Link { video, cut, shown } => Self::link_said(video, *cut, shown, cx),
        };
        let code = match &card.stage {
            // #58: the link's code.
            Stage::Link {
                shown:
                    link::Shown::Ready {
                        address,
                        qr: Some(picture),
                    },
                ..
            } => Some(
                v_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div().rounded_md().overflow_hidden().child(
                            img(picture.clone())
                                .id(link::LINK_QR)
                                .w(px(QR_SIZE))
                                .h(px(QR_SIZE))
                                .object_fit(ObjectFit::Contain)
                                .test_support(),
                        ),
                    )
                    .child(
                        Label::new(address.clone())
                            .id(link::LINK_ADDRESS)
                            .text_xs()
                            .text_color(muted),
                    ),
            ),
            Stage::Serving {
                server,
                qr: Some(picture),
                state,
            } if !state.over() => Some(
                v_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div().rounded_md().overflow_hidden().child(
                            img(picture.clone())
                                .id(QR)
                                .w(px(QR_SIZE))
                                .h(px(QR_SIZE))
                                .object_fit(ObjectFit::Contain)
                                .test_support(),
                        ),
                    )
                    .child(
                        Label::new(server.address().to_string())
                            .id(ADDRESS)
                            .text_xs()
                            .text_color(muted),
                    ),
            ),
            _ => None,
        };
        let expired = matches!(
            &card.stage,
            Stage::Serving {
                state: State::Expired,
                ..
            }
        );
        let new_code = expired.then(|| {
            Button::new(NEW_CODE)
                .primary()
                .label("New code")
                .on_click(cx.listener(|this, _, _, cx| this.new_code(cx)))
        });
        // #58: the way out when the phone's page did not open.
        let link_offer = self.link_offer(card, cx);
        let for_phone = matches!(card.stage, Stage::Serving { .. });
        let help = (code.is_some() && for_phone).then(|| {
            Label::new(format!(
                "Your phone must be on the same network as this PC. {} \
                 The code works for 10 minutes, for the first phone that opens it.",
                phone::FIREWALL_HELP
            ))
            .text_xs()
            .text_color(muted)
        });

        div()
            .id(CARD)
            .test_support()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key_pressed))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id(AROUND)
                    .test_support()
                    .absolute()
                    .inset_0()
                    .bg(gpui_kit::black().opacity(0.8))
                    // Nothing under the card is hovered, clicked or
                    // scrolled.
                    .occlude()
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .child(
                v_flex()
                    .w(px(360.))
                    .max_w_full()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .occlude()
                    .child(top_bar)
                    .children(code)
                    .child(Label::new(said).id(STATE).text_sm().text_color(colour))
                    .children(new_code)
                    .children(help)
                    .children(link_offer),
            )
            .into_any_element()
    }
}

// The share panel's side: its tile, and what the card closing over it
// gives back.
impl ShareView {
    /// The tile was pressed: the video in the panel, or the part cut on
    /// the strip, goes to the phone. It acts at once.
    fn send_to_phone(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &self.open else {
            return;
        };
        let Some(source) = panel.source else {
            return;
        };
        if let Some(playback) = &panel.playback {
            playback.player().pause();
        }
        let cut = (!panel.cut.is_whole(source.length)).then_some(panel.cut);
        let sending = Sending {
            file: panel.video.clone(),
            cut,
        };
        open(vec![sending], cx);
        cx.notify();
    }

    /// The Send to phone tile, drawn under the tiles before it.
    pub(super) fn phone_tile(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let readable = self
            .open
            .as_ref()
            .is_some_and(|panel| panel.source.is_some());
        v_flex()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                Button::new(TILE)
                    .icon(IconName::Smartphone)
                    .label("Send to phone")
                    .disabled(!readable)
                    .on_click(cx.listener(|this, _, _, cx| this.send_to_phone(cx))),
            )
            .child(
                Label::new("Shows a QR code to scan with a phone on the same network.")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
    }

    /// Whether a video is in the panel.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// The card over the panel closed: the panel has the keyboard again.
    pub fn uncovered(&mut self, cx: &mut Context<Self>) {
        if self.open.is_some() {
            self.wants_focus = true;
            cx.notify();
        }
    }
}
