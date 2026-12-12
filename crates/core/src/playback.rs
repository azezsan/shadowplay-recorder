//! The player's rules that need no window and no video: what each key
//! asks for, the speeds on offer, and the volume it remembers.
//!
//! The window turns a key press into a [`Request`] with [`key_request`]
//! and carries it out on the video being played. [`Loudness`] is the
//! volume and mute, kept in a small file of its own in the app's data
//! folder so they are the same for the next video and the next run.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The speeds on the player's menu, fastest first. 1 is as recorded.
pub const SPEEDS: [f32; 6] = [2.0, 1.5, 1.0, 0.75, 0.5, 0.25];
/// The controls hide after this long without the mouse moving, while a
/// video plays.
pub const CONTROLS_STAY: Duration = Duration::from_millis(2500);
/// How far the arrow keys move.
pub const SHORT_JUMP: Duration = Duration::from_secs(5);
/// How far J and L move.
pub const LONG_JUMP: Duration = Duration::from_secs(10);
/// How much one press of Up or Down, or one notch of the wheel, changes
/// the volume.
pub const VOLUME_STEP: f32 = 0.05;

/// Something asked of the player by a key, a click or the wheel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// Play if paused, pause if playing.
    PlayOrPause,
    Back(Duration),
    Forward(Duration),
    /// One picture back, and pause.
    PictureBack,
    /// One picture forward, and pause.
    PictureForward,
    /// To this many tenths of the video's length: 0 is the start.
    ToTenth(u8),
    ToEnd,
    Louder,
    Quieter,
    MuteOrUnmute,
    FullScreenOrWindow,
    /// Play the item before this one in the library.
    Previous,
    /// Play the item after it.
    Next,
    Edit,
    Share,
    /// Move the item to the Recycle Bin.
    Recycle,
    /// Mark the item kept, or take the mark off.
    KeepOrNot,
    /// Leave full screen, or close the player when not in full screen.
    Leave,
    /// Show or hide the readout.
    Readout,
}

/// What a key asks for. `key` is the key's name as GPUI gives it
/// (`space`, `left`, `pageup`, `,`), and `control` whether Ctrl is held.
/// A key the player does not use is `None`.
pub fn key_request(key: &str, control: bool) -> Option<Request> {
    use Request::*;
    if control {
        return (key == "d").then_some(KeepOrNot);
    }
    Some(match key {
        "space" | "k" => PlayOrPause,
        "left" => Back(SHORT_JUMP),
        "right" => Forward(SHORT_JUMP),
        "j" => Back(LONG_JUMP),
        "l" => Forward(LONG_JUMP),
        "," => PictureBack,
        "." => PictureForward,
        "home" => ToTenth(0),
        "end" => ToEnd,
        "up" => Louder,
        "down" => Quieter,
        "m" => MuteOrUnmute,
        "f" => FullScreenOrWindow,
        "pageup" => Previous,
        "pagedown" => Next,
        "e" => Edit,
        "s" => Share,
        "delete" => Recycle,
        "escape" => Leave,
        "i" => Readout,
        _ => {
            let digit = key.parse::<u8>().ok().filter(|_| key.len() == 1)?;
            ToTenth(digit)
        }
    })
}

/// A speed as the menu and its button show it: `1×`, `0.75×`.
pub fn speed_text(speed: f32) -> String {
    format!("{speed}×")
}

/// How loud videos play: remembered between videos and between runs.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Loudness {
    /// From 0 to 1, as the volume slider shows it.
    pub volume: f32,
    pub muted: bool,
}

impl Default for Loudness {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
        }
    }
}

impl Loudness {
    /// What was saved in `file`, or full volume if nothing usable is
    /// there.
    pub fn load(file: &Path) -> Self {
        let loaded = fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str::<Self>(&text).ok())
            .unwrap_or_default();
        loaded.with_volume(loaded.volume)
    }

    /// Writes the file whole, so a crash cannot leave half of it.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let part = file.with_extension("part");
        fs::write(&part, serde_json::to_string_pretty(self)?)?;
        fs::rename(part, file)
    }

    /// One step louder. Turning the volume up also ends a mute.
    pub fn louder(self) -> Self {
        Self {
            muted: false,
            ..self.with_volume(self.volume + VOLUME_STEP)
        }
    }

    /// One step quieter.
    pub fn quieter(self) -> Self {
        self.with_volume(self.volume - VOLUME_STEP)
    }

    /// This volume, as set by dragging the slider. Dragging it up from
    /// nothing ends a mute; dragging it to nothing is a mute in all but
    /// name and is left as one.
    pub fn set(self, volume: f32) -> Self {
        Self {
            muted: self.muted && volume <= 0.0,
            ..self.with_volume(volume)
        }
    }

    pub fn mute_or_unmute(self) -> Self {
        Self {
            muted: !self.muted,
            ..self
        }
    }

    /// Whether nothing is heard: muted, or turned all the way down.
    pub fn is_silent(&self) -> bool {
        self.muted || self.volume <= 0.0
    }

    /// The volume in whole steps between 0 and 1, so that going up and
    /// down by steps lands on the same values and never drifts.
    fn with_volume(self, volume: f32) -> Self {
        let volume = if volume.is_finite() { volume } else { 1.0 };
        let steps = (volume.clamp(0.0, 1.0) / VOLUME_STEP).round();
        Self {
            volume: (steps * VOLUME_STEP * 100.0).round() / 100.0,
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_of_the_player_asks_for_its_own_thing() {
        let keys = [
            ("space", Request::PlayOrPause),
            ("k", Request::PlayOrPause),
            ("left", Request::Back(Duration::from_secs(5))),
            ("right", Request::Forward(Duration::from_secs(5))),
            ("j", Request::Back(Duration::from_secs(10))),
            ("l", Request::Forward(Duration::from_secs(10))),
            (",", Request::PictureBack),
            (".", Request::PictureForward),
            ("home", Request::ToTenth(0)),
            ("end", Request::ToEnd),
            ("0", Request::ToTenth(0)),
            ("3", Request::ToTenth(3)),
            ("9", Request::ToTenth(9)),
            ("up", Request::Louder),
            ("down", Request::Quieter),
            ("m", Request::MuteOrUnmute),
            ("f", Request::FullScreenOrWindow),
            ("pageup", Request::Previous),
            ("pagedown", Request::Next),
            ("e", Request::Edit),
            ("s", Request::Share),
            ("delete", Request::Recycle),
            ("escape", Request::Leave),
        ];
        for (key, request) in keys {
            assert_eq!(key_request(key, false), Some(request), "{key}");
        }
    }

    #[test]
    fn control_d_keeps_and_no_other_key_with_control_does_anything() {
        assert_eq!(key_request("d", true), Some(Request::KeepOrNot));
        assert_eq!(key_request("d", false), None);
        assert_eq!(key_request("s", true), None);
        assert_eq!(key_request("space", true), None);
    }

    #[test]
    fn keys_the_player_does_not_use_ask_for_nothing() {
        for key in ["q", "tab", "enter", "f5", "10", "-"] {
            assert_eq!(key_request(key, false), None, "{key}");
        }
    }

    #[test]
    fn the_speeds_are_the_six_on_the_menu_and_read_as_multiples() {
        assert_eq!(SPEEDS, [2.0, 1.5, 1.0, 0.75, 0.5, 0.25]);
        let texts: Vec<String> = SPEEDS.iter().map(|speed| speed_text(*speed)).collect();
        assert_eq!(texts, ["2×", "1.5×", "1×", "0.75×", "0.5×", "0.25×"]);
    }

    #[test]
    fn the_volume_moves_by_a_twentieth_and_stops_at_both_ends() {
        let mut loudness = Loudness::default();
        assert_eq!(loudness.louder().volume, 1.0);

        loudness = loudness.quieter();
        assert_eq!(loudness.volume, 0.95);
        for _ in 0..25 {
            loudness = loudness.quieter();
        }
        assert_eq!(loudness.volume, 0.0);
        assert!(loudness.is_silent());

        for _ in 0..7 {
            loudness = loudness.louder();
        }
        assert_eq!(loudness.volume, 0.35);
    }

    #[test]
    fn turning_the_volume_up_ends_a_mute_and_muting_keeps_the_volume() {
        let quiet = Loudness::default().set(0.4);
        let muted = quiet.mute_or_unmute();
        assert!(muted.muted && muted.is_silent());
        assert_eq!(muted.volume, 0.4);

        assert_eq!(muted.mute_or_unmute(), quiet);
        assert!(!muted.louder().muted);
        assert_eq!(muted.louder().volume, 0.45);
        assert!(muted.quieter().muted);
        assert!(!muted.set(0.6).muted);
    }

    #[test]
    fn loudness_is_the_same_after_a_save_and_a_load() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("data").join("player.json");
        let loudness = Loudness {
            volume: 0.35,
            muted: true,
        };

        loudness.save(&file).unwrap();

        assert_eq!(Loudness::load(&file), loudness);
        // Nothing but the file itself is left behind.
        let left: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().collect();
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn a_missing_or_damaged_file_is_full_volume() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("player.json");
        assert_eq!(Loudness::load(&file), Loudness::default());

        fs::write(&file, "{ not json").unwrap();
        assert_eq!(Loudness::load(&file), Loudness::default());

        fs::write(&file, r#"{"volume": 7.5}"#).unwrap();
        assert_eq!(Loudness::load(&file), Loudness::default());
    }
}
