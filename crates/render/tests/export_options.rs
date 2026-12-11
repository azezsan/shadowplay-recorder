//! An export with options (#63): where it goes, what it is written as,
//! the size it fits and the priority it runs at. Judged by the facts and
//! the pictures of the file that was written.

mod common;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::renderer;
use recorder_core::edit::Edit;
use recorder_core::edit::export_options::{Format, Options};
use recorder_core::platform;
use recorder_media::testing::{COLOURS, TestCodec, TestVideo};
use recorder_media::{Codec, DecodeOptions, Decoded, Facts};
use recorder_render::{Exported, export_with, source_of};
use tempfile::TempDir;

/// A folder with one four-second video in it: red, green, blue, red, with
/// two sound tracks and a key frame at the start of every second.
fn recording(noisy: bool) -> (TempDir, PathBuf) {
    let made = TestVideo {
        seconds: 4,
        sound_tracks: 2,
        key_frame_every: Some(30),
        noisy,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let folder = TempDir::new().unwrap();
    let video = folder.path().join("match.mp4");
    std::fs::copy(made.path(), &video).unwrap();
    (folder, video)
}

fn whole(video: &Path) -> Edit {
    let length = recorder_media::open(video).unwrap().facts().length;
    Edit::of(video, length)
}

fn options(video: &Path) -> Options {
    let media = recorder_media::open(video).unwrap();
    Options::of(video, &source_of(&media).unwrap())
}

fn exported(video: &Path, options: &Options) -> (PathBuf, bool) {
    match export_with(&renderer(), &whole(video), options, &mut |_| {}, &|| false).unwrap() {
        Exported::Whole { file, copied } => (file, copied),
        Exported::Cancelled => panic!("nobody cancelled"),
    }
}

fn facts(file: &Path) -> Facts {
    recorder_media::open(file).unwrap().facts().clone()
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The colour in the middle of each picture of a file, to the nearest of
/// full and none.
fn colours(file: &Path) -> Vec<[u8; 3]> {
    let mut decoder = recorder_media::open(file)
        .unwrap()
        .decoder(DecodeOptions::default())
        .unwrap();
    let mut colours = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
            let nearest = |v: u8| if v > 128 { 255 } else { 0 };
            colours.push([
                nearest(picture.bgra[middle + 2]),
                nearest(picture.bgra[middle + 1]),
                nearest(picture.bgra[middle]),
            ]);
        }
    }
    colours
}

fn near(length: Duration, seconds: f64) -> bool {
    (length.as_secs_f64() - seconds).abs() < 0.1
}

#[test]
fn an_export_goes_where_it_is_told_under_the_name_it_is_given() {
    let (folder, video) = recording(false);
    let elsewhere = folder.path().join("clips").join("best");
    let options = Options {
        name: "The fight".to_string(),
        folder: elsewhere.clone(),
        ..options(&video)
    };

    let (file, copied) = exported(&video, &options);
    let (second, _) = exported(&video, &options);

    // Nothing asked for more than the source: a copy, in a folder made
    // for it.
    assert!(copied);
    assert_eq!(file, elsewhere.join("The fight.mp4"));
    assert_eq!(second, elsewhere.join("The fight (2).mp4"));
    assert_eq!(files_in(&elsewhere), ["The fight (2).mp4", "The fight.mp4"]);
    assert_eq!(files_in(folder.path()), ["clips", "match.mp4"]);
    assert!(near(facts(&file).length, 4.));
}

#[test]
fn a_format_a_height_and_a_frame_rate_are_what_the_file_is() {
    let (_folder, video) = recording(false);
    let options = Options {
        format: Format::Hevc,
        height: Some(120),
        frame_rate: Some(15),
        ..options(&video)
    };

    let (file, copied) = exported(&video, &options);

    assert!(!copied);
    let facts = facts(&file);
    let picture = facts.picture.as_ref().unwrap();
    // No graphics card encodes HEVC where the tests run: the processor's
    // encoder is the one that opened.
    assert_eq!(picture.codec, Codec::Hevc);
    assert_eq!((picture.width, picture.height), (160, 120));
    assert_eq!(picture.frame_rate.per_second(), 15.0);
    assert!(near(facts.length, 4.), "{:?}", facts.length);
    // The mix and each original track, as an export has them.
    assert_eq!(facts.sound_tracks.len(), 2);
    let colours = colours(&file);
    assert_eq!(colours.len(), 60);
    assert_eq!(
        [colours[7], colours[22], colours[37], colours[52]],
        [COLOURS[0], COLOURS[1], COLOURS[2], COLOURS[0]]
    );
}

#[test]
fn av1_is_written_when_asked_for() {
    let (_folder, video) = recording(false);
    let options = Options {
        format: Format::Av1,
        ..options(&video)
    };

    let (file, copied) = exported(&video, &options);

    assert!(!copied);
    let facts = facts(&file);
    assert_eq!(facts.picture.as_ref().unwrap().codec, Codec::Av1);
    assert!(near(facts.length, 4.), "{:?}", facts.length);
}

#[test]
fn an_export_fits_the_size_it_is_given_and_carries_the_mix_only() {
    let (_folder, video) = recording(true);
    let source = std::fs::metadata(&video).unwrap().len();
    let size = 250_000;
    assert!(source > size * 2, "the test video is only {source} bytes");
    let options = Options {
        size: Some(size),
        ..options(&video)
    };

    let (file, copied) = exported(&video, &options);

    assert!(!copied);
    let written = std::fs::metadata(&file).unwrap().len();
    assert!(written <= size, "{written}");
    // Not far under it either: the size is used.
    assert!(written > size / 3, "{written}");
    let facts = facts(&file);
    assert!(near(facts.length, 4.), "{:?}", facts.length);
    assert_eq!(facts.sound_tracks.len(), 1);
}

#[test]
fn an_export_that_cannot_be_made_to_fit_fails_and_leaves_nothing() {
    let (folder, video) = recording(true);
    let options = Options {
        // Four seconds of noise in the space of a few packets.
        size: Some(6_000),
        ..options(&video)
    };

    let result = export_with(&renderer(), &whole(&video), &options, &mut |_| {}, &|| {
        false
    });

    let error = result.unwrap_err().to_string();
    assert!(error.contains("does not fit"), "{error}");
    assert_eq!(files_in(folder.path()), ["match.mp4"]);
}

#[test]
fn only_the_last_seconds_are_exported_when_that_is_asked() {
    let (_folder, video) = recording(false);
    let options = Options {
        last: Some(1.5),
        ..options(&video)
    };

    let (file, _) = exported(&video, &options);

    assert!(near(facts(&file).length, 1.5));
    let colours = colours(&file);
    // The end of the blue second and the last, red one.
    assert_eq!(colours[3], COLOURS[2]);
    assert_eq!(colours[colours.len() - 3], COLOURS[0]);
}

#[test]
fn a_gif_is_a_silent_gif_file_of_the_pictures() {
    let (folder, video) = recording(false);
    let options = Options {
        format: Format::Gif,
        ..options(&video)
    };
    let progress = Cell::new(0.);

    let result = export_with(
        &renderer(),
        &whole(&video),
        &options,
        &mut |done| progress.set(done),
        &|| false,
    )
    .unwrap();

    let file = folder.path().join("match (edited).gif");
    assert_eq!(
        result,
        Exported::Whole {
            file: file.clone(),
            copied: false
        }
    );
    assert_eq!(progress.get(), 1.);
    let facts = facts(&file);
    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::Other("gif".into()));
    assert_eq!((picture.width, picture.height), (320, 240));
    assert!(facts.sound_tracks.is_empty());
    assert!(near(facts.length, 4.), "{:?}", facts.length);
    let colours = colours(&file);
    assert_eq!(colours.len(), 120);
    assert_eq!(
        [colours[15], colours[45], colours[75], colours[105]],
        [COLOURS[0], COLOURS[1], COLOURS[2], COLOURS[0]]
    );
}

#[test]
fn a_cancelled_export_with_options_leaves_nothing_behind() {
    for format in [Format::Hevc, Format::Gif] {
        let (folder, video) = recording(false);
        let options = Options {
            format,
            folder: folder.path().join("out"),
            ..options(&video)
        };
        let asked = Cell::new(0);
        let cancel = || {
            asked.set(asked.get() + 1);
            asked.get() > 5
        };

        let result = export_with(&renderer(), &whole(&video), &options, &mut |_| {}, &cancel);

        assert_eq!(result.unwrap(), Exported::Cancelled);
        assert_eq!(files_in(&folder.path().join("out")), [""; 0]);
    }
}

#[test]
fn an_export_runs_below_normal_priority_and_gives_the_thread_back() {
    let (_folder, video) = recording(false);
    let options = Options {
        height: Some(120),
        ..options(&video)
    };
    let lowered = Cell::new(None);

    export_with(
        &renderer(),
        &whole(&video),
        &options,
        &mut |_| lowered.set(Some(platform::is_below_normal())),
        &|| false,
    )
    .unwrap();

    // Only Windows has the priority; elsewhere nothing changes.
    assert_eq!(lowered.get(), Some(cfg!(windows)));
    assert!(!platform::is_below_normal());
}
