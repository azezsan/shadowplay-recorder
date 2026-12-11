//! An edit's sound in its export (#70): levels, fades, added sounds and
//! joined clips, judged by measuring the tracks of the file written, and
//! compared with what the preview hears from the same edit.
//!
//! Each sound track of a test video is a steady tone of its own pitch, so
//! how loud a track is is how loud its pitch is.

mod common;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::renderer;
use recorder_core::edit::Edit;
use recorder_core::edit::sound::Level;
use recorder_media::testing::{COLOURS, TestCodec, TestSound, TestVideo};
use recorder_media::{DecodeOptions, Decoded, EditSound, SoundFormat};
use recorder_render::{Exported, export, sound_plan};
use tempfile::TempDir;

const FORMAT: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};
/// How loud a test video's tones are in stereo.
const TONE: f32 = 0.125 * std::f32::consts::FRAC_1_SQRT_2;
/// What AAC at 96 kbit/s a channel leaves of a tone's level, and more.
const SLACK: f32 = 0.012;

const MUTED: Level = Level {
    percent: 100,
    muted: true,
};

fn level(percent: u16) -> Level {
    Level {
        percent,
        muted: false,
    }
}

/// A folder with a four-second video with three sound tracks (a full mix
/// at 440 Hz, then 880 and 1320 Hz) and the edit of all of it.
fn recording() -> (TempDir, Edit) {
    let made = TestVideo {
        seconds: 4,
        sound_tracks: 3,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("Deadlock 2026-12-10 21-03-11.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    let edit = Edit::of(&video, Duration::from_secs(4));
    (folder, edit)
}

fn exported(edit: &Edit) -> PathBuf {
    match export(&renderer(), edit, &mut |_| {}, &|| false).unwrap() {
        Exported::Whole { file, copied } => {
            assert!(!copied, "an edit of its sound is encoded");
            file
        }
        Exported::Cancelled => panic!("nobody cancelled"),
    }
}

/// The left channel of every sound track of a file.
fn tracks(file: &Path) -> Vec<Vec<f32>> {
    let media = recorder_media::open(file).unwrap();
    let count = media.facts().sound_tracks.len();
    let mut reader = media.sound_reader(&vec![FORMAT; count]).unwrap();
    let mut tracks = vec![Vec::new(); count];
    while let Some((track, sound)) = reader.next().unwrap() {
        tracks[track].extend(sound.samples.iter().step_by(2));
    }
    tracks
}

/// The left channel of what the preview's mixer gives for `edit`.
fn previewed(edit: &Edit) -> Vec<f32> {
    let mut sound = EditSound::open(sound_plan(edit).unwrap(), FORMAT, 0).unwrap();
    let mut heard = Vec::new();
    while let Some(block) = sound.next().unwrap() {
        heard.extend(block.mix.iter().step_by(2));
    }
    heard
}

fn millis(from: u64, to: u64) -> Range<Duration> {
    Duration::from_millis(from)..Duration::from_millis(to)
}

/// How loud the pitch `hertz` is in `samples` between two times.
fn loudness(samples: &[f32], hertz: f64, during: Range<Duration>) -> f32 {
    let frame = |time: Duration| (time.as_secs_f64() * 48_000.0).round() as usize;
    let heard = &samples[frame(during.start)..frame(during.end).min(samples.len())];
    let turn = std::f64::consts::TAU * hertz / 48_000.0;
    let (mut real, mut imaginary) = (0.0, 0.0);
    for (place, sample) in heard.iter().enumerate() {
        real += f64::from(*sample) * (turn * place as f64).cos();
        imaginary += f64::from(*sample) * (turn * place as f64).sin();
    }
    (2.0 * real.hypot(imaginary) / heard.len() as f64) as f32
}

fn near(loudness: f32, expected: f32) -> bool {
    (loudness - expected).abs() < SLACK
}

/// The export and the preview, each heard at `hertz` over each of
/// `during`: they must agree with each other and with `expected`.
fn both_hear(export: &[f32], preview: &[f32], hertz: f64, during: Range<Duration>, expected: f32) {
    let (exported, previewed) = (
        loudness(export, hertz, during.clone()),
        loudness(preview, hertz, during.clone()),
    );
    assert!(
        near(exported, expected) && near(previewed, expected),
        "{hertz} Hz over {during:?}: exported {exported}, previewed {previewed}, expected {expected}"
    );
}

#[test]
fn the_levels_are_in_the_export_s_mix_and_in_each_track_as_in_the_preview() {
    let (_folder, mut edit) = recording();
    edit.set_level(&[], 1, MUTED);
    edit.set_level(&[], 2, level(150));

    let file = exported(&edit);

    let tracks = tracks(&file);
    assert_eq!(tracks.len(), 3, "the mix and each original track");
    let preview = previewed(&edit);
    let middle = millis(300, 3700);
    // The mix is made of the tracks now: no recorded mix, no second track.
    both_hear(&tracks[0], &preview, 440., middle.clone(), 0.);
    both_hear(&tracks[0], &preview, 880., middle.clone(), 0.);
    both_hear(&tracks[0], &preview, 1320., middle.clone(), TONE * 1.5);
    // Each track beside it, at its own level.
    assert!(near(loudness(&tracks[1], 880., middle.clone()), 0.));
    assert!(near(loudness(&tracks[2], 1320., middle), TONE * 1.5));
}

#[test]
fn a_part_s_own_levels_and_the_fades_are_in_the_export_as_in_the_preview() {
    let (_folder, mut edit) = recording();
    edit.split(2.0);
    edit.set_level(&[1], 0, level(50));
    edit.set_fades(1.0, 0.0);

    let file = exported(&edit);

    let preview = previewed(&edit);
    let mix = &tracks(&file)[0];
    both_hear(mix, &preview, 440., millis(450, 550), TONE * 0.5);
    both_hear(mix, &preview, 440., millis(1200, 1900), TONE);
    both_hear(mix, &preview, 440., millis(2100, 3800), TONE * 0.5);
}

#[test]
fn an_added_sound_is_in_the_export_s_mix_at_its_place_as_in_the_preview() {
    let (_folder, mut edit) = recording();
    let added = TestSound {
        hertz: 1000,
        seconds: 1,
    }
    .make();
    edit.split(1.0);
    edit.add_sound(added.path(), 2.0, 1.0);
    // The first second goes: the sound stays at 2 s of the edit.
    edit.delete(&[0]);

    let file = exported(&edit);

    let preview = previewed(&edit);
    let tracks = tracks(&file);
    both_hear(&tracks[0], &preview, 1000., millis(200, 1900), 0.);
    both_hear(&tracks[0], &preview, 1000., millis(2100, 2900), TONE);
    // The tracks beside the mix hold only what was recorded.
    assert!(near(loudness(&tracks[1], 1000., millis(2100, 2900)), 0.));
}

#[test]
fn a_joined_video_is_heard_and_seen_after_the_edit() {
    let (folder, mut edit) = recording();
    let other = TestVideo {
        seconds: 2,
        width: 160,
        height: 120,
        tone: 1000,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let joined = folder.path().join("other.mp4");
    std::fs::copy(other.path(), &joined).unwrap();
    edit.join(&joined, Duration::from_secs(2));

    let file = exported(&edit);

    let facts = recorder_media::open(&file).unwrap().facts().clone();
    assert!(facts.length.abs_diff(Duration::from_secs(6)) < Duration::from_millis(60));
    let picture = facts.picture.unwrap();
    assert_eq!((picture.width, picture.height), (320, 240));
    let preview = previewed(&edit);
    let tracks = tracks(&file);
    both_hear(&tracks[0], &preview, 440., millis(300, 3900), TONE);
    both_hear(&tracks[0], &preview, 1000., millis(4100, 5900), TONE);
    both_hear(&tracks[0], &preview, 440., millis(4100, 5900), 0.);
    // The joined clip's pictures, scaled to the edit's picture.
    let colours = colours_at(&file, &[500, 4500, 5500]);
    assert_eq!(colours, [COLOURS[0], COLOURS[0], COLOURS[1]]);
}

#[test]
fn a_joined_video_at_its_own_speed_and_level_is_heard_so_in_the_export_as_in_the_preview() {
    let (folder, mut edit) = recording();
    let other = TestVideo {
        seconds: 2,
        tone: 1000,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let joined = folder.path().join("other.mp4");
    std::fs::copy(other.path(), &joined).unwrap();
    edit.join(&joined, Duration::from_secs(2));
    assert!(edit.set_speed(&[1], 2.0));
    assert!(edit.set_level(&[1], 0, level(50)));

    let file = exported(&edit);

    let facts = recorder_media::open(&file).unwrap().facts().clone();
    assert!(facts.length.abs_diff(Duration::from_secs(5)) < Duration::from_millis(60));
    let preview = previewed(&edit);
    let tracks = tracks(&file);
    both_hear(&tracks[0], &preview, 440., millis(300, 3900), TONE);
    // At twice the speed its tone keeps its pitch, at half the level.
    both_hear(&tracks[0], &preview, 1000., millis(4100, 4900), TONE / 2.);
    // Its two seconds go by in one.
    let colours = colours_at(&file, &[4250, 4750]);
    assert_eq!(colours, [COLOURS[0], COLOURS[1]]);
}

#[test]
fn a_cut_in_the_export_does_not_click() {
    let (_folder, mut edit) = recording();
    edit.split(1.25);
    edit.split(2.5);
    edit.delete(&[1]);
    edit.set_level(&[], 1, MUTED);
    edit.set_level(&[], 2, MUTED);

    let file = exported(&edit);

    let mix = &tracks(&file)[0];
    let biggest = mix
        .windows(2)
        .skip(4800)
        .take(48_000)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    // 440 Hz steps by 0.0051 at most by itself; a cut on the sample, by
    // up to 0.18.
    assert!(biggest < 0.02, "{biggest}");
}

/// The colour in the middle of the picture on show at each time, in ms.
fn colours_at(file: &Path, times: &[u64]) -> Vec<[u8; 3]> {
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
    times
        .iter()
        .map(|time| {
            let at = Duration::from_millis(*time);
            let picture = pictures.iter().rfind(|p| p.starts <= at).unwrap();
            let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
            let nearest = |v: u8| if v > 128 { 255 } else { 0 };
            [
                nearest(picture.bgra[middle + 2]),
                nearest(picture.bgra[middle + 1]),
                nearest(picture.bgra[middle]),
            ]
        })
        .collect()
}

#[test]
fn a_transition_into_a_joined_video_stands_on_that_video_s_first_picture() {
    use recorder_core::edit::transition::{Kind, Transition};
    use recorder_media::testing::TestPicture;
    use recorder_render::{EditFrames, Size};

    let (folder, mut edit) = recording();
    let green = TestVideo {
        seconds: 2,
        shows: TestPicture::Flat([0, 255, 0]),
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let joined = folder.path().join("green.mp4");
    std::fs::copy(green.path(), &joined).unwrap();
    edit.join(&joined, Duration::from_secs(2));
    edit.transit(&[1], Some(Transition::new(Kind::Fade).lasting(1.2)));
    let mut frames = EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();

    // A third of the way through the fade, before the cut: the red end of
    // the recording, with a third of the joined video's first picture.
    let frame = frames
        .frame(Duration::from_millis(3800), Size::new(320, 240))
        .unwrap();

    let middle = ((frame.height / 2 * frame.width + frame.width / 2) * 4) as usize;
    let (red, green) = (frame.bgra[middle + 2], frame.bgra[middle + 1]);
    assert!(red > 140 && green > 50, "red {red}, green {green}");
}
