//! The player: one video over the whole window, with the controls and
//! keys people know from YouTube.
//!
//! The window holds one [`PlayerView`] and draws it above its pages. It
//! shows nothing until a video is asked for with [`play`], from a card of
//! the library or from anywhere else in the app, and nothing again once
//! the video is closed.
//!
//! - [`Playback`] (`playback`) is the video itself: the piece that
//!   decodes, keeps the picture and feeds the sound. Another view that
//!   shows a video embeds one of its own.
//! - `sound` is what every video shares: the one sound output and the
//!   remembered volume.
//! - What each key asks for, the speeds and the volume's steps are the
//!   core's (`recorder_core::playback`). Everything asked of the player,
//!   by a key, a button, a click or the wheel, is a
//!   [`Request`](recorder_core::playback::Request) and goes through
//!   [`PlayerView::ask`].
//! - What is asked about the item rather than the playing of it (the
//!   one before or after, edit, share, recycle, keep) leaves as a
//!   [`PlayerEvent`]; the window hands it to the library page.
//! - The smaller controls each have a file: `seek_preview` is the small
//!   picture the seek bar shows under the pointer, `still` is "Save this
//!   picture", and `marks` is where a video's marked moments are read
//!   from. Which sound track is heard is `recorder_core::sound_choice`.

mod playback;
pub mod sound;
#[cfg(test)]
mod tests;
// The player's extras (#41).
#[cfg(test)]
mod extras_tests;
pub mod marks;
mod seek_preview;
mod still;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle, Global,
    KeyDownEvent, Keystroke, MouseMoveEvent, ObjectFit, Pixels, Point, ScrollDelta, ScrollEvent,
    Subscription, Window, canvas, div, img, px, relative,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use recorder_core::library::{length_text, size_text};
use recorder_core::playback::{CONTROLS_STAY, Loudness, Request, SPEEDS, key_request, speed_text};
use recorder_core::seek_bar::{PREVIEW_WIDTH, mark_places, preview_step, time_at};
use recorder_core::sound_choice::{SoundChoice, sound_menu};
use recorder_media::{Direction, Facts};
use seek_preview::SeekPreview;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

pub use playback::Playback;
// The edit an editor's preview draws (#65).
pub use playback::Dressed;

/// Element ids of what the player shows.
pub const PLAYER: &str = "player";
/// The dimmed library around the player. A click on it closes the player.
pub const AROUND: &str = "player-around";
pub const BACK: &str = "player-back";
pub const TITLE: &str = "player-title";
/// When the video was made, its size, and its picture height and rate.
pub const DETAILS: &str = "player-details";
/// The match a match recording is of (#44), in the top bar.
pub const MATCH: &str = "player-match";
pub const SHARE: &str = "player-share";
pub const EDIT: &str = "player-edit";
pub const SHOW_IN_FOLDER: &str = "player-show-in-folder";
/// The area the picture is drawn in: a click plays or pauses.
pub const SCREEN: &str = "player-screen";
pub const PICTURE: &str = "player-picture";
/// The bar of controls floating over the bottom of the picture.
pub const CONTROLS: &str = "player-controls";
pub const PLAY: &str = "player-play";
/// Where the video is and how long it is: `0:05 / 1:20`.
pub const TIME: &str = "player-time";
pub const MUTE: &str = "player-mute";
/// The volume in percent.
pub const VOLUME: &str = "player-volume";
/// The button that opens the menu of speeds. Its label is the speed.
pub const SPEED: &str = "player-speed";
pub const FULL_SCREEN: &str = "player-full-screen";
pub const READOUT: &str = "player-readout";
pub const ERROR: &str = "player-error";

/// The menu entry under the speeds.
pub const LOOP: &str = "Loop";

// The player's extras (#41).
/// The star in the top bar. Its name says what a press does: `Keep` or
/// `Stop keeping`.
pub const KEEP: &str = "player-keep";
pub const RECYCLE: &str = "player-recycle";
pub const PREVIOUS: &str = "player-previous";
pub const NEXT: &str = "player-next";
/// The button that opens the menu of sound tracks, there only for a video
/// with several. Its name says which is heard: `Sound All sounds`.
pub const SOUND: &str = "player-sound";
pub const SAVE_PICTURE: &str = "player-save-picture";
/// What the player says about the last thing asked that has no other
/// place to show: the name of a saved picture, or why there is none.
pub const SAID: &str = "player-said";
/// The area of the seek bar: the pointer over it shows the preview.
pub const SEEK: &str = "player-seek";
/// The small picture and the time shown above the seek bar under the
/// pointer.
pub const SEEK_PREVIEW: &str = "player-seek-preview";
pub const SEEK_PREVIEW_PICTURE: &str = "player-seek-preview-picture";
pub const SEEK_PREVIEW_TIME: &str = "player-seek-preview-time";
/// The tick of the video's `number`th marked moment, counting from zero.
pub fn mark_id(number: usize) -> ElementId {
    ("player-mark", number).into()
}

/// How long the player says something for.
const SAID_FOR: Duration = Duration::from_secs(4);

/// How often the readout measures processor and memory use.
const USAGE_EVERY: Duration = Duration::from_secs(1);
/// The dimmed edge of the window left around the player, in pixels.
const EDGE: f32 = 28.;
/// How far a touchpad must scroll for one step of the volume, in pixels.
const WHEEL_STEP: f32 = 30.;

/// A video to play and what the player says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Video {
    pub path: PathBuf,
    pub title: String,
    /// When it was made.
    pub made: SystemTime,
    /// The file's size in bytes.
    pub size: u64,
    /// The match a match recording is of (#44).
    pub match_id: Option<String>,
    /// Whether the item is marked kept (#41): the star's state.
    pub kept: bool,
}

impl Video {
    /// A video known only by its file: the title is the file's name and
    /// the rest is read from the file.
    pub fn at(path: PathBuf) -> Self {
        let file = std::fs::metadata(&path).ok();
        Self {
            title: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            made: file
                .as_ref()
                .and_then(|file| file.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH),
            size: file.map_or(0, |file| file.len()),
            match_id: recorder_core::library::match_id_in_name(&path),
            kept: false,
            path,
        }
    }
}

/// What another part of the app asked of the player. It waits here until
/// a window's player exists to take it.
#[derive(Default)]
pub struct Asked(Vec<Ask>);

enum Ask {
    Play(Video),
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

/// Plays `video` in the player, now or when the window next opens.
pub fn play(video: Video, cx: &mut App) {
    ask(Ask::Play(video), cx);
}

/// Closes the player, if a video is open in it.
pub fn close(cx: &mut App) {
    ask(Ask::Close, cx);
}

/// Tells the player that the item of `file` is now kept, or no longer:
/// its star follows if that is the video it plays.
pub fn set_kept(file: &Path, kept: bool, cx: &mut App) {
    ask(Ask::Kept(file.to_path_buf(), kept), cx);
}

fn ask(ask: Ask, cx: &mut App) {
    asked(cx).update(cx, |asked, cx| {
        asked.0.push(ask);
        cx.notify();
    });
}

/// Something asked in the player about the item being played, for whoever
/// owns the items to carry out. `path` is the item's file.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerEvent {
    pub request: ItemRequest,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemRequest {
    /// Play the item before this one.
    Previous,
    /// Play the item after it.
    Next,
    Edit,
    Share,
    /// Move it to the Recycle Bin.
    Recycle,
    /// Mark it kept, or take the mark off.
    KeepOrNot,
    // The picture viewer's (#41).
    ShowInFolder,
}

pub struct PlayerView {
    focus: FocusHandle,
    open: Option<Open>,
    /// The player was just opened and has not taken the keyboard yet.
    wants_focus: bool,
    seek: Entity<SliderState>,
    /// The seek bar is being dragged, so it must not follow the clock.
    seeking: bool,
    volume: Entity<SliderState>,
    /// Kept from one video to the next while the window is open.
    speed: f32,
    /// The mouse moved a short while ago. The controls show while this is
    /// set or the video is not playing.
    stirred: bool,
    /// Counts what stirs the controls, so that only the last one's timer
    /// hides them.
    stirs: u64,
    /// Where the pointer last was: a move event for the same place is not
    /// the mouse moving.
    pointer: Option<Point<Pixels>>,
    /// The pointer was hidden, in full screen, and the mouse has not
    /// moved since.
    pointer_hidden: bool,
    /// Touchpad scrolling not yet made into a step of the volume.
    wheel: f32,
    readout: bool,
    usage: Usage,
    /// Where the seek bar was last drawn, so that the pointer's place on
    /// it can be told.
    seek_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The pointer's place on the seek bar, from 0 to 1, while it is over
    /// it.
    seek_hover: Option<f32>,
    /// The player left a video while in full screen without a window at
    /// hand: the next draw leaves full screen.
    leave_full_screen: bool,
    _subscriptions: [Subscription; 4],
}

/// The video in the player.
struct Open {
    video: Video,
    /// The line under the title; the picture's part is added once the
    /// file is open.
    details: String,
    /// `None` when the file could not be opened: `error` says why.
    playback: Option<Playback>,
    error: Option<String>,
    looping: bool,
    /// Whether this play-through's summary was written to the activity.
    summarised: bool,
    /// The sound menu: empty for a video without separate tracks.
    sounds: Vec<SoundChoice>,
    /// The sound track being heard, counting from zero.
    sound_track: usize,
    /// The video's marked moments.
    marks: Vec<Duration>,
    preview: Option<SeekPreview>,
    /// What the player says for a moment, under the top bar.
    said: Option<String>,
    /// Counts what was said, so that only the last one's timer clears it.
    says: u64,
}

impl Open {
    /// Writes how playback went to the activity: once when the video ends,
    /// or when it is closed before its end.
    fn log_summary(&self) {
        let Some(playback) = &self.playback else {
            return;
        };
        let player = playback.player();
        let counts = player.readout();
        log::info!(
            "played {} to {}: {} pictures shown, {} dropped, decoded by {}",
            self.video
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
            length_text(player.position()),
            counts.shown,
            counts.dropped,
            player.accelerator().unwrap_or("the processor"),
        );
    }
}

impl Open {
    /// Gives back what the video held in GPUI and on the sound output.
    fn give_back(self, cx: &mut App) {
        self.log_summary();
        if let Some(playback) = self.playback {
            playback.close(cx);
        }
        if let Some(preview) = self.preview {
            preview.close(cx);
        }
    }
}

impl EventEmitter<PlayerEvent> for PlayerView {}

impl PlayerView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let asked = asked(cx);
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let loudness = sound::loudness(cx);
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.01)
                .default_value(loudness.volume)
        });
        let subscriptions = [
            cx.observe(&asked, |this, asked, cx| this.take_asked(&asked, cx)),
            cx.subscribe(&seek, |this, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                this.seeking = matches!(event, SliderEvent::Change(_));
                if let Some(player) = this.player() {
                    let length = player.facts().length;
                    player.seek(length.mul_f32(value.end().clamp(0., 1.)));
                }
                cx.notify();
            }),
            cx.subscribe(&volume, |this, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let loudness = sound::loudness(cx).set(value.end());
                this.set_loudness(loudness, cx);
            }),
            // A window closed while a video plays must not leave its sound
            // playing.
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
            seek,
            seeking: false,
            volume,
            speed: 1.0,
            stirred: false,
            stirs: 0,
            pointer: None,
            pointer_hidden: false,
            wheel: 0.,
            readout: false,
            usage: Usage::new(),
            seek_bounds: Rc::default(),
            seek_hover: None,
            leave_full_screen: false,
            _subscriptions: subscriptions,
        };
        view.take_asked(&asked, cx);
        view
    }

    /// The file of the video in the player, if one is open.
    pub fn playing(&self) -> Option<&Path> {
        self.open.as_ref().map(|open| open.video.path.as_path())
    }

    /// The share panel closed over the player: the keyboard and the
    /// sound output are the player's again.
    pub fn uncovered(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        if let Some(playback) = &open.playback {
            playback.take_the_sound_back(cx);
        }
        self.wants_focus = true;
        cx.notify();
    }

    fn player(&self) -> Option<&recorder_media::Player> {
        let playback = self.open.as_ref()?.playback.as_ref()?;
        Some(playback.player())
    }

    fn take_asked(&mut self, asked: &Entity<Asked>, cx: &mut Context<Self>) {
        for ask in asked.update(cx, |asked, _| std::mem::take(&mut asked.0)) {
            match ask {
                Ask::Play(video) => self.open(video, cx),
                Ask::Close => {
                    if self.open.is_some() {
                        self.shut(cx);
                        self.leave_full_screen = true;
                        cx.notify();
                    }
                }
                Ask::Kept(file, kept) => {
                    if let Some(open) = &mut self.open
                        && open.video.path == file
                    {
                        open.video.kept = kept;
                        cx.notify();
                    }
                }
            }
        }
    }

    /// The seek bar's preview of the video in the player.
    fn seek_preview(&mut self) -> Option<&mut SeekPreview> {
        self.open.as_mut()?.preview.as_mut()
    }

    /// Plays `video` in place of the current one.
    fn open(&mut self, video: Video, cx: &mut Context<Self>) {
        // The old video goes first: its last picture is released, and its
        // sound must stop before the new one starts.
        self.shut(cx);
        let mut details = vec![made_text(video.made), size_text(video.size)];
        let (mut sounds, mut preview) = (Vec::new(), None);
        let (playback, error) = match Playback::open(&video.path, true, cx) {
            Ok(playback) => {
                let player = playback.player();
                let facts = player.facts();
                details.extend(picture_text(facts));
                let titles: Vec<_> = facts.sound_tracks.iter().map(|t| t.title.clone()).collect();
                sounds = sound_menu(&titles);
                preview = facts.picture.as_ref().map(|picture| {
                    SeekPreview::new(&video.path, facts.length, picture.frame_rate.frame_time())
                });
                player.set_speed(self.speed);
                player.play();
                (Some(playback), None)
            }
            Err(e) => {
                log::warn!("{e}");
                (None, Some(e.to_string()))
            }
        };
        self.open = Some(Open {
            marks: marks::of(&video.path, cx),
            video,
            details: details.join(" · "),
            playback,
            error,
            looping: false,
            summarised: false,
            sounds,
            sound_track: 0,
            preview,
            said: None,
            says: 0,
        });
        self.seek_hover = None;
        self.seeking = false;
        self.wants_focus = true;
        self.pointer = None;
        self.stir(cx);
        cx.notify();
    }

    /// Stops the video, if one is open, and gives back what it held.
    fn shut(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.open.take() {
            open.give_back(cx);
        }
    }

    /// Plays the sound track `track` in place of the one being heard.
    fn set_sound_track(&mut self, track: usize, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if let Some(playback) = &mut open.playback {
            match playback.set_sound_track(track, cx) {
                Ok(()) => open.sound_track = track,
                Err(e) => {
                    log::warn!("could not change the sound track: {e}");
                    self.say(format!("Couldn't change the sound: {e}"), cx);
                }
            }
        }
        cx.notify();
    }

    /// Says `what` under the top bar for a moment.
    fn say(&mut self, what: String, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        open.said = Some(what);
        open.says += 1;
        let (says, video) = (open.says, open.video.path.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAID_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(open) = &mut this.open
                    && open.says == says
                    && open.video.path == video
                {
                    open.said = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Saves the picture on show as a PNG beside the video, and says what
    /// it is called.
    fn save_picture(&mut self, cx: &mut Context<Self>) {
        let (Some(player), Some(video)) = (self.player(), self.playing()) else {
            return;
        };
        let video = video.to_path_buf();
        // A time inside the stay of the picture on show, so that a rounded
        // time stamp cannot give its neighbour.
        let frame = player
            .facts()
            .picture
            .as_ref()
            .map(|picture| picture.frame_rate.frame_time())
            .unwrap_or_default();
        let at = match player.shown_at() {
            Some(shown) if !player.picture_due() => shown + frame / 2,
            // The picture for where the video was moved to is still on
            // its way: that place is the picture meant.
            _ => player.position(),
        };
        let saving = cx.background_spawn({
            let video = video.clone();
            async move { still::save_picture(&video, at, SystemTime::now()) }
        });
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            let _ = this.update(cx, |this, cx| {
                // Said only while the video it is about is still open.
                if this.playing() != Some(video.as_path()) {
                    return;
                }
                let said = match saved {
                    Ok(file) => {
                        log::info!("saved a picture as {}", file.display());
                        let name = file.file_name().unwrap_or_default().to_string_lossy();
                        format!("Saved as {name}")
                    }
                    Err(e) => {
                        log::warn!("could not save a picture of {}: {e}", video.display());
                        format!("Couldn't save the picture: {e}")
                    }
                };
                this.say(said, cx);
            });
        })
        .detach();
    }

    /// Closes the player: the library is shown again.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shut(cx);
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    /// Carries out what a key, a button, a click or the wheel asked for.
    /// This is the one way anything is done in the player.
    pub fn ask(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        self.stir(cx);
        cx.notify();
        let about_the_item = match request {
            Request::Previous => Some(ItemRequest::Previous),
            Request::Next => Some(ItemRequest::Next),
            Request::Edit => Some(ItemRequest::Edit),
            Request::Share => Some(ItemRequest::Share),
            Request::Recycle => Some(ItemRequest::Recycle),
            Request::KeepOrNot => Some(ItemRequest::KeepOrNot),
            _ => None,
        };
        if let Some(request) = about_the_item {
            // The share panel opens over the player, with a preview of
            // its own.
            // So does the editor (#61).
            if matches!(request, ItemRequest::Share | ItemRequest::Edit)
                && let Some(player) = self.player()
            {
                player.pause();
            }
            if let Some(path) = self.playing() {
                let path = path.to_path_buf();
                cx.emit(PlayerEvent { request, path });
            }
            return;
        }
        match request {
            Request::Louder => return self.set_loudness(sound::loudness(cx).louder(), cx),
            Request::Quieter => return self.set_loudness(sound::loudness(cx).quieter(), cx),
            Request::MuteOrUnmute => {
                return self.set_loudness(sound::loudness(cx).mute_or_unmute(), cx);
            }
            Request::FullScreenOrWindow => return window.toggle_fullscreen(),
            Request::Leave if window.is_fullscreen() => return window.toggle_fullscreen(),
            Request::Leave => return self.close(window, cx),
            Request::Readout => {
                self.readout = !self.readout;
                return;
            }
            _ => {}
        }
        // The rest moves the video, and needs one that opened.
        let Some(player) = self.player() else {
            return;
        };
        let length = player.facts().length;
        match request {
            Request::PlayOrPause if player.is_playing() => player.pause(),
            Request::PlayOrPause => player.play(),
            Request::Back(by) => player.seek(player.position().saturating_sub(by)),
            Request::Forward(by) => player.seek((player.position() + by).min(length)),
            Request::PictureBack => player.step(Direction::Back),
            Request::PictureForward => player.step(Direction::Forward),
            Request::ToTenth(tenths) => player.seek(length.mul_f32(f32::from(tenths) / 10.)),
            Request::ToEnd => player.seek(length),
            _ => {}
        }
    }

    fn set_loudness(&mut self, loudness: Loudness, cx: &mut Context<Self>) {
        sound::set_loudness(loudness, cx);
        if let Some(player) = self.player() {
            player.set_volume(loudness.volume);
            player.set_muted(loudness.muted);
        }
        cx.notify();
    }

    fn set_speed(&mut self, speed: f32, cx: &mut Context<Self>) {
        self.speed = speed;
        if let Some(player) = self.player() {
            player.set_speed(speed);
        }
        cx.notify();
    }

    fn loop_or_not(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open {
            open.looping = !open.looping;
            if let Some(playback) = &open.playback {
                playback.player().set_looping(open.looping);
            }
        }
        cx.notify();
    }

    /// Shows the controls and starts the wait that hides them again.
    fn stir(&mut self, cx: &mut Context<Self>) {
        self.stirred = true;
        self.pointer_hidden = false;
        self.stirs += 1;
        let stir = self.stirs;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CONTROLS_STAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.stirs == stir {
                    this.stirred = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pointer_moved(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        // GPUI also sends a move when what is under a resting pointer
        // changes, which a playing video does on every refresh.
        if self.pointer.replace(to) != Some(to) {
            self.stir(cx);
            self.follow_on_seek_bar(to, cx);
            cx.notify();
        }
    }

    /// Notes the pointer's place on the seek bar, if it is over it, and
    /// asks for the picture that belongs there.
    fn follow_on_seek_bar(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let bar = self.seek_bounds.get();
        self.seek_hover = (bar.size.width > px(0.) && bar.contains(&pointer))
            .then(|| (pointer.x - bar.origin.x) / bar.size.width);
        if let Some(place) = self.seek_hover
            && let Some(preview) = self.seek_preview()
        {
            preview.want(preview_step(place), cx);
        }
    }

    fn wheel_turned(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let steps = match event.delta {
            // A wheel: one notch is one step, however many lines the
            // system scrolls for it.
            ScrollDelta::Lines(lines) => lines.y.signum() * f32::from(u8::from(lines.y != 0.)),
            ScrollDelta::Pixels(pixels) => {
                self.wheel += f32::from(pixels.y);
                let steps = (self.wheel / WHEEL_STEP).trunc();
                self.wheel -= steps * WHEEL_STEP;
                steps
            }
        };
        for _ in 0..steps.abs() as usize {
            let request = if steps > 0. {
                Request::Louder
            } else {
                Request::Quieter
            };
            self.ask(request, window, cx);
        }
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.key == POINTER_HIDING_KEY {
            return;
        }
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

    /// Brings what the player shows up to the video's clock: the picture
    /// that is due, and the seek bar. Runs before every draw.
    fn follow_the_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(playback) = &mut open.playback else {
            return;
        };
        let more = playback.follow_the_clock(window);
        let player = playback.player();
        if !self.seeking {
            let length = player.facts().length.as_secs_f32();
            let at = player.position().as_secs_f32() / length.max(f32::EPSILON);
            if (self.seek.read(cx).value().end() - at).abs() > 0.0005 {
                self.seek
                    .update(cx, |seek, cx| seek.set_value(at, window, cx));
            }
        }
        if more {
            open.summarised = false;
        } else if player.ended() && !open.summarised {
            open.summarised = true;
            open.log_summary();
        }
    }
}

/// A key no keyboard has. Sending it to the window is the one way GPUI
/// offers to hide the pointer: it hides it when a character is typed and
/// shows it again when the mouse moves.
const POINTER_HIDING_KEY: &str = "f35";

/// Hides the pointer until the mouse next moves.
fn hide_pointer(window: &mut Window, cx: &mut App) {
    let typed = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Default::default(),
            key: POINTER_HIDING_KEY.into(),
            key_char: Some(String::new()),
        },
        is_held: false,
        prefer_character_input: false,
    };
    window.dispatch_event(gpui_kit::PlatformInput::KeyDown(typed), cx);
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_the_clock(window, cx);
        let Some(open) = &self.open else {
            if std::mem::take(&mut self.leave_full_screen) && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            return div().into_any_element();
        };
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        self.leave_full_screen = false;
        let loudness = sound::loudness(cx);
        if (self.volume.read(cx).value().end() - loudness.volume).abs() > 0.004 {
            self.volume.update(cx, |volume, cx| {
                volume.set_value(loudness.volume, window, cx)
            });
        }
        let full_screen = window.is_fullscreen();
        let player = open.playback.as_ref().map(Playback::player);
        let playing = player.is_some_and(|player| player.is_playing());
        let controls_shown = self.stirred || !playing;
        if !controls_shown {
            self.seek_hover = None;
        }
        if full_screen && !controls_shown && !self.pointer_hidden {
            self.pointer_hidden = true;
            // After this draw: the key goes to the window, which hands it
            // back to this view.
            window.defer(cx, hide_pointer);
        }
        let muted = cx.theme().muted_foreground;
        // The mouse and the wheel are heard by whichever layer of the
        // player is under the pointer: each one hides those behind it.
        let moved = || {
            cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.pointer_moved(event.position, cx);
            })
        };
        let ask = |request: Request| {
            cx.listener(move |this, _: &ClickEvent, window, cx| this.ask(request, window, cx))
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
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(open.video.title.clone()).id(TITLE))
                    .child(
                        Label::new(open.details.clone())
                            .id(DETAILS)
                            .text_sm()
                            .text_color(muted),
                    ),
            )
            // #44: which match this is a recording of.
            .children(open.video.match_id.as_deref().map(|id| {
                Label::new(recorder_core::library::match_text(id))
                    .id(MATCH)
                    .text_sm()
                    .text_color(muted)
            }))
            .child(
                Button::new(SHARE)
                    .ghost()
                    .icon(IconName::Share2)
                    .label("Share")
                    .on_click(ask(Request::Share)),
            )
            // Opens the editor over the player (#61).
            .child(
                Button::new(EDIT)
                    .ghost()
                    .icon(IconName::Scissors)
                    .label("Edit")
                    .on_click(ask(Request::Edit)),
            )
            // #41: the star that keeps the item.
            .child({
                let (icon, name) = if open.video.kept {
                    (IconName::StarOff, "Stop keeping")
                } else {
                    (IconName::Star, "Keep")
                };
                Button::new(KEEP)
                    .ghost()
                    .icon(icon)
                    .selected(open.video.kept)
                    .tooltip(name)
                    .accessibility_label(name)
                    .on_click(ask(Request::KeepOrNot))
            })
            .child(
                Button::new(SHOW_IN_FOLDER)
                    .ghost()
                    .icon(IconName::FolderOpen)
                    .label("Show in folder")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(path) = this.playing() {
                            cx.reveal_path(path);
                        }
                    })),
            )
            // #41.
            .child(
                Button::new(RECYCLE)
                    .ghost()
                    .icon(IconName::Trash)
                    .tooltip("Move to Recycle Bin")
                    .accessibility_label("Move to Recycle Bin")
                    .on_click(ask(Request::Recycle)),
            );

        let controls = player.map(|player| {
            let time = format!(
                "{} / {}",
                length_text(player.position()),
                length_text(player.facts().length)
            );
            let view = cx.entity();
            let (speed, looping) = (self.speed, open.looping);
            let focus = self.focus.clone();
            let speeds = Button::new(SPEED)
                .ghost()
                .small()
                .label(speed_text(speed))
                .accessibility_label(format!("Speed {}", speed_text(speed)))
                .dropdown_menu(move |menu, _, _| {
                    let entry = |label: String,
                                 checked: bool,
                                 choose: fn(&mut Self, f32, &mut Context<Self>),
                                 value: f32| {
                        let (view, focus) = (view.clone(), focus.clone());
                        PopupMenuItem::new(label)
                            .checked(checked)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |view, cx| choose(view, value, cx));
                                // The keys go on working after the menu.
                                window.focus(&focus, cx);
                            })
                    };
                    let menu = SPEEDS.iter().fold(menu, |menu, &one| {
                        menu.item(entry(speed_text(one), one == speed, Self::set_speed, one))
                    });
                    menu.separator().item(entry(
                        LOOP.into(),
                        looping,
                        |view, _, cx| view.loop_or_not(cx),
                        0.,
                    ))
                });
            // #41: the menu of sound tracks, for a video with several.
            let heard = open.sound_track;
            let sound = (!open.sounds.is_empty()).then(|| {
                let (view, focus) = (cx.entity(), self.focus.clone());
                let choices = open.sounds.clone();
                let name = choices
                    .iter()
                    .find(|choice| choice.track == heard)
                    .map_or_else(String::new, |choice| choice.name.clone());
                Button::new(SOUND)
                    .ghost()
                    .small()
                    .icon(IconName::AudioLines)
                    .tooltip("Sound")
                    .accessibility_label(format!("Sound {name}"))
                    .dropdown_menu(move |menu, _, _| {
                        choices.iter().fold(menu, |menu, choice| {
                            let (view, focus, track) = (view.clone(), focus.clone(), choice.track);
                            menu.item(
                                PopupMenuItem::new(choice.name.clone())
                                    .checked(track == heard)
                                    .on_click(move |_, window, cx| {
                                        view.update(cx, |view, cx| {
                                            view.set_sound_track(track, cx);
                                        });
                                        // The keys go on working after
                                        // the menu.
                                        window.focus(&focus, cx);
                                    }),
                            )
                        })
                    })
            });
            // #41: the seek bar's ticks and what it shows under the
            // pointer.
            let length = player.facts().length;
            let ticks = mark_places(&open.marks, length)
                .into_iter()
                .enumerate()
                .map(|(number, place)| {
                    div()
                        .id(mark_id(number))
                        .test_support()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(place))
                        .w(px(2.))
                        .rounded_sm()
                        .bg(gpui_kit::white().opacity(0.9))
                })
                .collect::<Vec<_>>();
            let bar_width = self.seek_bounds.get().size.width.as_f32();
            let preview = self.seek_hover.map(|place| {
                let picture = open
                    .preview
                    .as_ref()
                    .and_then(|preview| preview.picture(preview_step(place)));
                let width = PREVIEW_WIDTH as f32 + 8.;
                let left = (bar_width * place - width / 2.).clamp(0., (bar_width - width).max(0.));
                v_flex()
                    .id(SEEK_PREVIEW)
                    .test_support()
                    .absolute()
                    .bottom(px(30.))
                    .left(px(left))
                    .w(px(width))
                    .p_1()
                    .gap_1()
                    .items_center()
                    .rounded_md()
                    .bg(gpui_kit::black().opacity(0.85))
                    .children(picture.map(|picture| {
                        let size = picture.size(0);
                        let height = PREVIEW_WIDTH as f32 * size.height.0 as f32
                            / (size.width.0 as f32).max(1.);
                        img(picture)
                            .id(SEEK_PREVIEW_PICTURE)
                            .test_support()
                            .w(px(PREVIEW_WIDTH as f32))
                            .h(px(height))
                            .rounded_sm()
                    }))
                    .child(
                        Label::new(length_text(time_at(place, length)))
                            .id(SEEK_PREVIEW_TIME)
                            .text_xs(),
                    )
            });
            let seek_bounds = self.seek_bounds.clone();
            let (play_icon, play_name) = if playing {
                (IconName::Pause, "Pause")
            } else {
                (IconName::Play, "Play")
            };
            let (mute_icon, mute_name) = if loudness.is_silent() {
                (IconName::VolumeX, "Unmute")
            } else {
                (IconName::Volume2, "Mute")
            };
            let (screen_icon, screen_name) = if full_screen {
                (IconName::Minimize, "Leave full screen")
            } else {
                (IconName::Maximize, "Full screen")
            };
            let heard = if loudness.muted { 0. } else { loudness.volume };
            h_flex()
                .id(CONTROLS)
                .test_support()
                .absolute()
                .left_3()
                .right_3()
                .bottom_3()
                .gap_2()
                .px_3()
                .py_2()
                .items_center()
                .rounded_lg()
                .bg(gpui_kit::black().opacity(0.7))
                // A click on the bar is not a click on the picture.
                .occlude()
                .on_mouse_move(moved())
                .on_scroll(cx.listener(Self::wheel_turned))
                // #41.
                .child(
                    Button::new(PREVIOUS)
                        .ghost()
                        .small()
                        .icon(IconName::SkipBack)
                        .tooltip("Previous")
                        .accessibility_label("Previous")
                        .on_click(ask(Request::Previous)),
                )
                .child(
                    Button::new(PLAY)
                        .ghost()
                        .small()
                        .icon(play_icon)
                        .accessibility_label(play_name)
                        .on_click(ask(Request::PlayOrPause)),
                )
                // #41.
                .child(
                    Button::new(NEXT)
                        .ghost()
                        .small()
                        .icon(IconName::SkipForward)
                        .tooltip("Next")
                        .accessibility_label("Next")
                        .on_click(ask(Request::Next)),
                )
                .child(Label::new(time).id(TIME).text_sm())
                .child(
                    div()
                        .id(SEEK)
                        .test_support()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .child(Slider::new(&self.seek).accessibility_label("Seek"))
                        // #41: notes where the bar is, for the pointer's
                        // place on it.
                        .child(
                            canvas(move |bounds, _, _| seek_bounds.set(bounds), |_, _, _, _| {})
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        )
                        .children(ticks)
                        .children(preview),
                )
                .child(
                    Button::new(MUTE)
                        .ghost()
                        .small()
                        .icon(mute_icon)
                        .accessibility_label(mute_name)
                        .on_click(ask(Request::MuteOrUnmute)),
                )
                .child(
                    div()
                        .w(px(90.))
                        .child(Slider::new(&self.volume).accessibility_label("Volume")),
                )
                .child(
                    Label::new(format!("{:.0}%", heard * 100.))
                        .id(VOLUME)
                        .text_xs()
                        .text_color(muted),
                )
                .child(speeds)
                // #41.
                .children(sound)
                .child(
                    Button::new(SAVE_PICTURE)
                        .ghost()
                        .small()
                        .icon(IconName::ImageDown)
                        .tooltip("Save this picture")
                        .accessibility_label("Save this picture")
                        .on_click(cx.listener(|this, _, _, cx| this.save_picture(cx))),
                )
                .child(
                    Button::new(FULL_SCREEN)
                        .ghost()
                        .small()
                        .icon(screen_icon)
                        .accessibility_label(screen_name)
                        .on_click(ask(Request::FullScreenOrWindow)),
                )
        });

        let readout = player.filter(|_| self.readout).map(|player| {
            let counts = player.readout();
            let usage = self.usage.measure();
            let text = format!(
                "Shown {} · Dropped {} · Processor {:.0}% · Memory {} MB · Decoded by {}",
                counts.shown,
                counts.dropped,
                usage.processor,
                usage.memory / (1024 * 1024),
                player.accelerator().unwrap_or("the processor"),
            );
            div()
                .absolute()
                .top_2()
                .left_2()
                .px_2()
                .rounded_md()
                .bg(gpui_kit::black().opacity(0.6))
                .child(Label::new(text).id(READOUT).text_xs())
        });
        // A file that would not open, or a video that stopped decoding
        // part-way, says why.
        let error = open
            .error
            .clone()
            .or_else(|| Some(player?.error()?.to_string()))
            .map(|error| {
                div()
                    .absolute()
                    .top_10()
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(Label::new(error).id(ERROR).text_color(cx.theme().danger))
            });
        // #41: the name of a saved picture, or why something asked for
        // did not happen.
        let said = open.said.clone().map(|said| {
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
                        .child(Label::new(said).id(SAID).text_sm()),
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
                    // Lets a test see that a picture is on show.
                    .test_support()
            });
        let screen = div()
            .id(SCREEN)
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(gpui_kit::black())
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                // Each click plays or pauses, so the two of a double click
                // leave that as it was.
                this.ask(Request::PlayOrPause, window, cx);
                if event.click_count() == 2 {
                    this.ask(Request::FullScreenOrWindow, window, cx);
                }
            }))
            .children(picture)
            .children(readout)
            .children(error)
            .children(said)
            .children(controls.filter(|_| controls_shown));

        // In full screen the top bar comes and goes with the controls.
        let top_bar_shown = !full_screen || controls_shown;
        let edge = if full_screen { px(0.) } else { px(EDGE) };
        div()
            .id(PLAYER)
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
                    // Nothing under the player is hovered, clicked or
                    // scrolled.
                    .occlude()
                    .on_mouse_move(moved())
                    .on_scroll(cx.listener(Self::wheel_turned))
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .child(
                v_flex()
                    .absolute()
                    .top(edge)
                    .bottom(edge)
                    .left(edge)
                    .right(edge)
                    .overflow_hidden()
                    .when(!full_screen, |panel| panel.rounded_lg())
                    .bg(cx.theme().background)
                    .occlude()
                    .on_mouse_move(moved())
                    .on_scroll(cx.listener(Self::wheel_turned))
                    .children(top_bar_shown.then_some(top_bar))
                    .child(screen),
            )
            .into_any_element()
    }
}

/// When a video was made, as the top bar says it: `Dec 9, 2026 21:03`.
pub(crate) fn made_text(made: SystemTime) -> String {
    let Ok(made) = Timestamp::try_from(made) else {
        return String::new();
    };
    TimeZone::system()
        .to_datetime(made)
        .strftime("%b %-d, %Y %H:%M")
        .to_string()
}

/// A video's picture height and frame rate, as in `1080p60`. Nothing for a
/// file without a picture.
fn picture_text(facts: &Facts) -> Option<String> {
    let picture = facts.picture.as_ref()?;
    let rate = picture.frame_rate.per_second().round();
    Some(format!("{}p{rate}", picture.height))
}

/// This process's processor and memory use, measured at most once per
/// [`USAGE_EVERY`] and only while the readout is on.
struct Usage {
    /// `None` if the system cannot be asked; the readout then shows zeros.
    system: Option<System>,
    measured: Option<(Instant, Measured)>,
}

#[derive(Clone, Copy, Default)]
struct Measured {
    /// Percent of one processor core; above 100 when several are busy.
    processor: f32,
    /// Bytes of memory in use.
    memory: u64,
}

impl Usage {
    fn new() -> Self {
        Self {
            system: System::new().ok(),
            measured: None,
        }
    }

    fn measure(&mut self) -> Measured {
        if let Some((at, measured)) = self.measured
            && at.elapsed() < USAGE_EVERY
        {
            return measured;
        }
        let measured = sysinfo::get_current_pid()
            .ok()
            .zip(self.system.as_mut())
            .and_then(|(pid, system)| {
                system.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    false,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );
                system.process(pid)
            })
            .map(|process| Measured {
                processor: process.cpu_usage(),
                memory: process.memory(),
            })
            .unwrap_or_default();
        self.measured = Some((Instant::now(), measured));
        measured
    }
}
