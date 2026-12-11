//! Look back (#89): reading a recording while it is still being written.
//!
//! A recorder writes a recording in pieces, each whole by itself. The
//! tests here write a test video's pieces one at a time, as a recorder
//! does, while a decoder and a player read the same file.

use std::time::{Duration, Instant};

use recorder_media::testing::{BeingWritten, COLOURS, TestCodec, TestFile, TestVideo};
use recorder_media::{DecodeOptions, Decoded, Decoder, Picture, Player, PlayerOptions};

const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// A recording of `seconds` seconds, one piece a second, of which nothing
/// but the start is written yet.
fn recording(seconds: u32) -> (BeingWritten, TestFile) {
    let video = TestVideo {
        seconds,
        in_pieces: true,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    (BeingWritten::of(&video), video)
}

fn options() -> DecodeOptions {
    DecodeOptions {
        hardware: false,
        ..DecodeOptions::default()
    }
}

/// The second of the test video a picture came from, by its colour.
fn second_shown(picture: &Picture) -> usize {
    let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
    let (b, g, r) = (
        picture.bgra[middle],
        picture.bgra[middle + 1],
        picture.bgra[middle + 2],
    );
    COLOURS
        .iter()
        .position(|[red, green, blue]| {
            r.abs_diff(*red) < 60 && g.abs_diff(*green) < 60 && b.abs_diff(*blue) < 60
        })
        .unwrap_or_else(|| panic!("no test colour is ({r}, {g}, {b})"))
}

/// Every picture the decoder has until it reaches the end of what is
/// written.
fn pictures(decoder: &mut Decoder) -> Vec<Picture> {
    let mut pictures = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            pictures.push(picture);
        }
    }
    pictures
}

/// Whether `time` is `seconds` seconds, give or take what FFmpeg moves a
/// test video's pictures by to line them up with its sound.
fn about(time: Duration, seconds: u64) -> bool {
    time.abs_diff(Duration::from_secs(seconds)) < Duration::from_millis(50)
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_recording_is_read_while_it_is_written_piece_by_piece() {
    let (mut written, _video) = recording(4);
    assert_eq!(written.pieces(), 4, "one piece a second");
    written.write_up_to(1);
    let mut decoder = Decoder::follow(written.path(), options()).unwrap();
    assert!(about(decoder.written(), 1), "{:?}", decoder.written());

    let mut seen = pictures(&mut decoder);
    assert!(!seen.is_empty(), "the first piece can be watched at once");
    assert!(
        seen.iter()
            .all(|picture| picture.starts < decoder.written())
    );
    assert!(!decoder.grown().unwrap(), "nothing more is written");

    for piece in 2..=4 {
        // The recorder is in the middle of writing the next piece: what
        // there is of it is not read.
        written.write_half_a_piece();
        assert!(!decoder.grown().unwrap());
        assert!(pictures(&mut decoder).is_empty());
        assert!(about(decoder.written(), piece - 1));

        written.write_up_to(piece as usize);
        assert!(decoder.grown().unwrap(), "piece {piece} is whole");
        assert!(about(decoder.written(), piece), "{:?}", decoder.written());
        let more = pictures(&mut decoder);
        assert!(!more.is_empty(), "piece {piece} gave pictures");
        seen.extend(more);
    }

    // One picture after the other, none twice and none left out, each
    // showing the second it belongs to. The last few are still inside the
    // picture decoder, which waits for what comes after them.
    assert!(seen.len() > 100, "{} pictures", seen.len());
    for (index, picture) in seen.iter().enumerate() {
        if let Some(before) = index.checked_sub(1).map(|before| &seen[before]) {
            let apart = picture.starts.saturating_sub(before.starts);
            assert!(
                apart > FRAME / 2 && apart < FRAME * 2,
                "picture {index} comes {apart:?} after the one before"
            );
        }
        // Thirty pictures a second, a colour a second.
        assert_eq!(second_shown(picture), index / 30 % COLOURS.len(), "{index}");
    }
    // Reading wrote nothing.
    assert_eq!(written.on_disk(), written.as_made());
}

#[test]
fn a_seek_goes_back_into_what_was_written_and_forward_to_what_came_since() {
    let (mut written, _video) = recording(4);
    written.write_up_to(2);
    let mut decoder = Decoder::follow(written.path(), options()).unwrap();
    pictures(&mut decoder);

    decoder.seek(Duration::from_millis(500)).unwrap();
    let back = pictures(&mut decoder);
    assert_eq!(back[0].at, Duration::from_millis(500));
    assert_eq!(second_shown(&back[0]), 0);

    written.write_up_to(3);
    assert!(decoder.grown().unwrap());
    decoder.seek(Duration::from_millis(2500)).unwrap();
    let forward = pictures(&mut decoder);
    assert_eq!(forward[0].at, Duration::from_millis(2500));
    assert_eq!(second_shown(&forward[0]), 2);
}

#[test]
fn sound_is_read_from_a_recording_in_progress_too() {
    let (mut written, _video) = recording(2);
    written.write_up_to(2);
    let format = recorder_media::SoundFormat {
        sample_rate: 48_000,
        channels: 2,
    };
    let mut decoder = Decoder::follow(
        written.path(),
        DecodeOptions {
            sound: Some(format),
            ..options()
        },
    )
    .unwrap();

    let mut samples = 0;
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Sound(sound) = decoded {
            samples += sound.samples.len();
        }
    }

    // Two seconds of two channels, less what the sound decoder still holds.
    assert!(samples > 48_000 * 2 * 3 / 2, "{samples} samples");
}

#[test]
fn a_recording_with_no_whole_piece_yet_cannot_be_followed() {
    let (written, _video) = recording(2);

    let error = Decoder::follow(written.path(), options()).err().unwrap();

    assert!(error.to_string().contains("nothing"), "{error}");
}

#[test]
fn a_video_that_is_not_in_pieces_cannot_be_followed() {
    let video = TestVideo::new(TestCodec::H264).make();

    assert!(Decoder::follow(video.path(), options()).is_err());
}

#[test]
fn a_recording_made_whole_while_it_is_read_goes_on_playing_what_was_read() {
    // A recorder that stops makes a normal video of its pieces: an index
    // is written after the last piece.
    let (mut written, _video) = recording(3);
    written.write_up_to(2);
    let mut decoder = Decoder::follow(written.path(), options()).unwrap();
    pictures(&mut decoder);
    {
        use std::io::Write;
        let mut file = std::fs::File::options()
            .append(true)
            .open(written.path())
            .unwrap();
        let mut index = 24u32.to_be_bytes().to_vec();
        index.extend_from_slice(b"moov");
        index.extend_from_slice(&[0; 16]);
        file.write_all(&index).unwrap();
    }

    assert!(!decoder.grown().unwrap());
    assert!(about(decoder.written(), 2));
    decoder.seek(Duration::from_millis(1500)).unwrap();
    assert_eq!(second_shown(&pictures(&mut decoder)[0]), 1);
}

fn player(written: &BeingWritten) -> Player {
    let options = PlayerOptions {
        hardware: false,
        ..PlayerOptions::default()
    };
    Player::follow(written.path(), options, Box::new(|picture| picture)).unwrap()
}

#[test]
fn a_player_knows_how_much_is_written_as_the_recording_grows() {
    let (mut written, _video) = recording(4);
    written.write_up_to(1);
    let player = player(&written);
    assert!(player.is_following());
    assert!(about(player.length(), 1), "{:?}", player.length());

    // Paused, with nothing asked of it, it still learns of new pieces.
    written.write_up_to(3);
    until("saw the recording grow", || about(player.length(), 3));

    // And it can go to what was written since it opened.
    player.seek(Duration::from_millis(2500));
    let mut picture = None;
    until("showed a picture", || {
        picture = player.take_picture();
        picture.is_some()
    });
    assert_eq!(second_shown(&picture.unwrap()), 2);
}

#[test]
fn a_player_that_catches_up_waits_for_more_instead_of_ending() {
    let (mut written, _video) = recording(4);
    written.write_up_to(2);
    let player = player(&written);
    player.seek(Duration::from_millis(1800));
    player.play();

    // It runs into the end of what is written and stays there, playing.
    until("reached the end of what is written", || {
        let _ = player.take_picture();
        player.position() >= Duration::from_millis(1990)
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(about(player.length(), 2));
    assert_eq!(player.position(), player.length());
    assert!(player.is_playing());
    assert!(!player.ended());

    // More is written: it plays on from where it waited.
    written.write_up_to(4);
    let mut after = Vec::new();
    until("played what was written since", || {
        after.extend(player.take_picture());
        player.position() >= Duration::from_millis(2400)
    });
    // The first may be a picture from before the wait: the picture decoder
    // holds its last few until it sees what follows them.
    assert_eq!(second_shown(after.last().unwrap()), 2);
}

#[test]
fn a_whole_video_has_its_length_and_is_not_followed() {
    let video = TestVideo::new(TestCodec::H264).make();
    let player = Player::open(video.path(), PlayerOptions::default()).unwrap();

    assert!(!player.is_following());
    assert_eq!(player.length(), player.facts().length);
}
