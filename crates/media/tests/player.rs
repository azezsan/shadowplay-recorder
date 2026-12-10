//! Playing a video: the picture follows the sound clock.
//!
//! No sound device is opened here. The test stands in for one by asking
//! the player's sound feed for samples, as a device's callback does.

use std::time::{Duration, Instant};

use recorder_media::testing::{COLOURS, TestCodec, TestFile, TestVideo};
use recorder_media::{Picture, Player, PlayerOptions, SoundFormat};

const FORMAT: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);

fn player(codec: TestCodec, sound: Option<SoundFormat>) -> (Player, TestFile) {
    let file = TestVideo::new(codec).make();
    let options = PlayerOptions {
        sound,
        ..PlayerOptions::default()
    };
    (Player::open(file.path(), options).unwrap(), file)
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Waits for the next picture the player hands out.
fn next_picture(player: &Player) -> Picture {
    let mut picture = None;
    until("showed a picture", || {
        picture = player.take_picture();
        picture.is_some()
    });
    picture.unwrap()
}

/// Lets the sound device play `time` of sound, ten milliseconds at a go,
/// with the window taking the picture to show after each.
fn hear(player: &Player, time: Duration, mut each: impl FnMut(Option<Picture>)) {
    let feed = player.sound_feed();
    let mut chunk = [0f32; 480 * 2];
    for _ in 0..time.as_millis() / 10 {
        // The decoder is far faster than these tiny videos play; waiting
        // for it here keeps a busy test machine from looking like a slow
        // decoder.
        until("decoded ahead", || {
            player.readout().pictures_waiting >= 2 || player.decoded_to_the_end()
        });
        feed.fill(&mut chunk, Duration::ZERO);
        each(player.take_picture());
    }
}

fn colour(picture: &Picture) -> [u8; 3] {
    let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
    let nearest = |v: u8| if v > 128 { 255 } else { 0 };
    [
        nearest(picture.bgra[middle + 2]),
        nearest(picture.bgra[middle + 1]),
        nearest(picture.bgra[middle]),
    ]
}

#[test]
fn a_video_opens_paused_on_its_first_picture() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));

    let picture = next_picture(&player);

    assert_eq!(picture.at, Duration::ZERO);
    assert_eq!(colour(&picture), COLOURS[0]);
    assert!(!player.is_playing());
    assert_eq!(player.position(), Duration::ZERO);
    assert_eq!(player.facts().sound_tracks.len(), 1);
}

#[test]
fn the_picture_stays_within_one_frame_of_the_sound_clock() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    let mut shown = next_picture(&player);
    player.play();

    let mut checked = 0;
    hear(&player, Duration::from_millis(1500), |picture| {
        shown = picture.unwrap_or_else(|| shown.clone());
        let clock = player.position();
        assert!(shown.at <= clock, "{:?} shown at {clock:?}", shown.at);
        assert!(
            clock - shown.at <= FRAME,
            "{:?} shown at {clock:?}",
            shown.at
        );
        checked += 1;
    });

    assert_eq!(checked, 150);
    // The clock is the sound that was heard, not the time that passed.
    let clock = player.position();
    assert!(clock >= Duration::from_millis(1490), "{clock:?}");
    assert!(clock <= Duration::from_millis(1510), "{clock:?}");
    assert_eq!(colour(&shown), COLOURS[1]);
    let readout = player.readout();
    assert_eq!(readout.dropped, 0);
    assert_eq!(readout.shown, 45);
}

#[test]
fn the_sound_feed_hands_out_the_videos_sound_only_while_playing() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    let feed = player.sound_feed();
    let mut heard = [1f32; 4800 * 2];

    feed.fill(&mut heard, Duration::ZERO);
    assert!(heard.iter().all(|s| *s == 0.0), "paused is silent");
    assert_eq!(player.position(), Duration::ZERO);

    player.play();
    until("buffered sound", || player.readout().pictures_waiting >= 2);
    feed.fill(&mut heard, Duration::ZERO);
    let loudest = heard.iter().fold(0f32, |l, s| l.max(s.abs()));
    assert!(loudest > 0.05, "the tone should be heard, peak {loudest}");
}

#[test]
fn pictures_the_window_was_too_late_for_are_dropped_and_counted() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    player.play();

    // A tenth of a second of sound goes by before the window draws again.
    let feed = player.sound_feed();
    let mut heard = [0f32; 480 * 2];
    for _ in 0..11 {
        until("decoded ahead", || player.readout().pictures_waiting >= 4);
        feed.fill(&mut heard, Duration::ZERO);
    }
    let picture = player.take_picture().expect("a newer picture is due");

    let clock = player.position();
    assert!(clock - picture.at <= FRAME, "{:?} at {clock:?}", picture.at);
    let readout = player.readout();
    assert_eq!(readout.shown, 2);
    assert!(readout.dropped >= 1, "{readout:?}");
}

#[test]
fn pausing_holds_the_clock_and_the_picture() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    player.play();
    hear(&player, Duration::from_millis(500), |_| {});

    player.pause();
    let paused_at = player.position();
    hear(&player, Duration::from_millis(300), |picture| {
        assert!(picture.is_none());
    });

    assert!(!player.is_playing());
    assert_eq!(player.position(), paused_at);
}

#[test]
fn play_pause_and_seek_work_for_each_codec() {
    for codec in [TestCodec::H264, TestCodec::Hevc, TestCodec::Av1] {
        let (player, _file) = player(codec, Some(FORMAT));
        assert_eq!(colour(&next_picture(&player)), COLOURS[0], "{codec:?}");

        // Seeking while paused shows the picture at that time.
        player.seek(Duration::from_millis(1200));
        assert!(player.picture_due());
        let picture = next_picture(&player);
        assert!(!player.picture_due());
        assert_eq!(picture.at, Duration::from_millis(1200), "{codec:?}");
        assert_eq!(colour(&picture), COLOURS[1], "{codec:?}");
        assert_eq!(player.position(), Duration::from_millis(1200));

        // Playing goes on from there.
        player.play();
        let mut shown = picture;
        hear(&player, Duration::from_millis(300), |picture| {
            shown = picture.unwrap_or_else(|| shown.clone());
        });
        let clock = player.position();
        assert!(clock >= Duration::from_millis(1490), "{codec:?} {clock:?}");
        assert!(clock - shown.at <= FRAME, "{codec:?}");

        // Seeking back while playing keeps playing.
        player.seek(Duration::from_millis(100));
        let picture = next_picture(&player);
        assert_eq!(colour(&picture), COLOURS[0], "{codec:?}");
        assert!(player.is_playing());
        hear(&player, Duration::from_millis(100), |_| {});
        let clock = player.position();
        assert!(clock >= Duration::from_millis(190), "{codec:?} {clock:?}");
        assert!(clock < Duration::from_millis(300), "{codec:?} {clock:?}");
    }
}

#[test]
fn playing_to_the_end_stops_at_the_videos_length() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    player.play();

    hear(&player, Duration::from_millis(2500), |_| {});

    assert!(player.ended());
    assert!(!player.is_playing());
    assert_eq!(player.position(), player.facts().length);

    // Playing again starts over.
    player.play();
    let picture = next_picture(&player);
    assert_eq!(picture.at, Duration::ZERO);
    assert!(player.is_playing());
}

#[test]
fn without_a_sound_device_the_time_that_passes_is_the_clock() {
    let (player, _file) = player(TestCodec::H264, None);
    let mut shown = next_picture(&player);
    player.play();
    let started = Instant::now();

    while started.elapsed() < Duration::from_millis(400) {
        shown = player.take_picture().unwrap_or(shown);
        std::thread::sleep(Duration::from_millis(2));
    }
    player.pause();

    let clock = player.position();
    assert!(clock >= Duration::from_millis(380), "{clock:?}");
    assert!(clock <= Duration::from_millis(700), "{clock:?}");
    assert!(shown.at > Duration::from_millis(250), "{:?}", shown.at);
}

#[test]
fn pictures_nobody_takes_do_not_pile_up() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    player.play();

    std::thread::sleep(Duration::from_millis(300));

    let waiting = player.readout().pictures_waiting;
    assert!((1..=8).contains(&waiting), "{waiting} pictures are waiting");
}
