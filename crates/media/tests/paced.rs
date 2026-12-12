//! Decoding and playing the pieces of a video each at its own pace:
//! faster, slower, backwards, and as one picture that stays.

use std::ops::Range;
use std::time::{Duration, Instant};

use recorder_media::testing::{COLOURS, TestCodec, TestFile, TestVideo};
use recorder_media::{
    DecodeOptions, Decoded, Pace, PacedDecoder, PacedSound, Picture, Piece, Player, PlayerOptions,
    Sound, SoundFormat,
};

const FORMAT: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);
const RED: [u8; 3] = COLOURS[0];
const GREEN: [u8; 3] = COLOURS[1];
const BLUE: [u8; 3] = COLOURS[2];

fn millis(from: u64, to: u64) -> Range<Duration> {
    Duration::from_millis(from)..Duration::from_millis(to)
}

/// Six seconds: red, green, blue, red, green, blue, with a 440 Hz tone.
fn six_seconds() -> TestFile {
    TestVideo {
        seconds: 6,
        ..TestVideo::new(TestCodec::H264)
    }
    .make()
}

/// The stretch `from..to` of the file, in milliseconds, at `speed`.
fn at_speed(from: u64, to: u64, speed: f64) -> Piece {
    Piece {
        source: millis(from, to),
        length: Duration::from_millis(to - from).div_f64(speed),
        pace: Pace::Forward {
            from: speed,
            to: speed,
        },
    }
}

fn backwards(from: u64, to: u64, speed: f64) -> Piece {
    Piece {
        pace: Pace::Backward,
        ..at_speed(from, to, speed)
    }
}

/// The picture on show at `at` milliseconds of the file, for `length`.
fn hold(at: u64, length: u64) -> Piece {
    Piece {
        source: millis(at, at),
        length: Duration::from_millis(length),
        pace: Pace::Hold,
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

fn close(a: Duration, b: Duration) -> bool {
    a.abs_diff(b) < Duration::from_millis(1)
}

fn open(file: &TestFile, pieces: Vec<Piece>) -> PacedDecoder {
    PacedDecoder::open(file.path(), DecodeOptions::default(), pieces).unwrap()
}

/// Everything a decoder gives from where it is: its pictures, and its
/// sound as one run of samples, checked to come with nothing missing
/// from `sound_from` on.
fn all(decoder: &mut PacedDecoder, sound_from: Duration) -> (Vec<Picture>, Vec<f32>) {
    let (mut pictures, mut samples) = (Vec::new(), Vec::new());
    let mut sound_ends = sound_from;
    while let Some(decoded) = decoder.next().unwrap() {
        match decoded {
            Decoded::Picture(picture) => pictures.push(picture),
            Decoded::Sound(sound) => {
                assert!(
                    sound.at.abs_diff(sound_ends) < Duration::from_micros(50),
                    "sound at {:?} after sound that ended at {sound_ends:?}",
                    sound.at
                );
                samples.extend(&sound.samples);
                let frames = (samples.len() / 2) as f64;
                sound_ends = sound_from + Duration::from_secs_f64(frames / 48_000.0);
            }
        }
    }
    (pictures, samples)
}

/// The time each picture first shows, checked to be `apart` from the one
/// before it, the first at `from`.
fn evenly_apart(pictures: &[Picture], from: Duration, apart: Duration) {
    for (number, picture) in pictures.iter().enumerate() {
        let expected = from + apart * number as u32;
        assert!(
            close(picture.starts, expected),
            "picture {number} starts at {:?}, not {expected:?}",
            picture.starts
        );
        assert_eq!(picture.at, picture.starts, "picture {number}");
    }
}

/// How many times a second the left channel swings upwards through zero.
fn pitch(samples: &[f32]) -> f64 {
    let left: Vec<f32> = samples
        .as_chunks::<2>()
        .0
        .iter()
        .map(|frame| frame[0])
        .collect();
    let crossings = left
        .windows(2)
        .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
        .count();
    crossings as f64 * 48_000.0 / left.len() as f64
}

fn loudest(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |most, sample| most.max(sample.abs()))
}

/// The samples between two times of the result, in milliseconds.
fn between(samples: &[f32], from: usize, to: usize) -> &[f32] {
    &samples[from * 48 * 2..to * 48 * 2]
}

fn with_sound() -> DecodeOptions {
    DecodeOptions {
        sound: Some(FORMAT),
        ..DecodeOptions::default()
    }
}

#[test]
fn pieces_as_recorded_come_out_as_the_parts_of_the_video_do() {
    let file = six_seconds();
    let pieces = vec![
        Piece::as_it_is(millis(500, 1000)),
        Piece::as_it_is(millis(2000, 3000)),
        Piece::as_it_is(millis(4000, 4500)),
    ];
    let mut decoder = PacedDecoder::open(file.path(), with_sound(), pieces).unwrap();

    assert_eq!(decoder.facts().length, Duration::from_secs(2));
    let (pictures, sound) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 60);
    evenly_apart(&pictures, Duration::ZERO, FRAME);
    assert!(pictures[..15].iter().all(|p| colour(p) == RED));
    assert!(pictures[15..45].iter().all(|p| colour(p) == BLUE));
    assert!(pictures[45..].iter().all(|p| colour(p) == GREEN));
    // Exactly two seconds of sound, and the tone all the way.
    assert_eq!(sound.len(), 96_000 * 2);
    assert!((pitch(&sound) - 440.0).abs() < 5.0, "{}", pitch(&sound));
}

#[test]
fn a_piece_at_twice_the_speed_shows_its_pictures_in_half_the_time() {
    let file = six_seconds();
    let mut decoder = open(
        &file,
        vec![at_speed(0, 2000, 2.0), at_speed(2000, 3000, 1.0)],
    );

    assert_eq!(decoder.facts().length, Duration::from_secs(2));
    let (pictures, _) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 90);
    evenly_apart(&pictures[..60], Duration::ZERO, FRAME / 2);
    evenly_apart(&pictures[60..], Duration::from_secs(1), FRAME);
    assert!(pictures[..30].iter().all(|p| colour(p) == RED));
    assert!(pictures[30..60].iter().all(|p| colour(p) == GREEN));
    assert!(pictures[60..].iter().all(|p| colour(p) == BLUE));
}

#[test]
fn a_piece_at_a_quarter_of_the_speed_keeps_each_picture_four_times_as_long() {
    let file = six_seconds();
    let mut decoder = open(&file, vec![at_speed(1500, 2500, 0.25)]);

    assert_eq!(decoder.facts().length, Duration::from_secs(4));
    let (pictures, _) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 30);
    evenly_apart(&pictures, Duration::ZERO, FRAME * 4);
    assert!(pictures[..15].iter().all(|p| colour(p) == GREEN));
    assert!(pictures[15..].iter().all(|p| colour(p) == BLUE));
}

#[test]
fn sound_keeps_its_pitch_at_any_speed_and_lasts_as_long_as_the_piece() {
    let file = six_seconds();

    for speed in [0.25, 0.5, 1.5, 2.0, 4.0] {
        let pieces = vec![at_speed(1000, 3000, speed)];
        let mut decoder = PacedDecoder::open(file.path(), with_sound(), pieces).unwrap();

        let (_, sound) = all(&mut decoder, Duration::ZERO);

        let frames = (2.0 / speed * 48_000.0_f64).round() as usize;
        assert_eq!(sound.len(), frames * 2, "at {speed}");
        // Away from the ends: the file's tone fades in at a seek.
        let middle = &sound[sound.len() / 8..sound.len() * 7 / 8];
        assert!(
            (pitch(middle) - 440.0).abs() < 8.0,
            "at {speed} the tone is {} Hz",
            pitch(middle)
        );
        assert!(loudest(middle) > 0.05, "at {speed}");
    }
}

#[test]
fn a_hold_is_one_picture_that_stays_in_silence_and_then_the_video_goes_on() {
    let file = six_seconds();
    // The first second and a half, two seconds on the green picture
    // then on show, and half a second more.
    let pieces = vec![
        Piece::as_it_is(millis(0, 1500)),
        hold(1500, 2000),
        Piece::as_it_is(millis(1500, 2000)),
    ];
    let mut decoder = PacedDecoder::open(file.path(), with_sound(), pieces).unwrap();

    assert_eq!(decoder.facts().length, Duration::from_secs(4));
    let (pictures, sound) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 45 + 1 + 15);
    evenly_apart(&pictures[..45], Duration::ZERO, FRAME);
    assert!(close(pictures[45].starts, Duration::from_millis(1500)));
    assert_eq!(colour(&pictures[45]), GREEN);
    evenly_apart(&pictures[46..], Duration::from_millis(3500), FRAME);
    assert!(pictures[46..].iter().all(|p| colour(p) == GREEN));
    // Tone, two seconds of nothing, tone.
    assert_eq!(sound.len(), 4 * 96_000);
    assert!(loudest(between(&sound, 200, 1400)) > 0.05);
    assert_eq!(loudest(between(&sound, 1500, 3500)), 0.0);
    assert!(loudest(between(&sound, 3600, 3900)) > 0.05);
}

#[test]
fn a_hold_at_the_end_of_the_file_is_of_its_last_picture() {
    let file = six_seconds();
    let mut decoder = open(&file, vec![hold(6000, 1000)]);

    let (pictures, _) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 1);
    assert_eq!(colour(&pictures[0]), BLUE);
}

#[test]
fn a_piece_played_backwards_shows_its_pictures_last_first_in_silence() {
    let file = six_seconds();
    // Red, then blue-green-red backwards, then the second red.
    let pieces = vec![
        Piece::as_it_is(millis(0, 1000)),
        backwards(0, 3000, 1.0),
        Piece::as_it_is(millis(3000, 4000)),
    ];
    let mut decoder = PacedDecoder::open(file.path(), with_sound(), pieces).unwrap();

    assert_eq!(decoder.facts().length, Duration::from_secs(5));
    let (pictures, sound) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 150);
    evenly_apart(&pictures, Duration::ZERO, FRAME);
    let shown: Vec<[u8; 3]> = pictures.iter().map(colour).collect();
    assert!(shown[..30].iter().all(|c| *c == RED));
    assert!(shown[30..60].iter().all(|c| *c == BLUE));
    assert!(shown[60..90].iter().all(|c| *c == GREEN));
    assert!(shown[90..].iter().all(|c| *c == RED));
    assert_eq!(sound.len(), 5 * 96_000);
    assert!(loudest(between(&sound, 200, 900)) > 0.05);
    assert_eq!(loudest(between(&sound, 1000, 4000)), 0.0);
    assert!(loudest(between(&sound, 4200, 4900)) > 0.05);
}

#[test]
fn a_long_piece_played_backwards_is_decoded_a_stretch_at_a_time() {
    // Six seconds is more than is decoded at once: every picture still
    // shows exactly once, the last first.
    let file = six_seconds();
    let mut decoder = open(&file, vec![backwards(0, 6000, 2.0)]);

    assert_eq!(decoder.facts().length, Duration::from_secs(3));
    let (pictures, _) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 180);
    evenly_apart(&pictures, Duration::ZERO, FRAME / 2);
    for (second, expected) in [BLUE, GREEN, RED, BLUE, GREEN, RED].iter().enumerate() {
        let shown = &pictures[second * 30..(second + 1) * 30];
        assert!(shown.iter().all(|p| colour(p) == *expected), "{second}");
    }
}

#[test]
fn a_speed_that_eases_from_one_to_another_runs_through_every_picture_once() {
    let file = six_seconds();
    // Two seconds of the file going from the recorded speed to three
    // times it: at a mean of twice the speed, they last one second.
    let eased = Piece {
        source: millis(1000, 3000),
        length: Duration::from_secs(1),
        pace: Pace::Forward { from: 1.0, to: 3.0 },
    };
    let pieces = vec![at_speed(0, 1000, 1.0), eased, at_speed(3000, 4000, 3.0)];
    let mut decoder = PacedDecoder::open(file.path(), with_sound(), pieces).unwrap();

    let (pictures, sound) = all(&mut decoder, Duration::ZERO);

    assert_eq!(pictures.len(), 120);
    let gaps: Vec<Duration> = pictures
        .windows(2)
        .map(|pair| pair[1].starts - pair[0].starts)
        .collect();
    // As recorded, then closer and closer together, then a third apart.
    assert!(close(gaps[10], FRAME));
    assert!(gaps[30..88].windows(2).all(|pair| pair[1] <= pair[0]));
    assert!(
        gaps[31] > gaps[87] * 2,
        "{:?} then {:?}",
        gaps[31],
        gaps[87]
    );
    assert!(close(gaps[100], FRAME / 3));
    assert!(close(pictures[90].starts, Duration::from_secs(2)));
    // The second of the file that plays half-way through the ease: at
    // 1.5 s the speed is 2, and 0.75 s of the file has gone by.
    let half_way = pictures
        .iter()
        .rfind(|picture| picture.starts <= Duration::from_millis(1500))
        .unwrap();
    assert_eq!(colour(half_way), GREEN);
    let quarter_past = pictures
        .iter()
        .rfind(|picture| picture.starts <= Duration::from_millis(1700))
        .unwrap();
    assert_eq!(colour(quarter_past), BLUE);
    // The sound is as long as the result and keeps its pitch throughout.
    let seconds = 1.0 + 1.0 + 1.0 / 3.0;
    assert_eq!(sound.len(), (seconds * 48_000.0_f64).round() as usize * 2);
    assert!((pitch(between(&sound, 1100, 1900)) - 440.0).abs() < 8.0);
}

#[test]
fn a_seek_is_to_a_time_in_the_result() {
    let file = six_seconds();
    // 0 to 1 s: red and green at twice the speed. 1 to 3 s: a hold on
    // blue. 3 to 6 s: blue, green, red backwards. 6 to 8 s: the second
    // red at half speed.
    let pieces = vec![
        at_speed(0, 2000, 2.0),
        hold(2000, 2000),
        backwards(0, 3000, 1.0),
        at_speed(3000, 4000, 0.5),
    ];
    let mut decoder = PacedDecoder::open(file.path(), with_sound(), pieces).unwrap();
    let mut at = |millis: u64| {
        let time = Duration::from_millis(millis);
        decoder.seek(time).unwrap();
        loop {
            match decoder.next().unwrap().expect("a picture") {
                Decoded::Picture(picture) => {
                    assert_eq!(picture.at, time);
                    assert!(picture.starts <= time && time - picture.starts < FRAME * 61);
                    return colour(&picture);
                }
                Decoded::Sound(Sound { at, .. }) => assert!(at >= time),
            }
        }
    };

    assert_eq!(at(250), RED);
    assert_eq!(at(750), GREEN);
    assert_eq!(at(1000), BLUE);
    assert_eq!(at(2900), BLUE);
    assert_eq!(at(3100), BLUE);
    assert_eq!(at(4500), GREEN);
    assert_eq!(at(5990), RED);
    assert_eq!(at(7000), RED);
    assert_eq!(at(3999), BLUE);
    assert_eq!(at(4000), GREEN);
}

#[test]
fn after_a_seek_the_rest_of_the_result_follows() {
    let file = six_seconds();
    let pieces = vec![
        at_speed(0, 2000, 2.0),
        hold(2000, 2000),
        backwards(0, 3000, 1.0),
        at_speed(3000, 4000, 0.5),
    ];
    let mut decoder = PacedDecoder::open(file.path(), with_sound(), pieces).unwrap();

    // Into the hold: its picture, then everything after it.
    decoder.seek(Duration::from_millis(2500)).unwrap();
    let (pictures, sound) = all(&mut decoder, Duration::from_millis(2500));

    assert_eq!(pictures.len(), 1 + 90 + 30);
    assert_eq!(pictures[0].at, Duration::from_millis(2500));
    evenly_apart(&pictures[1..91], Duration::from_secs(3), FRAME);
    evenly_apart(&pictures[91..], Duration::from_secs(6), FRAME * 2);
    assert_eq!(sound.len(), (5.5 * 96_000.0) as usize);
    assert_eq!(loudest(between(&sound, 0, 3500)), 0.0);
    assert!(loudest(between(&sound, 3700, 5400)) > 0.05);

    // Into the piece played backwards: on from the picture on show.
    decoder.seek(Duration::from_millis(5500)).unwrap();
    let (pictures, _) = all(&mut decoder, Duration::from_millis(5500));
    assert_eq!(pictures.len(), 15 + 30);
    assert!(pictures[..15].iter().all(|p| colour(p) == RED));
    evenly_apart(&pictures[1..15], Duration::from_millis(5500) + FRAME, FRAME);
}

#[test]
fn every_sound_track_is_paced_alike_for_an_export() {
    let file = TestVideo {
        seconds: 4,
        sound_tracks: 2,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let media = recorder_media::open(file.path()).unwrap();
    let mono = SoundFormat {
        sample_rate: 48_000,
        channels: 1,
    };
    let formats = [FORMAT, mono];
    let pieces = [
        at_speed(0, 1000, 2.0),
        hold(1000, 500),
        backwards(1000, 2000, 1.0),
        at_speed(2000, 4000, 0.5),
    ];
    let reader = media.sound_reader(&formats).unwrap();
    let mut sound = PacedSound::new(reader, &formats, &pieces);

    assert_eq!(sound.length(), Duration::from_secs(6));
    let mut tracks = [Vec::new(), Vec::new()];
    while let Some((track, heard)) = sound.next().unwrap() {
        let frames = tracks[track].len() / usize::from(formats[track].channels);
        let expected = Duration::from_secs_f64(frames as f64 / 48_000.0);
        assert!(heard.at.abs_diff(expected) < Duration::from_micros(50));
        tracks[track].extend(heard.samples);
    }

    // Six seconds each, to the frame: the first in stereo, the second
    // in mono, and the second track's tone twice as high as the first's.
    assert_eq!(tracks[0].len(), 6 * 96_000);
    assert_eq!(tracks[1].len(), 6 * 48_000);
    let first = &tracks[0][3 * 96_000..5 * 96_000];
    assert!((pitch(first) - 440.0).abs() < 8.0, "{}", pitch(first));
    let second: Vec<f32> = tracks[1][3 * 48_000..5 * 48_000]
        .iter()
        .flat_map(|sample| [*sample, 0.0])
        .collect();
    assert!((pitch(&second) - 880.0).abs() < 16.0, "{}", pitch(&second));
    for track in &tracks {
        let per_ms = track.len() / 6000;
        assert_eq!(loudest(&track[500 * per_ms..2000 * per_ms]), 0.0);
        assert!(loudest(&track[100 * per_ms..400 * per_ms]) > 0.05);
    }
}

#[test]
fn a_video_without_sound_or_pieces_that_play_nothing() {
    let silent = TestVideo {
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let mut decoder = PacedDecoder::open(
        silent.path(),
        with_sound(),
        vec![at_speed(0, 1000, 2.0), hold(1000, 500)],
    )
    .unwrap();
    let (pictures, sound) = all(&mut decoder, Duration::ZERO);
    assert_eq!(pictures.len(), 31);
    assert!(sound.is_empty());

    let nothing = vec![Piece::as_it_is(millis(500, 500)), hold(0, 0)];
    assert!(PacedDecoder::open(silent.path(), DecodeOptions::default(), nothing).is_err());
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_player_plays_the_pieces_by_the_sound_clock() {
    let file = six_seconds();
    let options = PlayerOptions {
        sound: Some(FORMAT),
        ..PlayerOptions::default()
    };
    // Red at twice the speed, a hold on it for half a second, the green
    // second backwards, and blue at half the speed: 0.5 + 0.5 + 1 + 1 s.
    let pieces = vec![
        at_speed(0, 1000, 2.0),
        hold(900, 500),
        backwards(1000, 2000, 1.0),
        at_speed(2000, 2500, 0.5),
    ];
    let player = Player::open_paced(file.path(), options, pieces, Box::new(|p| p)).unwrap();
    assert_eq!(player.facts().length, Duration::from_secs(3));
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
    for step in 0..295 {
        until("decoded ahead", || {
            player.readout().pictures_waiting >= 2 || player.decoded_to_the_end()
        });
        feed.fill(&mut chunk, Duration::ZERO);
        if let Some(picture) = player.take_picture() {
            shown = picture;
        }
        let clock = player.position();
        assert!(
            shown.at <= clock,
            "step {step}: {:?} at {clock:?}",
            shown.at
        );
        let expected = match clock.as_millis() {
            0..1000 => RED,
            1000..2000 => GREEN,
            _ => BLUE,
        };
        let on_a_change = [1000u64, 2000]
            .iter()
            .any(|change| clock.abs_diff(Duration::from_millis(*change)) <= FRAME);
        assert!(
            on_a_change || colour(&shown) == expected,
            "step {step}: {:?} at {clock:?}",
            colour(&shown)
        );
        // The tone is heard except in the hold and the piece backwards.
        let silent = chunk.iter().all(|sample| *sample == 0.0);
        match clock.as_millis() {
            100..450 | 2100..2900 => assert!(!silent, "step {step}: silence at {clock:?}"),
            600..1900 => assert!(silent, "step {step}: sound at {clock:?}"),
            _ => {}
        }
    }

    let clock = player.position();
    assert!(clock.abs_diff(Duration::from_millis(2950)) < Duration::from_millis(15));
}

#[test]
fn a_paused_player_steps_through_a_slowed_piece_one_picture_at_a_time() {
    let file = six_seconds();
    let pieces = vec![at_speed(0, 1000, 1.0), at_speed(1000, 2000, 0.5)];
    let player = Player::open_paced(
        file.path(),
        PlayerOptions::default(),
        pieces,
        Box::new(|p| p),
    )
    .unwrap();
    let next = |what: &str| {
        let mut shown = None;
        until(what, || {
            shown = player.take_picture();
            shown.is_some()
        });
        shown.unwrap()
    };

    player.seek(Duration::from_secs(1));
    let first_slow = next("showed a picture");
    assert_eq!(colour(&first_slow), GREEN);
    assert!(close(first_slow.starts, Duration::from_secs(1)));

    player.step(recorder_media::Direction::Back);
    let last_fast = next("stepped back");
    assert_eq!(colour(&last_fast), RED);
    assert!(close(last_fast.starts, Duration::from_secs(1) - FRAME));

    // And the end of the result is its last picture, twice as long.
    player.seek(Duration::from_secs(3));
    let last = next("showed the last picture");
    assert_eq!(colour(&last), GREEN);
    assert!(close(last.starts, Duration::from_secs(3) - FRAME * 2));
}
