//! The player page: choose a video file and play it with sound.
//!
//! The page owns a `recorder_media::Player`, which decodes on its own
//! thread and knows which picture belongs to the sound being heard. While
//! a video plays the page asks to be drawn on every refresh of the screen,
//! and each time takes the picture that is due and hands it to GPUI as an
//! image. The image it replaces is dropped from GPUI's texture store in
//! the same step, so only one picture is ever held there.
//!
//! A video arrives either from the page's own Choose button or from
//! anywhere else in the app through [`play`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, Global, ObjectFit, PathPromptOptions, RenderImage, Subscription, Window,
    div, img,
};
use recorder_media::{Facts, Picture, Player, PlayerOptions, SoundOut};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

/// The name on the page's tab.
pub const PAGE: &str = "Player";
/// Element ids of what the page shows.
pub const PROMPT: &str = "player-prompt";
pub const CHOOSE: &str = "player-choose";
pub const FACTS: &str = "player-facts";
pub const PICTURE: &str = "player-picture";
pub const PLAY: &str = "player-play";
pub const POSITION: &str = "player-position";
pub const READOUT_SWITCH: &str = "player-readout-switch";
pub const READOUT: &str = "player-readout";
pub const ERROR: &str = "player-error";
/// The match a match recording is of (#44), above the picture.
pub const MATCH: &str = "player-match";

/// How often the readout measures processor and memory use.
const USAGE_EVERY: Duration = Duration::from_secs(1);

/// A video another part of the app asked to be played. It waits here until
/// a player page exists to take it.
#[derive(Default)]
pub struct Asked(Option<PathBuf>);

struct AskedGlobal(Entity<Asked>);

impl Global for AskedGlobal {}

impl Asked {
    pub fn is_waiting(&self) -> bool {
        self.0.is_some()
    }
}

/// The video asked for from outside the page. The window watches it to
/// bring the player page to the front.
pub fn asked(cx: &mut App) -> Entity<Asked> {
    if let Some(global) = cx.try_global::<AskedGlobal>() {
        return global.0.clone();
    }
    let asked = cx.new(|_| Asked::default());
    cx.set_global(AskedGlobal(asked.clone()));
    asked
}

/// Plays `video` on the player page, now or when the window next opens.
pub fn play(video: PathBuf, cx: &mut App) {
    asked(cx).update(cx, |asked, cx| {
        asked.0 = Some(video);
        cx.notify();
    });
}

pub struct PlayerPage {
    /// Opened with the first video and kept: one output for the page.
    sound_out: Option<SoundOut>,
    video: Option<Video>,
    error: Option<String>,
    seek: Entity<SliderState>,
    /// The seek bar is being dragged, so it must not follow the clock.
    seeking: bool,
    readout: bool,
    usage: Usage,
    _subscriptions: [Subscription; 2],
}

struct Video {
    player: Player,
    name: String,
    facts: String,
    /// The picture on show.
    picture: Option<Arc<RenderImage>>,
    /// Whether this play-through's summary was written to the activity.
    summarised: bool,
    /// The match id in the file's name (#44).
    match_id: Option<String>,
}

impl Video {
    /// Writes how playback went to the activity: once when the video ends,
    /// or when it is replaced before its end.
    fn log_summary(&self) {
        let counts = self.player.readout();
        log::info!(
            "played {} to {}: {} pictures shown, {} dropped, decoded by {}",
            self.name,
            clock_time(self.player.position()),
            counts.shown,
            counts.dropped,
            self.player.accelerator().unwrap_or("the processor"),
        );
    }
}

impl PlayerPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let asked = asked(cx);
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let subscriptions = [
            cx.observe(&asked, |this, asked, cx| this.take_asked(&asked, cx)),
            cx.subscribe(&seek, |this, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                this.seeking = matches!(event, SliderEvent::Change(_));
                if let Some(video) = &this.video {
                    let length = video.player.facts().length;
                    video.player.seek(length.mul_f32(value.end().clamp(0., 1.)));
                }
                cx.notify();
            }),
        ];
        let mut page = Self {
            sound_out: None,
            video: None,
            error: None,
            seek,
            seeking: false,
            readout: false,
            usage: Usage::new(),
            _subscriptions: subscriptions,
        };
        page.take_asked(&asked, cx);
        page
    }

    fn take_asked(&mut self, asked: &Entity<Asked>, cx: &mut Context<Self>) {
        if let Some(video) = asked.update(cx, |asked, _| asked.0.take()) {
            self.open(&video, cx);
        }
    }

    /// Plays `path` in place of the current video.
    fn open(&mut self, path: &Path, cx: &mut Context<Self>) {
        // Tests run without a sound device, on the time that passes.
        if self.sound_out.is_none() && !cfg!(test) {
            self.sound_out = SoundOut::open()
                .inspect_err(|e| log::warn!("{e}; playing without sound"))
                .ok();
        }
        let options = PlayerOptions {
            sound: self.sound_out.as_ref().map(SoundOut::format),
            ..PlayerOptions::default()
        };
        // The old player goes first: its last picture is released below,
        // and its sound must stop before the new one starts.
        if let Some(sound_out) = &self.sound_out {
            sound_out.play(None);
        }
        if let Some(old) = self.video.take() {
            old.log_summary();
            if let Some(picture) = old.picture {
                cx.drop_image(picture, None);
            }
        }
        match Player::open(path, options) {
            Ok(player) => {
                if let Some(sound_out) = &self.sound_out {
                    sound_out.play(Some(player.sound_feed()));
                }
                player.play();
                self.error = None;
                self.video = Some(Video {
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                    facts: describe(player.facts()),
                    player,
                    picture: None,
                    summarised: false,
                    match_id: recorder_core::library::match_id_in_name(path),
                });
            }
            Err(e) => {
                log::warn!("{e}");
                self.error = Some(e.to_string());
            }
        }
        cx.notify();
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Play".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            if let Some(path) = paths.first() {
                let _ = this.update(cx, |this, cx| this.open(path, cx));
            }
        })
        .detach();
    }

    fn toggle_playing(&mut self, cx: &mut Context<Self>) {
        if let Some(video) = &self.video {
            if video.player.is_playing() {
                video.player.pause();
            } else {
                video.player.play();
            }
            cx.notify();
        }
    }

    /// Brings what the page shows up to the player's clock: the picture
    /// that is due, and the seek bar. Runs before every draw.
    fn follow_the_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(video) = &mut self.video else {
            return;
        };
        if let Some(picture) = video.player.take_picture() {
            let old = video.picture.replace(render_image(picture));
            if let Some(old) = old {
                // Without this GPUI keeps every picture's texture.
                let _ = window.drop_image(old);
            }
        }
        if !self.seeking {
            let length = video.player.facts().length.as_secs_f32();
            let at = video.player.position().as_secs_f32() / length.max(f32::EPSILON);
            if (self.seek.read(cx).value().end() - at).abs() > 0.0005 {
                self.seek
                    .update(cx, |seek, cx| seek.set_value(at, window, cx));
            }
        }
        // Draw again on the next refresh while there is more to come: the
        // video is playing, or the picture for where it was opened or
        // moved to is still being decoded.
        if video.player.is_playing() || video.player.picture_due() {
            window.request_animation_frame();
            video.summarised = false;
        } else if video.player.ended() && !video.summarised {
            video.summarised = true;
            video.log_summary();
        }
    }
}

impl Render for PlayerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_the_clock(window, cx);
        let muted = cx.theme().muted_foreground;
        let choose = Button::new(CHOOSE)
            .label("Choose a video")
            .on_click(cx.listener(|this, _, _, cx| this.choose(cx)));
        let error = self
            .error
            .clone()
            .map(|error| Label::new(error).id(ERROR).text_color(cx.theme().danger));

        let Some(video) = &self.video else {
            return v_flex()
                .gap_3()
                .p_6()
                .child(Label::new("Choose a video to play").id(PROMPT))
                .child(h_flex().child(choose))
                .children(error);
        };
        let player = &video.player;
        // A video that stopped decoding part-way says why.
        let error = error.or_else(|| {
            let error = player.error()?.to_string();
            Some(Label::new(error).id(ERROR).text_color(cx.theme().danger))
        });
        let position = format!(
            "{} / {}",
            clock_time(player.position()),
            clock_time(player.facts().length)
        );
        let readout = self.readout.then(|| {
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
            Label::new(text).id(READOUT).text_sm().text_color(muted)
        });

        v_flex()
            .size_full()
            .gap_3()
            .p_6()
            // #44: the top bar says which match this is a recording of.
            .children(video.match_id.as_deref().map(|id| {
                Label::new(recorder_core::library::match_text(id))
                    .id(MATCH)
                    .text_sm()
                    .text_color(muted)
            }))
            .child(
                // The picture takes the room the controls leave.
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(gpui_kit::black())
                    .children(video.picture.clone().map(|picture| {
                        img(picture)
                            .id(PICTURE)
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            // Lets a test see that a picture is on show.
                            .test_support()
                    })),
            )
            .child(Slider::new(&self.seek).accessibility_label("Seek"))
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        Button::new(PLAY)
                            .primary()
                            .label(if player.is_playing() { "Pause" } else { "Play" })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_playing(cx))),
                    )
                    .child(Label::new(position).id(POSITION))
                    .child(div().flex_1())
                    .child(choose),
            )
            .child(
                Label::new(video.facts.clone())
                    .id(FACTS)
                    .text_sm()
                    .text_color(muted),
            )
            .child(
                Switch::new(READOUT_SWITCH)
                    .label("Readout")
                    .checked(self.readout)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.readout = *on;
                        cx.notify();
                    })),
            )
            .children(readout)
            .children(error)
    }
}

/// Wraps a decoded picture for GPUI, which draws BGRA bytes held in the
/// `image` crate's RGBA type.
fn render_image(picture: Picture) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)
        .expect("a picture holds width by height pixels");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

/// A video's facts on one line, such as
/// `1920 × 1080 · 60 fps · H.264 · AAC · 12:34`.
fn describe(facts: &Facts) -> String {
    let mut parts = Vec::new();
    if let Some(picture) = &facts.picture {
        parts.push(format!("{} × {}", picture.width, picture.height));
        // 59.94 stays 59.94; 60 does not become 60.00.
        let rate = format!("{:.2}", picture.frame_rate.per_second());
        let rate = rate.trim_end_matches('0').trim_end_matches('.');
        parts.push(format!("{rate} fps"));
        parts.push(picture.codec.to_string());
        if picture.hdr {
            parts.push("HDR".into());
        }
    }
    match facts.sound_tracks.as_slice() {
        [] => parts.push("No sound".into()),
        [track] => parts.push(track.codec.to_string()),
        [first, ..] => parts.push(format!(
            "{} · {} sound tracks",
            first.codec,
            facts.sound_tracks.len()
        )),
    }
    parts.push(clock_time(facts.length));
    parts.join(" · ")
}

/// A length of time as `m:ss`, or `h:mm:ss` from an hour up.
fn clock_time(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use recorder_media::testing::{TestCodec, TestFile, TestVideo};

    use super::*;
    use crate::app::AppEvent;
    use crate::app::tests::{send, shown, start_app};

    fn click(id: &'static str, cx: &mut TestAppContext) {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| window.click(id, cx))
            .unwrap();
    }

    fn is_shown(id: &'static str, cx: &mut TestAppContext) -> bool {
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    /// Draws the window until `done`. The decoder works on its own thread
    /// in real time, which the test clock knows nothing about.
    fn until(
        what: &str,
        cx: &mut TestAppContext,
        mut done: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        let started = Instant::now();
        while !done(cx) {
            assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
    }

    /// The app with the player page open on a two-second test video.
    fn playing_a_test_video(cx: &mut TestAppContext) -> TestFile {
        let events = start_app(false, cx);
        let file = TestVideo::new(TestCodec::H264).make();
        // Asking for a video brings the player page to the front.
        send(&events, AppEvent::PlayVideo(file.path().to_path_buf()), cx);
        file
    }

    fn shown_count(cx: &mut TestAppContext) -> u64 {
        let readout = shown(READOUT, cx);
        let count = readout
            .strip_prefix("Shown ")
            .and_then(|rest| rest.split(' ').next())
            .unwrap_or_else(|| panic!("no shown count in {readout:?}"));
        count.parse().unwrap()
    }

    #[gpui_kit::test]
    fn asking_for_a_video_shows_its_picture_and_its_facts(cx: &mut TestAppContext) {
        let _file = playing_a_test_video(cx);

        until("showed the first picture", cx, |cx| is_shown(PICTURE, cx));

        assert_eq!(shown(FACTS, cx), "320 × 240 · 30 fps · H.264 · AAC · 0:02");
        assert_eq!(shown(POSITION, cx), "0:00 / 0:02");
    }

    #[gpui_kit::test]
    fn the_readout_is_off_until_switched_on(cx: &mut TestAppContext) {
        let _file = playing_a_test_video(cx);
        until("showed the first picture", cx, |cx| is_shown(PICTURE, cx));
        assert!(!is_shown(READOUT, cx));

        click(READOUT_SWITCH, cx);

        let readout = shown(READOUT, cx);
        // The video keeps playing, so how many pictures were shown by now
        // depends on the machine.
        assert!(readout.starts_with("Shown "), "{readout}");
        assert!(readout.contains(" · Dropped 0 · Processor "), "{readout}");
        assert!(readout.contains(" · Memory "), "{readout}");
        assert!(readout.contains(" · Decoded by "), "{readout}");
    }

    #[gpui_kit::test]
    fn a_video_plays_by_itself_and_pause_holds_its_picture(cx: &mut TestAppContext) {
        let _file = playing_a_test_video(cx);
        until("showed the first picture", cx, |cx| is_shown(PICTURE, cx));
        click(READOUT_SWITCH, cx);

        until("played ten pictures", cx, |cx| shown_count(cx) >= 10);
        click(PLAY, cx);

        let paused_on = shown_count(cx);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(shown_count(cx), paused_on);

        click(PLAY, cx);
        until("played on", cx, |cx| shown_count(cx) > paused_on);
    }

    #[gpui_kit::test]
    fn a_video_plays_to_its_end_and_stops_there(cx: &mut TestAppContext) {
        let _file = playing_a_test_video(cx);
        until("reached the end", cx, |cx| {
            shown(POSITION, cx) == "0:02 / 0:02"
        });
    }

    #[gpui_kit::test]
    fn a_video_asked_for_while_the_window_is_closed_plays_when_it_opens(cx: &mut TestAppContext) {
        let events = start_app(true, cx);
        let file = TestVideo::new(TestCodec::H264).make();

        send(&events, AppEvent::PlayVideo(file.path().to_path_buf()), cx);

        assert_eq!(cx.windows().len(), 1);
        until("showed the first picture", cx, |cx| is_shown(PICTURE, cx));
    }

    #[gpui_kit::test]
    fn a_file_that_is_not_a_video_says_so_and_leaves_the_page_usable(cx: &mut TestAppContext) {
        let events = start_app(false, cx);
        let path = std::env::temp_dir().join(format!("not-a-video-{}.txt", std::process::id()));
        std::fs::write(&path, b"not a video").unwrap();

        send(&events, AppEvent::PlayVideo(path.clone()), cx);

        std::fs::remove_file(&path).unwrap();
        assert!(shown(ERROR, cx).starts_with("could not open the video"));
        assert!(!is_shown(PICTURE, cx));
        assert_eq!(shown(PROMPT, cx), "Choose a video to play");
    }

    #[test]
    fn times_read_as_minutes_and_seconds() {
        assert_eq!(clock_time(Duration::from_secs(75)), "1:15");
        assert_eq!(clock_time(Duration::from_secs(3725)), "1:02:05");
    }
}
