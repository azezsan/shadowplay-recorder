//! Exporting an edit: judged by the facts and the pictures of the file
//! that was written.

mod common;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::renderer;
use recorder_core::edit::Edit;
use recorder_media::testing::{COLOURS, TestCodec, TestVideo};
use recorder_media::{Codec, DecodeOptions, Decoded, Picture};
use recorder_render::{Exported, export};
use tempfile::TempDir;

/// A folder with one four-second video in it: red, green, blue, red, with
/// two sound tracks. `key_frames` puts a key frame at the start of every
/// second; without it only the first picture is one.
fn recording(key_frames: bool) -> (TempDir, PathBuf) {
    let made = TestVideo {
        seconds: 4,
        sound_tracks: 2,
        key_frame_every: key_frames.then_some(30),
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("Deadlock 2026-12-10 21-03-11.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    (folder, video)
}

fn whole(video: &Path) -> Edit {
    let length = recorder_media::open(video).unwrap().facts().length;
    Edit::of(video, length)
}

/// The edit of `video` that keeps only what plays between each pair of
/// times, in seconds.
fn keeping(video: &Path, kept: &[(f64, f64)]) -> Edit {
    let mut edit = whole(video);
    edit.parts = kept
        .iter()
        .map(|&(start, end)| recorder_core::edit::Part::new(start, end))
        .collect();
    edit
}

fn files_in(folder: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn colours(file: &Path) -> Vec<[u8; 3]> {
    let mut decoder = recorder_media::open(file)
        .unwrap()
        .decoder(DecodeOptions::default())
        .unwrap();
    let mut colours = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            colours.push(colour(&picture));
        }
    }
    colours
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

fn exported(edit: &Edit) -> (PathBuf, bool) {
    match export(&renderer(), edit, &mut |_| {}, &|| false).unwrap() {
        Exported::Whole { file, copied } => (file, copied),
        Exported::Cancelled => panic!("nobody cancelled"),
    }
}

#[test]
fn a_cut_edit_is_drawn_and_encoded_beside_its_source() {
    let (folder, video) = recording(false);
    // The second half of the green second and the first half of the last
    // red one.
    let edit = keeping(&video, &[(1.5, 2.0), (3.0, 3.5)]);
    let progress = RefCell::new(Vec::new());

    let result = export(
        &renderer(),
        &edit,
        &mut |done| progress.borrow_mut().push(done),
        &|| false,
    )
    .unwrap();

    let file = folder
        .path()
        .join("Deadlock 2026-12-10 21-03-11 (edited).mp4");
    assert_eq!(
        result,
        Exported::Whole {
            file: file.clone(),
            copied: false
        }
    );
    // The source, the export, and nothing half-written.
    assert_eq!(
        files_in(&folder),
        [
            "Deadlock 2026-12-10 21-03-11 (edited).mp4",
            "Deadlock 2026-12-10 21-03-11.mp4"
        ]
    );
    let facts = recorder_media::open(&file).unwrap().facts().clone();
    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::H264);
    assert_eq!((picture.width, picture.height), (320, 240));
    assert_eq!(picture.frame_rate.per_second(), 30.0);
    assert!(
        facts.length.abs_diff(Duration::from_secs(1)) < Duration::from_millis(60),
        "{:?}",
        facts.length
    );
    // The mix and each original sound track.
    let sound: Vec<_> = facts.sound_tracks.iter().map(|t| &t.codec).collect();
    assert_eq!(sound, [&Codec::Aac, &Codec::Aac]);
    let colours = colours(&file);
    assert_eq!(colours.len(), 30);
    assert!(
        colours[..15].iter().all(|c| *c == COLOURS[1]),
        "{colours:?}"
    );
    assert!(
        colours[15..].iter().all(|c| *c == COLOURS[0]),
        "{colours:?}"
    );
    let progress = progress.into_inner();
    assert!(progress.len() > 10);
    assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
    assert_eq!(progress.last(), Some(&1.0));
}

#[test]
fn each_sound_track_of_an_encoded_export_is_as_long_as_its_picture() {
    let (_folder, video) = recording(false);
    let edit = keeping(&video, &[(0.25, 1.0), (2.5, 3.75)]);

    let (file, _) = exported(&edit);

    let media = recorder_media::open(&file).unwrap();
    let formats: Vec<_> = media
        .facts()
        .sound_tracks
        .iter()
        .map(|track| recorder_media::EncodedSound::of(track).format)
        .collect();
    let mut reader = media.sound_reader(&formats).unwrap();
    let mut frames = [0usize; 2];
    let mut loudest = [0f32; 2];
    while let Some((track, sound)) = reader.next().unwrap() {
        frames[track] += sound.samples.len() / usize::from(formats[track].channels);
        let peak = sound.samples.iter().fold(0f32, |l, s| l.max(s.abs()));
        loudest[track] = loudest[track].max(peak);
    }
    // Two seconds each, give or take the encoder's own padding.
    for track in 0..2 {
        assert!(frames[track].abs_diff(96_000) <= 2200, "{frames:?}");
        assert!(loudest[track] > 0.05, "{loudest:?}");
    }
}

#[test]
fn an_edit_that_only_trims_on_key_frames_is_copied() {
    let (folder, video) = recording(true);
    // The green and the blue second: both ends are on key frames. (A cut
    // that removes footage in between is encoded, so that its sound is
    // faded rather than clicks: #70.)
    let edit = keeping(&video, &[(1.0, 2.0), (2.0, 3.0)]);

    let (file, copied) = exported(&edit);

    assert!(copied);
    assert_eq!(files_in(&folder).len(), 2);
    let facts = recorder_media::open(&file).unwrap().facts().clone();
    assert!(facts.length.abs_diff(Duration::from_secs(2)) < Duration::from_millis(60));
    assert_eq!(facts.sound_tracks.len(), 2);
    let colours = colours(&file);
    assert_eq!(colours.len(), 60);
    assert!(colours[..30].iter().all(|c| *c == COLOURS[1]));
    assert!(colours[30..].iter().all(|c| *c == COLOURS[2]));
}

#[test]
fn the_same_cuts_off_the_key_frames_are_encoded() {
    let (_folder, video) = recording(true);
    let edit = keeping(&video, &[(1.0, 2.0), (3.2, 4.0)]);

    let (file, copied) = exported(&edit);

    assert!(!copied);
    assert_eq!(colours(&file).len(), 54);
}

#[test]
fn an_untouched_video_is_copied_and_an_export_never_replaces_another() {
    let (folder, video) = recording(false);
    let mut edit = whole(&video);
    // Cuts that remove nothing change nothing.
    edit.split(1.3);

    let (first, copied) = exported(&edit);
    let (second, _) = exported(&edit);

    assert!(copied);
    assert_eq!(colours(&first).len(), 120);
    assert_eq!(
        files_in(&folder),
        [
            "Deadlock 2026-12-10 21-03-11 (edited) (2).mp4",
            "Deadlock 2026-12-10 21-03-11 (edited).mp4",
            "Deadlock 2026-12-10 21-03-11.mp4"
        ]
    );
    assert_eq!(colours(&second).len(), 120);
}

#[test]
fn a_cancelled_export_leaves_nothing_behind() {
    for key_frames in [false, true] {
        let (folder, video) = recording(key_frames);
        let edit = keeping(&video, &[(1.0, 2.0), (3.0, 4.0)]);
        // Cancelled once the export is under way.
        let asked = Cell::new(0);
        let cancel = || {
            asked.set(asked.get() + 1);
            asked.get() > 5
        };

        let result = export(&renderer(), &edit, &mut |_| {}, &cancel).unwrap();

        assert_eq!(result, Exported::Cancelled);
        assert_eq!(files_in(&folder), ["Deadlock 2026-12-10 21-03-11.mp4"]);
    }
}

#[test]
fn an_export_that_fails_leaves_nothing_behind() {
    let folder = TempDir::new().unwrap();
    let not_a_video = folder.path().join("notes.mp4");
    std::fs::write(&not_a_video, "not a video").unwrap();
    let edit = Edit::of(&not_a_video, Duration::from_secs(1));

    assert!(export(&renderer(), &edit, &mut |_| {}, &|| false).is_err());

    assert_eq!(files_in(&folder), ["notes.mp4"]);
}

// Speed, reverse and hold (#64).

/// A three-second video in which no two pictures are alike, with one
/// sound track, and the edit of it that plays its first second at twice
/// the speed, holds the picture then on show for half a second, plays
/// the second second backwards and the third at half the speed.
fn paced() -> (TempDir, Edit) {
    let made = TestVideo {
        seconds: 3,
        shows: recorder_media::testing::TestPicture::Moving,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("Deadlock 2026-12-11 20-00-00.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    let mut edit = whole(&video);
    assert!(edit.split(1.0) && edit.split(2.0));
    assert!(edit.set_speed(&[0], 2.0));
    assert!(edit.set_speed(&[2], 0.5));
    assert!(edit.reverse(&[1], 16.0));
    assert!(edit.hold(0.5));
    assert!(edit.set_hold(1, 0.5));
    (folder, edit)
}

/// How far two frames are from each other: the mean difference over
/// every colour of every pixel, in levels of 255.
fn mean_apart(a: &Picture, b: &Picture) -> f64 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let sum: u64 = (a.bgra.iter().zip(&b.bgra))
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    sum as f64 / a.bgra.len() as f64
}

#[test]
fn a_paced_edit_is_exported_as_long_as_it_plays_with_the_frames_of_its_preview() {
    let (_folder, edit) = paced();
    assert_eq!(edit.lengths(), [0.5, 0.5, 1.0, 2.0]);

    let (file, copied) = exported(&edit);

    assert!(!copied);
    let media = recorder_media::open(&file).unwrap();
    let length = media.facts().length;
    assert!(
        length.abs_diff(Duration::from_secs(4)) < Duration::from_millis(60),
        "{length:?}"
    );
    let mut decoder = media.decoder(DecodeOptions::default()).unwrap();
    let mut exported = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            exported.push(picture);
        }
    }
    assert_eq!(exported.len(), 120);

    // One frame of each part, and the frames on each side of each change:
    // what the preview draws and what the file holds are the same stored
    // picture.
    let mut preview = recorder_render::EditFrames::open(&renderer(), &edit, u32::MAX).unwrap();
    let frame_time = Duration::from_nanos(1_000_000_000 / 30);
    let stored = [
        (7, "paced-faster"),
        (14, "paced-faster-last"),
        (15, "paced-hold"),
        (29, "paced-hold"),
        (30, "paced-backwards-first"),
        (45, "paced-backwards"),
        (59, "paced-backwards-last"),
        (60, "paced-slower-first"),
        (61, "paced-slower-first"),
        (90, "paced-slower"),
        (119, "paced-slower-last"),
    ];
    for (number, name) in stored {
        let at = frame_time * number + frame_time / 2;
        let drawn = preview.frame(at, preview.size()).unwrap();
        common::looks_like(&drawn, name);
        // The file's frame is that picture encoded once more, which
        // smears this test card's many sharp edges: alike on the whole.
        let apart = mean_apart(&exported[number as usize], &drawn);
        assert!(
            apart < 3.0,
            "{name}: the export is {apart:.2} from the preview"
        );
        println!("{name}: {apart:.2}");
    }
    // Which is a close match: the frame of a neighbouring part is not.
    let mut frame = |number: u32| {
        let at = frame_time * number + frame_time / 2;
        preview.frame(at, preview.size()).unwrap()
    };
    for (one, other) in [(14, 15), (59, 60), (7, 45), (45, 90)] {
        let apart = mean_apart(&frame(one), &frame(other));
        println!("{one} and {other}: {apart:.2}");
        assert!(apart > 6.0, "frames {one} and {other} are {apart:.2} apart");
    }
}

#[test]
fn each_sound_track_of_a_paced_export_is_as_long_as_its_picture() {
    let (_folder, edit) = paced();

    let (file, _) = exported(&edit);

    let media = recorder_media::open(&file).unwrap();
    let format = recorder_media::EncodedSound::of(&media.facts().sound_tracks[0]).format;
    let mut reader = media.sound_reader(&[format]).unwrap();
    let per_second = format.sample_rate as usize * usize::from(format.channels);
    let mut samples = Vec::new();
    while let Some((_, sound)) = reader.next().unwrap() {
        samples.extend(sound.samples);
    }
    // Four seconds, give or take the encoder's own padding.
    assert!(
        samples.len().abs_diff(4 * per_second) <= 2200 * 2,
        "{}",
        samples.len()
    );
    let loudest = |from: f64, to: f64| {
        let range = (from * per_second as f64) as usize..(to * per_second as f64) as usize;
        samples[range].iter().fold(0f32, |l, s| l.max(s.abs()))
    };
    // Heard at twice the speed and at half of it, and silent through the
    // hold and the part that plays backwards.
    assert!(loudest(0.1, 0.4) > 0.05);
    assert!(loudest(0.6, 1.9) < 0.01, "{}", loudest(0.6, 1.9));
    assert!(loudest(2.2, 3.8) > 0.05);
}
