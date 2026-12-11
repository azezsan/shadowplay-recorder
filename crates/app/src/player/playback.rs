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
//! GPUI keeps a texture for every image it is handed until told to drop
//! it. The playback drops the picture it replaces in the same step, and
//! the last one in [`Playback::close`]: a view must call that when it is
//! done with a video, since dropping the value cannot reach GPUI.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, RenderImage, Window};
use recorder_media::{Error, Picture, Player, PlayerOptions};

use super::sound;

pub struct Playback {
    player: Player,
    /// The picture on show.
    picture: Option<Arc<RenderImage>>,
    heard: bool,
    /// The video's file, for opening it again on another sound track.
    video: PathBuf,
}

impl Playback {
    /// Opens `video` paused on its first picture. A `heard` video plays
    /// through the app's sound output in place of whatever played there,
    /// at the remembered volume; one that is not is silent and leaves the
    /// output alone.
    pub fn open(video: &Path, heard: bool, cx: &mut App) -> Result<Self, Error> {
        let options = PlayerOptions {
            sound: if heard { sound::format(cx) } else { None },
            ..PlayerOptions::default()
        };
        if heard {
            // Whatever played before stops before this starts.
            sound::connect(None, cx);
        }
        let player = Player::open(video, options)?;
        if heard {
            let loudness = sound::loudness(cx);
            player.set_volume(loudness.volume);
            player.set_muted(loudness.muted);
            sound::connect(Some(player.sound_feed()), cx);
        }
        Ok(Self {
            player,
            picture: None,
            heard,
            video: video.to_path_buf(),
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
        let player = Player::open(&self.video, options)?;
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
        if let Some(picture) = self.player.take_picture() {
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

/// Wraps a decoded picture for GPUI, which draws BGRA bytes held in the
/// `image` crate's RGBA type.
fn render_image(picture: Picture) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)
        .expect("a picture holds width by height pixels");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}
