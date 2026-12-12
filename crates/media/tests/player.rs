//! Playing a video: the picture follows the sound clock.
//!
//! No sound device is opened here. The test stands in for one by asking
//! the player's sound feed for samples, as a device's callback does.

use std::time::{Duration, Instant};

use recorder_media::testing::{COLOURS, TestCodec, TestFile, TestVideo};
use recorder_media::{Direction, Picture, Player, PlayerOptions, SoundFormat};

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
    hear_timed(player, time, |_, picture| each(picture));
}

/// As [`hear`], and hands `each` the clock as it was just before the
/// picture was taken too. The clock moves on with the time that passes
/// after the sound handed out, so one read after the picture is taken is
/// later by however long a busy test machine paused the test.
fn hear_timed(player: &Player, time: Duration, mut each: impl FnMut(Duration, Option<Picture>)) {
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
        let clock = player.position();
        each(clock, player.take_picture());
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
    hear_timed(&player, Duration::from_millis(1500), |clock, picture| {
        shown = picture.unwrap_or_else(|| shown.clone());
        // The picture is the newest the clock had reached when it was
        // taken, which was at `clock` or a little after.
        let after = player.position();
        assert!(shown.at <= after, "{:?} shown at {after:?}", shown.at);
        assert!(
            clock.saturating_sub(shown.at) <= FRAME,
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

/// Which picture of a 30-a-second video this is, counted from 0.
fn number(picture: &Picture) -> u64 {
    (picture.starts.as_secs_f64() * 30.0).round() as u64
}

#[test]
fn at_double_speed_the_clock_moves_two_seconds_for_each_one_heard() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    let mut shown = next_picture(&player);
    player.set_speed(2.0);
    player.play();

    hear(&player, Duration::from_millis(600), |picture| {
        shown = picture.unwrap_or_else(|| shown.clone());
    });

    assert_eq!(player.speed(), 2.0);
    let clock = player.position();
    assert!(clock >= Duration::from_millis(1180), "{clock:?}");
    assert!(clock <= Duration::from_millis(1220), "{clock:?}");
    assert_eq!(colour(&shown), COLOURS[1]);
    assert!(clock - shown.at <= FRAME * 2, "{:?} at {clock:?}", shown.at);
}

#[test]
fn at_half_speed_the_clock_moves_half_a_second_for_each_one_heard() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    player.set_speed(0.5);
    player.play();
    let feed = player.sound_feed();
    let mut loudest = 0f32;

    let mut chunk = [0f32; 480 * 2];
    for _ in 0..100 {
        until("decoded ahead", || player.readout().pictures_waiting >= 2);
        feed.fill(&mut chunk, Duration::ZERO);
        loudest = chunk.iter().fold(loudest, |l, s| l.max(s.abs()));
        player.take_picture();
    }

    let clock = player.position();
    assert!(clock >= Duration::from_millis(490), "{clock:?}");
    assert!(clock <= Duration::from_millis(510), "{clock:?}");
    assert!(loudest > 0.05, "the tone should be heard, peak {loudest}");
}

#[test]
fn the_speed_changes_the_clock_without_a_sound_device_too() {
    let (player, _file) = player(TestCodec::H264, None);
    next_picture(&player);
    player.set_speed(0.25);
    player.play();
    let started = Instant::now();

    while started.elapsed() < Duration::from_millis(400) {
        player.take_picture();
        std::thread::sleep(Duration::from_millis(2));
    }
    player.pause();

    let clock = player.position();
    assert!(clock >= Duration::from_millis(90), "{clock:?}");
    assert!(clock <= Duration::from_millis(200), "{clock:?}");
}

#[test]
fn a_looping_video_starts_over_at_its_end_and_keeps_playing() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    player.set_looping(true);
    player.play();
    let mut colours = Vec::new();

    hear(&player, Duration::from_millis(2600), |picture| {
        if let Some(picture) = picture {
            colours.push(colour(&picture));
        }
    });

    assert!(player.is_playing());
    assert!(!player.ended());
    let clock = player.position();
    assert!(clock < Duration::from_millis(1000), "{clock:?}");
    // Red and green of the first time round, then red again.
    colours.dedup();
    assert_eq!(colours, [COLOURS[0], COLOURS[1], COLOURS[0]]);
}

#[test]
fn a_step_moves_exactly_one_picture_and_pauses() {
    for codec in [TestCodec::H264, TestCodec::Hevc, TestCodec::Av1] {
        let (player, _file) = player(codec, Some(FORMAT));
        let mut shown = next_picture(&player);
        player.play();
        hear(&player, Duration::from_millis(500), |picture| {
            shown = picture.unwrap_or_else(|| shown.clone());
        });
        let playing = number(&shown);
        assert!(playing >= 13, "{codec:?} played to picture {playing}");

        // Forwards, one at a time.
        for steps in 1..=3 {
            player.step(Direction::Forward);
            assert!(!player.is_playing(), "{codec:?}");
            let picture = next_picture(&player);
            assert_eq!(number(&picture), playing + steps, "{codec:?}");
            assert_eq!(player.position(), picture.at, "{codec:?}");
        }
        // And back past where it was paused.
        for steps in 1..=5 {
            player.step(Direction::Back);
            let picture = next_picture(&player);
            assert_eq!(number(&picture), playing + 3 - steps, "{codec:?}");
            assert!(!player.is_playing(), "{codec:?}");
        }
        // Forwards again from a picture a step back gave.
        player.step(Direction::Forward);
        assert_eq!(number(&next_picture(&player)), playing - 1, "{codec:?}");
    }
}

#[test]
fn steps_taken_faster_than_pictures_are_shown_each_count() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    until("decoded ahead", || player.readout().pictures_waiting >= 4);

    player.step(Direction::Forward);
    player.step(Direction::Forward);
    player.step(Direction::Forward);

    assert_eq!(number(&next_picture(&player)), 3);

    player.step(Direction::Back);
    player.step(Direction::Back);

    assert_eq!(number(&next_picture(&player)), 1);
}

#[test]
fn a_step_stops_at_the_first_and_the_last_picture() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);

    player.step(Direction::Back);
    assert!(!player.picture_due());

    player.seek(player.facts().length);
    let last = next_picture(&player);
    assert_eq!(number(&last), 59);
    until("decoded to the end", || player.decoded_to_the_end());
    player.step(Direction::Forward);
    std::thread::sleep(Duration::from_millis(50));
    assert!(player.take_picture().is_none());

    player.step(Direction::Back);
    assert_eq!(number(&next_picture(&player)), 58);
}

#[test]
fn sound_resumes_in_step_with_the_picture_after_a_step() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    until("decoded ahead", || player.readout().pictures_waiting >= 4);
    player.step(Direction::Forward);
    let stepped_to = next_picture(&player).at;

    player.play();
    hear(&player, Duration::from_millis(100), |_| {});

    let clock = player.position();
    // The clock is at most the last ten milliseconds handed over behind.
    let expected = stepped_to + Duration::from_millis(100);
    assert!(clock + Duration::from_millis(11) >= expected, "{clock:?}");
    assert!(clock <= expected + Duration::from_millis(1), "{clock:?}");
}

/// The loudest sample the device is handed in a tenth of a second.
fn peak(player: &Player) -> f32 {
    let feed = player.sound_feed();
    let mut heard = [0f32; 4800 * 2];
    until("buffered sound", || player.readout().pictures_waiting >= 2);
    feed.fill(&mut heard, Duration::ZERO);
    heard.iter().fold(0f32, |l, s| l.max(s.abs()))
}

#[test]
fn the_volume_scales_what_the_device_is_handed() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    player.play();
    let full = peak(&player);

    player.set_volume(0.5);
    let half = peak(&player);

    // Half way on the slider is a quarter of the signal: the ear hears
    // loudness as a power of it.
    assert!(full > 0.05, "peak {full}");
    assert!((half / full - 0.25).abs() < 0.02, "{half} of {full}");
    assert_eq!(player.volume(), 0.5);
}

#[test]
fn a_muted_video_is_silent_and_still_plays() {
    let (player, _file) = player(TestCodec::H264, Some(FORMAT));
    next_picture(&player);
    player.set_muted(true);
    player.play();

    assert_eq!(peak(&player), 0.0);
    assert!(player.is_muted());

    player.set_muted(false);
    assert!(peak(&player) > 0.05);
    // The muted tenth of a second went by like any other.
    let clock = player.position();
    assert!(clock >= Duration::from_millis(100), "{clock:?}");
}

// The renderer's place in playback (#60).

#[test]
fn every_picture_passes_through_the_finish_and_keeps_its_time() {
    let file = TestVideo::new(TestCodec::H264).make();
    // Stands in for the renderer: every picture comes out blue, and with
    // a time that is not its own.
    let finish = |mut picture: Picture| {
        for pixel in picture.bgra.as_chunks_mut::<4>().0 {
            *pixel = [255, 0, 0, 255];
        }
        picture.at = Duration::from_secs(99);
        picture
    };
    let player =
        Player::open_through(file.path(), PlayerOptions::default(), Box::new(finish)).unwrap();

    let first = next_picture(&player);
    player.seek(Duration::from_millis(1500));
    let later = next_picture(&player);

    assert_eq!(colour(&first), [0, 0, 255]);
    assert_eq!(first.at, Duration::ZERO);
    assert_eq!(colour(&later), [0, 0, 255]);
    assert_eq!(later.at, Duration::from_millis(1500));
}
