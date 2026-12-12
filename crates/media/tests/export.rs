//! What an export is written with: key frames, every sound track, the
//! encoder, and the copy that encodes nothing. Each written file is
//! judged by its facts and by decoding it.

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use recorder_media::testing::{COLOURS, TestCodec, TestFile, TestVideo};
use recorder_media::{
    Codec, DecodeOptions, Decoded, EncodeSettings, EncodedSound, FileEncoder, Finished, FrameRate,
    Picture, SoundFormat, copy_parts,
};

const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 30);

/// Six seconds (red, green, blue, red, green, blue) with a key frame at
/// the start of every second and two sound tracks.
fn six_seconds() -> TestFile {
    TestVideo {
        seconds: 6,
        sound_tracks: 2,
        key_frame_every: Some(30),
        ..TestVideo::new(TestCodec::H264)
    }
    .make()
}

/// A file name for a test to write, removed when dropped.
struct Written(PathBuf);

impl Written {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join("recorder-media-tests");
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder.join(format!("{}-{name}.mp4", std::process::id())))
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn secs(from: u64, to: u64) -> Range<Duration> {
    Duration::from_secs(from)..Duration::from_secs(to)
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

/// Every picture of a file, in order.
fn pictures(file: &std::path::Path) -> Vec<Picture> {
    let mut decoder = recorder_media::open(file)
        .unwrap()
        .decoder(DecodeOptions::default())
        .unwrap();
    let mut pictures = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            pictures.push(picture);
        }
    }
    pictures
}

/// How many sample frames each sound track of a file holds, and how loud
/// its loudest sample is.
fn sound(file: &std::path::Path) -> Vec<(usize, f32)> {
    let media = recorder_media::open(file).unwrap();
    let formats: Vec<SoundFormat> = media
        .facts()
        .sound_tracks
        .iter()
        .map(|track| EncodedSound::of(track).format)
        .collect();
    let mut reader = media.sound_reader(&formats).unwrap();
    let mut tracks = vec![(0, 0f32); formats.len()];
    while let Some((track, sound)) = reader.next().unwrap() {
        tracks[track].0 += sound.samples.len() / usize::from(formats[track].channels);
        let peak = sound.samples.iter().fold(0f32, |l, s| l.max(s.abs()));
        tracks[track].1 = tracks[track].1.max(peak);
    }
    tracks
}

#[test]
fn a_videos_key_frames_are_found_without_decoding_it() {
    let file = six_seconds();
    let mut key_frames = recorder_media::open(file.path())
        .unwrap()
        .key_frames()
        .unwrap();
    let millis = Duration::from_millis;

    assert_eq!(key_frames.before(millis(0)), Some(millis(0)));
    assert_eq!(key_frames.before(millis(999)), Some(millis(0)));
    assert_eq!(key_frames.before(millis(1000)), Some(millis(1000)));
    assert_eq!(key_frames.before(millis(4700)), Some(millis(4000)));
    assert_eq!(key_frames.before(millis(60_000)), Some(millis(5000)));
}

#[test]
fn every_sound_track_is_read_in_one_pass() {
    let file = six_seconds();
    let media = recorder_media::open(file.path()).unwrap();
    let stereo = SoundFormat {
        sample_rate: 48_000,
        channels: 2,
    };
    let mono = SoundFormat {
        sample_rate: 48_000,
        channels: 1,
    };
    let mut reader = media.sound_reader(&[stereo, mono]).unwrap();

    let mut samples = [0usize; 2];
    let mut ends = [Duration::ZERO; 2];
    while let Some((track, sound)) = reader.next().unwrap() {
        assert!(
            sound.at.abs_diff(ends[track]) < Duration::from_millis(1),
            "track {track} at {:?} after {:?}",
            sound.at,
            ends[track]
        );
        let channels = [2, 1][track];
        samples[track] += sound.samples.len();
        ends[track] =
            sound.at + Duration::from_secs_f64((sound.samples.len() / channels) as f64 / 48_000.0);
    }
    // Six seconds each, give or take an AAC frame.
    assert!(
        samples[0].abs_diff(6 * 48_000 * 2) <= 2 * 1024,
        "{samples:?}"
    );
    assert!(samples[1].abs_diff(6 * 48_000) <= 1024, "{samples:?}");

    // After a seek every track starts where it was asked to.
    reader.seek(Duration::from_millis(2500)).unwrap();
    let mut started = [None; 2];
    while started.iter().any(Option::is_none) {
        let (track, sound) = reader.next().unwrap().expect("more sound");
        started[track].get_or_insert(sound.at);
    }
    assert_eq!(started, [Some(Duration::from_millis(2500)); 2]);
}

#[test]
fn frames_and_sound_are_encoded_as_h264_with_aac() {
    let written = Written::new("encoded");
    let settings = EncodeSettings {
        sound: vec![
            EncodedSound {
                format: SoundFormat {
                    sample_rate: 48_000,
                    channels: 2,
                },
                title: Some("Game".into()),
            },
            EncodedSound {
                format: SoundFormat {
                    sample_rate: 44_100,
                    channels: 1,
                },
                title: Some("Microphone".into()),
            },
        ],
        ..EncodeSettings::new(320, 240, FrameRate::new(30, 1))
    };
    let mut encoder = FileEncoder::create(&written.0, &settings).unwrap();
    let flat = |[r, g, b]: [u8; 3]| [b, g, r, 255].repeat(320 * 240);
    let tone = |frames: usize, channels: usize, rate: f32| -> Vec<f32> {
        (0..frames * channels)
            .map(|n| ((n / channels) as f32 * 440.0 * std::f32::consts::TAU / rate).sin() * 0.5)
            .collect()
    };

    // Two seconds, a tenth at a time: red then blue.
    for tenth in 0..20 {
        encoder.write_sound(0, &tone(4800, 2, 48_000.0)).unwrap();
        encoder.write_sound(1, &tone(4410, 1, 44_100.0)).unwrap();
        for _ in 0..3 {
            let colour = if tenth < 10 { COLOURS[0] } else { COLOURS[2] };
            encoder.write_frame(&flat(colour)).unwrap();
        }
    }
    assert_eq!(encoder.sound_written(0), 96_000);
    assert!(!encoder.name().is_empty());
    encoder.finish().unwrap();

    let media = recorder_media::open(&written.0).unwrap();
    let facts = media.facts();
    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::H264);
    assert_eq!((picture.width, picture.height), (320, 240));
    assert_eq!(picture.frame_rate.per_second(), 30.0);
    assert!(facts.length.abs_diff(Duration::from_secs(2)) < Duration::from_millis(60));
    let tracks: Vec<_> = facts
        .sound_tracks
        .iter()
        .map(|t| {
            (
                t.codec.clone(),
                t.channels,
                t.sample_rate,
                t.title.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        tracks,
        [
            (Codec::Aac, 2, 48_000, Some("Game")),
            (Codec::Aac, 1, 44_100, Some("Microphone")),
        ]
    );
    let pictures = pictures(&written.0);
    assert_eq!(pictures.len(), 60);
    assert_eq!(colour(&pictures[0]), COLOURS[0]);
    assert_eq!(colour(&pictures[29]), COLOURS[0]);
    assert_eq!(colour(&pictures[30]), COLOURS[2]);
    assert_eq!(colour(&pictures[59]), COLOURS[2]);
    let sound = sound(&written.0);
    assert!(sound[0].0.abs_diff(96_000) <= 2048, "{sound:?}");
    assert!(sound[1].0.abs_diff(88_200) <= 2048, "{sound:?}");
    assert!(sound.iter().all(|(_, peak)| *peak > 0.3), "{sound:?}");
}

#[test]
fn a_frame_of_the_wrong_size_is_refused() {
    let written = Written::new("wrong-size");
    let settings = EncodeSettings::new(320, 240, FrameRate::new(30, 1));
    let mut encoder = FileEncoder::create(&written.0, &settings).unwrap();

    assert!(encoder.write_frame(&[0; 16]).is_err());
    assert!(encoder.write_sound(0, &[0.0; 16]).is_err());
}

#[test]
fn parts_on_key_frames_are_copied_into_a_whole_video() {
    let file = six_seconds();
    let written = Written::new("copied");
    let mut progress = Vec::new();

    // The green second, then the green and the blue at the end.
    let finished = copy_parts(
        file.path(),
        &written.0,
        &[secs(1, 2), secs(4, 6)],
        &mut |done| progress.push(done),
        &|| false,
    )
    .unwrap();

    assert_eq!(finished, Finished::Whole);
    let facts = recorder_media::open(&written.0).unwrap().facts().clone();
    assert!(
        facts.length.abs_diff(Duration::from_secs(3)) < Duration::from_millis(60),
        "{:?}",
        facts.length
    );
    assert_eq!(facts.picture.as_ref().unwrap().codec, Codec::H264);
    assert_eq!(facts.sound_tracks.len(), 2);
    let pictures = pictures(&written.0);
    assert_eq!(pictures.len(), 90);
    for (number, picture) in pictures.iter().enumerate() {
        let expected = if number < 60 { COLOURS[1] } else { COLOURS[2] };
        assert_eq!(colour(picture), expected, "picture {number}");
        assert!(
            picture.starts.abs_diff(FRAME * number as u32) < Duration::from_millis(1),
            "picture {number} starts at {:?}",
            picture.starts
        );
    }
    // Three seconds of each sound track, give or take a packet a cut.
    for (frames, peak) in sound(&written.0) {
        assert!(frames.abs_diff(3 * 48_000) <= 4 * 1024, "{frames} frames");
        assert!(peak > 0.05);
    }
    assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
    assert_eq!(progress.last(), Some(&1.0));
}

#[test]
fn a_copy_of_the_whole_video_has_every_picture() {
    let file = six_seconds();
    let written = Written::new("copied-whole");

    copy_parts(file.path(), &written.0, &[secs(0, 6)], &mut |_| {}, &|| {
        false
    })
    .unwrap();

    assert_eq!(pictures(&written.0).len(), 180);
    // Nothing was encoded again: the copy's picture is as big as the
    // source's, to the byte.
    let size = |path: &std::path::Path| std::fs::metadata(path).unwrap().len();
    assert!(size(&written.0).abs_diff(size(file.path())) < 2048);
}

#[test]
fn a_copy_told_to_stop_says_it_is_not_whole() {
    let file = six_seconds();
    let written = Written::new("copy-stopped");

    let finished = copy_parts(file.path(), &written.0, &[secs(0, 6)], &mut |_| {}, &|| {
        true
    })
    .unwrap();

    assert_eq!(finished, Finished::Stopped);
}
