//! Decoding and playing the parts of a video as one unbroken video.

use std::ops::Range;
use std::time::{Duration, Instant};

use recorder_media::testing::{COLOURS, TestCodec, TestFile, TestVideo};
use recorder_media::{
    DecodeOptions, Decoded, PartsDecoder, Picture, Player, PlayerOptions, SoundFormat,
};

const FORMAT: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);

fn millis(from: u64, to: u64) -> Range<Duration> {
    Duration::from_millis(from)..Duration::from_millis(to)
}

/// Six seconds: red, green, blue, red, green, blue.
fn six_seconds() -> TestFile {
    TestVideo {
        seconds: 6,
        ..TestVideo::new(TestCodec::H264)
    }
    .make()
}

/// The last half of the first red second, the blue third second, and the
/// first half of the green fifth: two seconds in all.
fn three_parts() -> Vec<Range<Duration>> {
    vec![millis(500, 1000), millis(2000, 3000), millis(4000, 4500)]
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

fn next_picture(decoder: &mut PartsDecoder) -> Option<Picture> {
    loop {
        match decoder.next().unwrap()? {
            Decoded::Picture(picture) => return Some(picture),
            Decoded::Sound(_) => {}
        }
    }
}

fn close(a: Duration, b: Duration) -> bool {
    a.abs_diff(b) < Duration::from_millis(1)
}

#[test]
fn the_parts_come_out_one_after_another_with_no_time_between() {
    let file = six_seconds();
    let options = DecodeOptions {
        sound: Some(FORMAT),
        ..DecodeOptions::default()
    };
    let mut decoder = PartsDecoder::open(file.path(), options, three_parts()).unwrap();

    assert_eq!(decoder.facts().length, Duration::from_secs(2));
    let mut pictures = Vec::new();
    let mut sound_frames = 0;
    let mut sound_ends = Duration::ZERO;
    while let Some(decoded) = decoder.next().unwrap() {
        match decoded {
            Decoded::Picture(picture) => pictures.push(picture),
            Decoded::Sound(sound) => {
                assert!(
                    close(sound.at, sound_ends),
                    "sound at {:?} after sound that ended at {sound_ends:?}",
                    sound.at
                );
                let frames = sound.samples.len() / 2;
                sound_frames += frames;
                sound_ends = sound.at + Duration::from_secs_f64(frames as f64 / 48_000.0);
            }
        }
    }

    assert_eq!(pictures.len(), 60);
    for (number, picture) in pictures.iter().enumerate() {
        let expected = FRAME * number as u32;
        assert!(
            close(picture.starts, expected),
            "picture {number} starts at {:?}",
            picture.starts
        );
        let shown = match number {
            0..15 => COLOURS[0],
            15..45 => COLOURS[2],
            _ => COLOURS[1],
        };
        assert_eq!(colour(picture), shown, "picture {number}");
    }
    // Two seconds of sound, give or take a sample at each cut.
    assert!(sound_frames.abs_diff(96_000) <= 6, "{sound_frames} frames");
}

#[test]
fn a_seek_is_to_a_time_in_the_result_not_in_the_source() {
    let file = six_seconds();
    let mut decoder =
        PartsDecoder::open(file.path(), DecodeOptions::default(), three_parts()).unwrap();
    let mut at = |time: Duration| {
        decoder.seek(time).unwrap();
        let picture = next_picture(&mut decoder).unwrap();
        (colour(&picture), picture.at)
    };

    assert_eq!(
        at(Duration::from_millis(1000)),
        (COLOURS[2], Duration::from_millis(1000))
    );
    assert_eq!(
        at(Duration::from_millis(250)),
        (COLOURS[0], Duration::from_millis(250))
    );
    assert_eq!(
        at(Duration::from_millis(1800)),
        (COLOURS[1], Duration::from_millis(1800))
    );
    // The last picture before a cut, and the first after it.
    assert_eq!(at(Duration::from_millis(499)).0, COLOURS[0]);
    assert_eq!(at(Duration::from_millis(500)).0, COLOURS[2]);
    assert_eq!(at(Duration::from_millis(1499)).0, COLOURS[2]);
    assert_eq!(at(Duration::from_millis(1500)).0, COLOURS[1]);
}

#[test]
fn after_a_seek_the_rest_of_the_result_follows() {
    let file = six_seconds();
    let mut decoder =
        PartsDecoder::open(file.path(), DecodeOptions::default(), three_parts()).unwrap();

    decoder.seek(Duration::from_millis(1400)).unwrap();
    let mut shown = Vec::new();
    while let Some(picture) = next_picture(&mut decoder) {
        shown.push(colour(&picture));
    }

    // Three more blue pictures, then the fifteen green ones.
    assert_eq!(shown.len(), 18);
    assert!(shown[..3].iter().all(|c| *c == COLOURS[2]));
    assert!(shown[3..].iter().all(|c| *c == COLOURS[1]));
}

#[test]
fn parts_that_follow_each_other_in_the_source_are_one_stretch() {
    let file = six_seconds();
    let parts = vec![millis(0, 700), millis(700, 2000)];
    let mut decoder = PartsDecoder::open(file.path(), DecodeOptions::default(), parts).unwrap();

    let mut pictures = 0;
    while next_picture(&mut decoder).is_some() {
        pictures += 1;
    }

    assert_eq!(pictures, 60);
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_player_plays_across_the_cuts_by_the_sound_clock() {
    let file = six_seconds();
    let options = PlayerOptions {
        sound: Some(FORMAT),
        ..PlayerOptions::default()
    };
    let player = Player::open_parts(file.path(), options, three_parts(), Box::new(|p| p)).unwrap();
    assert_eq!(player.facts().length, Duration::from_secs(2));
    let mut shown = None;
    until("showed a picture", || {
        shown = player.take_picture();
        shown.is_some()
    });
    let mut shown = shown.unwrap();
    player.play();

    // The test is the sound device: ten milliseconds at a go.
    let feed = player.sound_feed();
    let mut chunk = [0f32; 480 * 2];
    let mut silent_chunks = 0;
    for step in 0..195 {
        until("decoded ahead", || {
            player.readout().pictures_waiting >= 2 || player.decoded_to_the_end()
        });
        feed.fill(&mut chunk, Duration::ZERO);
        if chunk.iter().all(|sample| *sample == 0.0) {
            silent_chunks += 1;
        }
        if let Some(picture) = player.take_picture() {
            shown = picture;
        }
        let clock = player.position();
        assert!(
            shown.at <= clock && clock - shown.at <= FRAME,
            "step {step}: {:?} shown at {clock:?}",
            shown.at
        );
        let expected = match clock.as_millis() {
            0..500 => COLOURS[0],
            500..1500 => COLOURS[2],
            _ => COLOURS[1],
        };
        // On the cut itself either side's picture may be up.
        let on_a_cut = [500u64, 1500]
            .iter()
            .any(|cut| clock.abs_diff(Duration::from_millis(*cut)) <= FRAME);
        assert!(
            on_a_cut || colour(&shown) == expected,
            "step {step}: {:?} at {clock:?}",
            colour(&shown)
        );
    }

    // No picture was late and the tone never stopped: nothing paused at a
    // cut.
    assert_eq!(player.readout().dropped, 0);
    assert_eq!(silent_chunks, 0);
    let clock = player.position();
    assert!(clock.abs_diff(Duration::from_millis(1950)) < Duration::from_millis(15));
}

#[test]
fn a_paused_player_shows_the_exact_frame_on_each_side_of_a_cut() {
    let file = six_seconds();
    let player = Player::open_parts(
        file.path(),
        PlayerOptions::default(),
        three_parts(),
        Box::new(|p| p),
    )
    .unwrap();
    let picture_at = |time: Duration| {
        player.seek(time);
        let mut shown = None;
        until("showed a picture", || {
            shown = player.take_picture();
            shown.is_some()
        });
        shown.unwrap()
    };

    let first_after = picture_at(Duration::from_millis(500));
    assert_eq!(colour(&first_after), COLOURS[2]);
    assert!(close(first_after.starts, Duration::from_millis(500)));

    // One frame back from the first frame after a cut is the last before.
    player.step(recorder_media::Direction::Back);
    let mut last_before = None;
    until("stepped back", || {
        last_before = player.take_picture();
        last_before.is_some()
    });
    let last_before = last_before.unwrap();
    assert_eq!(colour(&last_before), COLOURS[0]);
    assert!(close(
        last_before.starts,
        Duration::from_millis(500) - FRAME
    ));

    // And the end of the result is its last frame.
    let last = picture_at(Duration::from_secs(2));
    assert_eq!(colour(&last), COLOURS[1]);
    assert!(close(last.starts, Duration::from_secs(2) - FRAME));
}
