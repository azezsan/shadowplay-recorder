//! One video playing inside a view: the piece any view embeds to show a
//! video, whether the player itself or a card's preview.
//!
//! A [`Playback`] owns a `recorder_media::Player`, which decodes on its
//! own thread and knows which picture belongs to the sound being heard.
//! The view that holds it calls [`Playback::follow_the_clock`] at the top
//! of every draw and puts [`Playback::picture`] on screen. While there is
//! more to come the playback asks for the next refresh itself, so the
//! view is drawn once per refresh for as long as the video plays and not
//! at all while it is paused.
//!
//! Every picture is drawn by the renderer before it is shown: brought down
//! to normal brightness if the video is HDR, and made no larger than the
//! window has room for. That happens on the player's decoder thread, so a
//! draw of the window never waits for the graphics card. The room is the
//! window's size as of the last draw; pictures already waiting when the
//! window changes size are shown at the size they were drawn for, scaled
//! by GPUI, until the newly drawn ones arrive.
//!
//! GPUI keeps a texture for every image it is handed until told to drop
//! it. The playback drops the picture it replaces in the same step, and
//! the last one in [`Playback::close`]: a view must call that when it is
//! done with a video, since dropping the value cannot reach GPUI.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::{App, RenderImage, Window};
use recorder_media::{
    Error, MAX_PICTURE_WIDTH, Picture, PictureFinish, Piece, Player, PlayerOptions,
};
use recorder_render::{EditCanvas, Renderer, ShownEdit, Size};

use super::sound;

pub struct Playback {
    player: Player,
    /// The picture on show.
    picture: Option<Arc<RenderImage>>,
    /// When the video first shows the picture on show (#61).
    starts: Option<Duration>,
    heard: bool,
    /// The video's file, for opening it again on another sound track.
    video: PathBuf,
    /// The room the window has for a picture, which the renderer on the
    /// decoder thread reads.
    room: Room,
}

/// The largest size a picture is drawn at, shared between the window's
/// thread, which knows it, and the decoder thread, which draws.
#[derive(Clone)]
struct Room(Arc<AtomicU64>);

impl Room {
    /// Room for any picture, until the window has said how much it has.
    fn unknown() -> Self {
        Self(Arc::new(AtomicU64::new(u64::MAX)))
    }

    fn set(&self, room: Size) {
        let packed = u64::from(room.width) << 32 | u64::from(room.height);
        self.0.store(packed, Ordering::Relaxed);
    }

    fn get(&self) -> Size {
        let packed = self.0.load(Ordering::Relaxed);
        Size::new((packed >> 32) as u32, packed as u32)
    }
}

/// The renderer's place in a player: each decoded picture drawn into a
/// frame of its own shape, no larger than the room.
fn drawn_by(renderer: &Renderer, room: Room) -> PictureFinish {
    let mut canvas = renderer.canvas();
    finished_by(move |picture, size| canvas.draw(picture, size), room)
}

/// A player's pictures, each drawn by `draw` into a frame of its own
/// shape, no larger than the room.
fn finished_by(
    mut draw: impl FnMut(&Picture, Size) -> Result<Picture, recorder_render::Error> + Send + 'static,
    room: Room,
) -> PictureFinish {
    let mut failed = false;
    Box::new(move |picture| {
        let size = Size::of(&picture).within(room.get());
        match draw(&picture, size) {
            Ok(frame) => frame,
            Err(e) => {
                if !failed {
                    log::error!("a video's pictures are shown undrawn: {e}");
                    failed = true;
                }
                if picture.hdr.is_none() {
                    return picture;
                }
                // A kept HDR signal is nothing the window can show.
                Picture {
                    bgra: [0, 0, 0, 255].repeat(picture.bgra.len() / 4),
                    hdr: None,
                    ..picture
                }
            }
        }
    })
}

/// A player of `video` whose pictures the renderer draws, no larger than
/// the room, or undrawn where there is no renderer.
fn player_of(video: &Path, options: PlayerOptions, room: &Room) -> Result<Player, Error> {
    match crate::renderer::shared() {
        Some(renderer) => {
            let options = PlayerOptions {
                keep_hdr: true,
                ..options
            };
            Player::open_through(video, options, drawn_by(&renderer, room.clone()))
        }
        None => Player::open(video, options),
    }
}

/// Look back (#89): as [`player_of`], for a recording that is still being
/// written.
fn follower_of(video: &Path, options: PlayerOptions, room: &Room) -> Result<Player, Error> {
    match crate::renderer::shared() {
        Some(renderer) => {
            let options = PlayerOptions {
                keep_hdr: true,
                ..options
            };
            Player::follow(video, options, drawn_by(&renderer, room.clone()))
        }
        None => Player::follow(video, options, Box::new(|picture| picture)),
    }
}

impl Playback {
    /// Opens `video` paused on its first picture. A `heard` video plays
    /// through the app's sound output in place of whatever played there,
    /// at the remembered volume; one that is not is silent and leaves the
    /// output alone.
    pub fn open(video: &Path, heard: bool, cx: &mut App) -> Result<Self, Error> {
        Self::open_at_most(video, heard, MAX_PICTURE_WIDTH, cx)
    }

    /// Opens `video` as a card's hover preview (#43): silent, looping and
    /// already playing, its pictures decoded no wider than `widest`
    /// pixels, so that showing them costs the page little.
    pub fn open_hover_preview(video: &Path, widest: u32, cx: &mut App) -> Result<Self, Error> {
        let playback = Self::open_at_most(video, false, widest.max(1), cx)?;
        playback.player.set_looping(true);
        playback.player.play();
        Ok(playback)
    }

    /// Look back (#89): opens a recording that is still being written, as
    /// [`open`](Self::open) does. Its player's length grows as the
    /// recorder writes, and playing waits at the end of what is written.
    pub fn follow(video: &Path, heard: bool, cx: &mut App) -> Result<Self, Error> {
        Self::over(video, heard, MAX_PICTURE_WIDTH, true, cx)
    }

    fn open_at_most(video: &Path, heard: bool, widest: u32, cx: &mut App) -> Result<Self, Error> {
        Self::over(video, heard, widest, false, cx)
    }

    fn over(
        video: &Path,
        heard: bool,
        widest: u32,
        following: bool,
        cx: &mut App,
    ) -> Result<Self, Error> {
        let options = PlayerOptions {
            sound: if heard { sound::format(cx) } else { None },
            max_width: widest,
            ..PlayerOptions::default()
        };
        if heard {
            // Whatever played before stops before this starts.
            sound::connect(None, cx);
        }
        let room = Room::unknown();
        let player = match following {
            true => follower_of(video, options, &room)?,
            false => player_of(video, options, &room)?,
        };
        if heard {
            let loudness = sound::loudness(cx);
            player.set_volume(loudness.volume);
            player.set_muted(loudness.muted);
            sound::connect(Some(player.sound_feed()), cx);
        }
        Ok(Self {
            player,
            picture: None,
            starts: None,
            heard,
            video: video.to_path_buf(),
            room,
        })
    }

    /// Plays the sound track `track`, counting the file's tracks from
    /// zero, in place of the one being heard. The video goes on from where
    /// it is, playing or paused as it was, and the picture on show stays
    /// until the next one comes. A decoder reads one track, so the file is
    /// opened again.
    pub fn set_sound_track(&mut self, track: usize, cx: &mut App) -> Result<(), Error> {
        let options = PlayerOptions {
            sound: if self.heard { sound::format(cx) } else { None },
            sound_track: track,
            ..PlayerOptions::default()
        };
        let player = player_of(&self.video, options, &self.room)?;
        let old = &self.player;
        player.set_speed(old.speed());
        player.set_looping(old.is_looping());
        player.set_volume(old.volume());
        player.set_muted(old.is_muted());
        player.seek(old.position());
        let playing = old.is_playing();
        if self.heard {
            sound::connect(Some(player.sound_feed()), cx);
        }
        if playing {
            player.play();
        }
        self.player = player;
        Ok(())
    }

    /// The video's player: play, pause, seek, step, speed and the rest.
    pub fn player(&self) -> &Player {
        &self.player
    }

    /// Brings the picture up to the player's clock. Call it at the top of
    /// every draw. Returns whether more is coming without anyone asking:
    /// the video is playing, or the picture for where it was opened or
    /// moved to is still being decoded. The next refresh is then already
    /// asked for.
    pub fn follow_the_clock(&mut self, window: &mut Window) -> bool {
        self.room.set(room_in(window));
        if let Some(picture) = self.player.take_picture() {
            self.starts = Some(picture.starts);
            let old = self.picture.replace(render_image(picture));
            if let Some(old) = old {
                // Without this GPUI keeps every picture's texture.
                let _ = window.drop_image(old);
            }
        }
        let more = self.player.is_playing() || self.player.picture_due();
        if more {
            window.request_animation_frame();
        }
        more
    }

    /// The picture on show, to draw with `img(..)`.
    pub fn picture(&self) -> Option<Arc<RenderImage>> {
        self.picture.clone()
    }

    /// Takes the app's sound output again, after another video had it.
    pub fn take_the_sound_back(&self, cx: &mut App) {
        if self.heard {
            sound::connect(Some(self.player.sound_feed()), cx);
        }
    }

    /// Stops the video and gives back what it held in GPUI and on the
    /// sound output.
    pub fn close(self, cx: &mut App) {
        if self.heard {
            sound::connect(None, cx);
        }
        if let Some(picture) = self.picture {
            cx.drop_image(picture, None);
        }
    }
}

// The editor's preview (#61).
impl Playback {
    /// Opens `pieces` of a video, each a stretch of the file at its own
    /// pace (#64), to play one after another as one video: paused on the
    /// first picture and heard, as [`open`](Self::open) does a whole
    /// video. Every time its player takes or gives is a time in that
    /// result. This is the preview of an edit.
    ///
    /// Each picture is drawn as `shown` has it when the picture is
    /// decoded (#66): the edit the pieces are of, which its owner may
    /// change while this plays. A picture already drawn stays as it is
    /// until the player is sent to its time again.
    pub fn open_paced(
        video: &Path,
        pieces: Vec<Piece>,
        shown: &ShownEdit,
        cx: &mut App,
    ) -> Result<Self, Error> {
        // Whatever played before stops before this starts.
        sound::connect(None, cx);
        let room = Room::unknown();
        let renderer = crate::renderer::shared();
        let options = PlayerOptions {
            sound: sound::format(cx),
            keep_hdr: renderer.is_some(),
            ..PlayerOptions::default()
        };
        let finish = match &renderer {
            Some(renderer) => {
                let mut canvas = EditCanvas::new(renderer, shown.clone());
                // Vertical 9:16 (#67): the frame has the edit's shape,
                // which may not be the picture's.
                let within = room.clone();
                finished_by(
                    move |picture, _| {
                        let size = canvas.frame_size(picture).within(within.get());
                        canvas.draw(picture, size)
                    },
                    room.clone(),
                )
            }
            None => Box::new(|picture| picture),
        };
        let player = Player::open_paced(video, options, pieces, finish)?;
        let loudness = sound::loudness(cx);
        player.set_volume(loudness.volume);
        player.set_muted(loudness.muted);
        sound::connect(Some(player.sound_feed()), cx);
        Ok(Self {
            player,
            picture: None,
            starts: None,
            heard: true,
            video: video.to_path_buf(),
            room,
        })
    }

    /// When the video first shows the picture on show: where a cut made
    /// "here" belongs. `None` while the picture for where the video was
    /// opened or moved to is still on its way.
    pub fn shown_from(&self) -> Option<Duration> {
        self.starts.filter(|_| !self.player.picture_due())
    }
}

/// The room a window has for a picture: its own size in the screen's
/// pixels, and never wider than a preview is drawn.
fn room_in(window: &Window) -> Size {
    let (size, scale) = (window.viewport_size(), window.scale_factor());
    let pixels = |length: gpui_kit::Pixels| (f32::from(length) * scale).ceil().max(1.0) as u32;
    Size::new(
        pixels(size.width).min(MAX_PICTURE_WIDTH),
        pixels(size.height),
    )
}

/// Wraps a decoded picture for GPUI, which draws BGRA bytes held in the
/// `image` crate's RGBA type.
fn render_image(picture: Picture) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)
        .expect("a picture holds width by height pixels");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use recorder_media::testing::{TestCodec, TestPicture, TestVideo};

    use super::*;

    /// The first picture of `video` as a playback's player hands it out
    /// while the window has `room`: its size and the colour (red, green,
    /// blue) in its middle.
    fn first_picture(video: &TestVideo, room: Size) -> (Size, [u8; 3]) {
        let file = video.make();
        let renderer = crate::renderer::shared().expect("a renderer");
        let shared = Room::unknown();
        shared.set(room);
        let options = PlayerOptions {
            keep_hdr: true,
            ..PlayerOptions::default()
        };
        let player =
            Player::open_through(file.path(), options, drawn_by(&renderer, shared)).unwrap();
        let started = Instant::now();
        let picture = loop {
            if let Some(picture) = player.take_picture() {
                break picture;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no picture");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(picture.hdr, None);
        let size = Size::of(&picture);
        let middle = ((size.height / 2 * size.width + size.width / 2) * 4) as usize;
        let bytes = &picture.bgra;
        (size, [bytes[middle + 2], bytes[middle + 1], bytes[middle]])
    }

    #[test]
    fn an_hdr_video_is_shown_at_normal_brightness() {
        // 203 nits, the white of a page in HDR: mid grey as it is stored,
        // near white once the renderer has brought it down.
        let video = TestVideo {
            hdr: true,
            shows: TestPicture::Flat([148, 148, 148]),
            ..TestVideo::new(TestCodec::Hevc)
        };

        let (size, colour) = first_picture(&video, Size::new(1920, 1080));

        assert_eq!(size, Size::new(320, 240));
        assert!(colour.iter().all(|&level| level > 230), "{colour:?}");
    }

    #[test]
    fn a_picture_is_drawn_no_larger_than_the_window_has_room_for() {
        let video = TestVideo {
            width: 1280,
            height: 720,
            seconds: 1,
            ..TestVideo::new(TestCodec::H264)
        };

        let (size, colour) = first_picture(&video, Size::new(800, 600));

        assert_eq!(size, Size::new(800, 450));
        assert!(
            colour[0] > 200 && colour[1] < 60 && colour[2] < 60,
            "{colour:?}"
        );
    }

    // #43
    #[gpui_kit::test]
    fn a_hover_preview_s_pictures_are_no_wider_than_asked(cx: &mut gpui_kit::TestAppContext) {
        let file = TestVideo {
            width: 1280,
            height: 720,
            seconds: 1,
            sound_tracks: 1,
            ..TestVideo::new(TestCodec::H264)
        }
        .make();

        let playback = cx
            .update(|cx| Playback::open_hover_preview(file.path(), 320, cx))
            .unwrap();

        let started = Instant::now();
        let picture = loop {
            if let Some(picture) = playback.player().take_picture() {
                break picture;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no picture");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(Size::of(&picture), Size::new(320, 180));
        assert!(playback.player().is_looping());
        assert!(playback.player().is_playing());
        assert!(!playback.heard, "a hover preview is silent");
        cx.update(|cx| playback.close(cx));
    }

    #[test]
    fn before_the_window_is_drawn_there_is_room_for_any_picture() {
        let size = Size::new(1920, 1080);

        assert_eq!(size.within(Room::unknown().get()), size);
    }

    // ---- The preview of an edit (#65) ----

    /// The brightest pixel of the next picture `player` hands out, as its
    /// lowest colour value: 255 where something white is drawn.
    fn whitest_of_the_next_picture(player: &Player) -> u8 {
        let started = Instant::now();
        let picture = loop {
            if let Some(picture) = player.take_picture() {
                break picture;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no picture");
            std::thread::sleep(Duration::from_millis(5));
        };
        let pixels = picture.bgra.as_chunks::<4>().0.iter();
        pixels.map(|p| p[0].min(p[1]).min(p[2])).max().unwrap()
    }

    #[test]
    fn the_preview_of_an_edit_shows_its_text_and_follows_the_edit() {
        let file = TestVideo {
            shows: TestPicture::Flat([40, 60, 90]),
            sound_tracks: 0,
            ..TestVideo::new(TestCodec::H264)
        }
        .make();
        let renderer = crate::renderer::shared().expect("a renderer");
        let mut edit = recorder_core::edit::Edit::of(file.path(), Duration::from_secs(2));
        edit.add_text(0.0);
        edit.texts[0].words = "GG".to_string();
        let shown = ShownEdit::new(edit.clone());
        let mut canvas = EditCanvas::new(&renderer, shown.clone());
        let finish = finished_by(
            move |picture, size| canvas.draw(picture, size),
            Room::unknown(),
        );
        let player = Player::open_parts(
            file.path(),
            PlayerOptions::default(),
            edit.footage(),
            finish,
        )
        .unwrap();

        assert_eq!(whitest_of_the_next_picture(&player), 255);

        // The words go: the picture on show is drawn again without them.
        edit.texts.clear();
        shown.set(edit);
        player.seek(player.position());

        assert!(whitest_of_the_next_picture(&player) < 120);
    }
}
