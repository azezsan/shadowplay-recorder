//! What the player's smaller controls need from a video: one chosen sound
//! track, the tracks' names, and which picture is on show.

use std::time::{Duration, Instant};

use recorder_media::testing::{COLOURS, TestCodec, TestVideo};
use recorder_media::{Player, PlayerOptions, SoundFormat};

const FORMAT: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The pitch of the sound the device is handed over half a second, in
/// cycles a second, read from how often the wave crosses zero.
fn pitch_heard(player: &Player) -> f64 {
    until("showed a picture", || player.take_picture().is_some());
    player.play();
    let feed = player.sound_feed();
    let mut left = Vec::new();
    let mut chunk = [0f32; 480 * 2];
    for _ in 0..50 {
        until("decoded ahead", || {
            player.readout().pictures_waiting >= 2 || player.decoded_to_the_end()
        });
        feed.fill(&mut chunk, Duration::ZERO);
        left.extend(chunk.iter().step_by(2).copied());
        player.take_picture();
    }
    let crossings = left
        .windows(2)
        .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0))
        .count();
    crossings as f64 / 2.0 / (left.len() as f64 / 48_000.0)
}

#[test]
fn a_player_plays_the_sound_track_it_was_opened_on() {
    // A test video's tracks are tones of 440, 880 and 1320 cycles a second.
    let file = TestVideo {
        sound_tracks: 3,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let on_track = |sound_track| {
        let options = PlayerOptions {
            sound: Some(FORMAT),
            sound_track,
            ..PlayerOptions::default()
        };
        Player::open(file.path(), options).unwrap()
    };

    let first = pitch_heard(&on_track(0));
    let third = pitch_heard(&on_track(2));

    assert!((first - 440.0).abs() < 20.0, "{first}");
    assert!((third - 1320.0).abs() < 40.0, "{third}");
}

#[test]
fn a_sound_track_s_name_is_read_from_the_file() {
    let file = TestVideo {
        sound_tracks: 3,
        sound_track_titles: vec!["Full mix".into(), "Microphone".into()],
        ..TestVideo::new(TestCodec::H264)
    }
    .make();

    let media = recorder_media::open(file.path()).unwrap();

    let titles: Vec<Option<&str>> = media
        .facts()
        .sound_tracks
        .iter()
        .map(|track| track.title.as_deref())
        .collect();
    assert_eq!(titles, [Some("Full mix"), Some("Microphone"), None]);
}

#[test]
fn the_player_says_which_picture_is_on_show() {
    let file = TestVideo::new(TestCodec::H264).make();
    let player = Player::open(file.path(), PlayerOptions::default()).unwrap();
    assert_eq!(player.shown_at(), None);

    until("showed a picture", || player.take_picture().is_some());
    assert_eq!(player.shown_at(), Some(Duration::ZERO));

    player.seek(Duration::from_millis(1510));
    let mut shown = None;
    until("showed the picture sought", || {
        shown = player.take_picture();
        shown.is_some()
    });
    // At 30 pictures a second the one on show at 1.51 s started at 1.5 s.
    let at = player.shown_at().unwrap();
    assert!(
        at.abs_diff(Duration::from_millis(1500)) < Duration::from_millis(2),
        "{at:?}"
    );

    // That time finds the same picture again, at the video's own size.
    let media = recorder_media::open(file.path()).unwrap();
    let still = media.still(at, u32::MAX).unwrap();
    assert_eq!((still.width, still.height), (320, 240));
    let middle = ((still.height / 2 * still.width + still.width / 2) * 4) as usize;
    let nearest = |v: u8| if v > 128 { 255 } else { 0 };
    let colour = [
        nearest(still.bgra[middle + 2]),
        nearest(still.bgra[middle + 1]),
        nearest(still.bgra[middle]),
    ];
    assert_eq!(colour, COLOURS[1]);
}
