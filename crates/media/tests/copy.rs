//! Copies of a video made for sharing: a part cut out as it is, or
//! re-encoded to a picture size, frame rate and bitrate.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use recorder_media::copy::{self, CopySound, ENCODERS, Outcome, Part, Recipe};
use recorder_media::testing::{COLOURS, TestCodec, TestVideo};
use recorder_media::{Codec, DecodeOptions, Decoded, Facts, Picture};

/// A folder for one test's copies, deleted when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir()
            .join("recorder-media-copies")
            .join(format!("{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn part(start: f64, end: f64) -> Part {
    Part {
        start: Duration::from_secs_f64(start),
        end: Duration::from_secs_f64(end),
    }
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn facts(file: &Path) -> Facts {
    recorder_media::open(file).unwrap().facts().clone()
}

fn pictures(file: &Path) -> Vec<Picture> {
    let mut decoder = recorder_media::open(file)
        .unwrap()
        .decoder(DecodeOptions {
            hardware: false,
            ..DecodeOptions::default()
        })
        .unwrap();
    let mut pictures = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            pictures.push(picture);
        }
    }
    pictures
}

/// Whether the middle of `picture` is `colour`, give or take what
/// compression and colour conversion change.
fn shows(picture: &Picture, colour: [u8; 3]) -> bool {
    let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
    let [b, g, r, _] = picture.bgra[middle..middle + 4] else {
        unreachable!()
    };
    let close = |a: u8, b: u8| a.abs_diff(b) <= 40;
    close(r, colour[0]) && close(g, colour[1]) && close(b, colour[2])
}

/// The names of an MP4's top-level boxes, in the file's order.
fn boxes(file: &Path) -> Vec<String> {
    let bytes = fs::read(file).unwrap();
    let mut names = Vec::new();
    let mut at = 0usize;
    while at + 8 <= bytes.len() {
        let mut size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        names.push(String::from_utf8_lossy(&bytes[at + 4..at + 8]).into_owned());
        if size == 1 {
            size = u64::from_be_bytes(bytes[at + 8..at + 16].try_into().unwrap()) as usize;
        }
        if size < 8 {
            break;
        }
        at += size;
    }
    names
}

fn index_comes_first(file: &Path) -> bool {
    let boxes = boxes(file);
    let place = |name: &str| boxes.iter().position(|one| one == name);
    matches!((place("moov"), place("mdat")), (Some(index), Some(data)) if index < data)
}

fn seconds(length: Duration) -> f64 {
    length.as_secs_f64()
}

fn small(sound: CopySound) -> Recipe {
    Recipe {
        width: 160,
        height: 120,
        frames_per_second: 15.,
        video_bits: 200_000,
        sound,
        on_the_processor: false,
    }
}

#[test]
fn a_re_encoded_copy_is_h264_with_aac_in_an_mp4_with_its_index_first() {
    let folder = Folder::new("recipe");
    let video = TestVideo {
        seconds: 4,
        ..TestVideo::new(TestCodec::Hevc)
    }
    .make();
    let to = folder.file("copy.mp4");

    let outcome = copy::encode(
        video.path(),
        part(1., 3.),
        &small(CopySound::Aac(64_000)),
        &to,
        &mut |_| {},
        &never(),
    )
    .unwrap();

    assert!(matches!(outcome, Outcome::Made { encoder: Some(_) }));
    let facts = facts(&to);
    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::H264);
    assert_eq!((picture.width, picture.height), (160, 120));
    assert!((picture.frame_rate.per_second() - 15.).abs() < 0.01);
    assert_eq!(facts.sound_tracks.len(), 1);
    assert_eq!(facts.sound_tracks[0].codec, Codec::Aac);
    assert!(index_comes_first(&to), "{:?}", boxes(&to));
    assert!(
        (seconds(facts.length) - 2.).abs() < 0.15,
        "{:?}",
        facts.length
    );
    // Only the finished copy is left in the folder.
    assert_eq!(folder.names(), ["copy.mp4"]);
}

#[test]
fn a_re_encoded_copy_holds_the_part_asked_for_and_nothing_else() {
    let folder = Folder::new("part");
    let video = TestVideo {
        seconds: 4,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let to = folder.file("copy.mp4");

    copy::encode(
        video.path(),
        part(1., 3.),
        &small(CopySound::Aac(64_000)),
        &to,
        &mut |_| {},
        &never(),
    )
    .unwrap();

    // Second 1 of a test video is green and second 2 blue: 15 pictures a
    // second for two seconds.
    let pictures = pictures(&to);
    assert_eq!(pictures.len(), 30);
    assert!(shows(&pictures[0], COLOURS[1]));
    assert!(shows(&pictures[14], COLOURS[1]));
    assert!(shows(&pictures[15], COLOURS[2]));
    assert!(shows(&pictures[29], COLOURS[2]));
}

#[test]
fn sound_that_is_kept_is_in_the_copy_as_it_was() {
    let folder = Folder::new("kept");
    let video = TestVideo {
        seconds: 3,
        sound_tracks: 2,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let to = folder.file("copy.mp4");

    copy::encode(
        video.path(),
        part(0., 2.),
        &small(CopySound::Keep),
        &to,
        &mut |_| {},
        &never(),
    )
    .unwrap();

    let (source, copy) = (facts(video.path()), facts(&to));
    // The first sound track only.
    assert_eq!(copy.sound_tracks.len(), 1);
    assert_eq!(copy.sound_tracks[0].codec, Codec::Aac);
    assert_eq!(
        copy.sound_tracks[0].sample_rate,
        source.sound_tracks[0].sample_rate
    );
    assert_eq!(
        copy.sound_tracks[0].channels,
        source.sound_tracks[0].channels
    );
    assert!(
        (seconds(copy.length) - 2.).abs() < 0.15,
        "{:?}",
        copy.length
    );
    assert!(index_comes_first(&to));
}

#[test]
fn a_silent_video_gives_a_silent_copy() {
    let folder = Folder::new("silent");
    let video = TestVideo {
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let to = folder.file("copy.mp4");

    copy::encode(
        video.path(),
        part(0., 2.),
        &small(CopySound::Silent),
        &to,
        &mut |_| {},
        &never(),
    )
    .unwrap();

    let copy = facts(&to);
    assert!(copy.sound_tracks.is_empty());
    assert_eq!(copy.picture.unwrap().codec, Codec::H264);
}

#[test]
fn progress_runs_from_the_start_of_the_part_to_its_end() {
    let folder = Folder::new("progress");
    let video = TestVideo::new(TestCodec::H264).make();
    let mut reported = Vec::new();

    copy::encode(
        video.path(),
        part(0., 2.),
        &small(CopySound::Aac(64_000)),
        &folder.file("copy.mp4"),
        &mut |done| reported.push(done),
        &never(),
    )
    .unwrap();

    assert!(reported.len() > 5);
    assert!(reported.is_sorted());
    assert!(reported[0] < 0.2 && *reported.last().unwrap() > 0.8);
    assert!(reported.iter().all(|done| (0. ..=1.).contains(done)));
}

#[test]
fn a_cancelled_copy_leaves_no_file() {
    let folder = Folder::new("cancelled");
    let video = TestVideo {
        seconds: 4,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let to = folder.file("copy.mp4");
    let cancel = AtomicBool::new(false);

    let outcome = copy::encode(
        video.path(),
        part(0., 4.),
        &small(CopySound::Aac(64_000)),
        &to,
        // Cancelled part-way, as a second press of Copy does.
        &mut |done| cancel.store(done > 0.3, Ordering::Relaxed),
        &cancel,
    )
    .unwrap();

    assert_eq!(outcome, Outcome::Cancelled);
    assert!(folder.names().is_empty(), "{:?}", folder.names());
}

#[test]
fn a_part_cut_out_keeps_its_picture_and_sound_as_they_were() {
    let folder = Folder::new("cut");
    let video = TestVideo {
        seconds: 3,
        sound_tracks: 2,
        ..TestVideo::new(TestCodec::Hevc)
    }
    .make();
    let to = folder.file("cut.mp4");

    let outcome = copy::cut_out(video.path(), part(1., 2.), &to, &never()).unwrap();

    assert_eq!(outcome, Outcome::Made { encoder: None });
    let (source, copy) = (facts(video.path()), facts(&to));
    assert_eq!(copy.picture, source.picture);
    assert_eq!(copy.sound_tracks, source.sound_tracks[..1]);
    assert!(index_comes_first(&to), "{:?}", boxes(&to));
    assert_eq!(folder.names(), ["cut.mp4"]);
}

#[test]
fn a_part_cut_out_starts_on_the_key_picture_before_it_and_ends_where_asked() {
    let folder = Folder::new("cut-length");
    // A test video's only key picture is its first.
    let video = TestVideo {
        seconds: 3,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let to = folder.file("cut.mp4");

    copy::cut_out(video.path(), part(1., 2.), &to, &never()).unwrap();

    let pictures = pictures(&to);
    assert!(shows(&pictures[0], COLOURS[0]));
    assert!(shows(pictures.last().unwrap(), COLOURS[1]));
    let length = seconds(facts(&to).length);
    assert!((length - 2.).abs() < 0.15, "{length}");
}

#[test]
fn a_cancelled_cut_leaves_no_file() {
    let folder = Folder::new("cut-cancelled");
    let video = TestVideo::new(TestCodec::H264).make();

    let outcome = copy::cut_out(
        video.path(),
        part(0., 2.),
        &folder.file("cut.mp4"),
        &AtomicBool::new(true),
    )
    .unwrap();

    assert_eq!(outcome, Outcome::Cancelled);
    assert!(folder.names().is_empty());
}

#[test]
fn a_copy_s_folder_is_made_when_it_is_not_there() {
    let folder = Folder::new("folder");
    let video = TestVideo::new(TestCodec::H264).make();
    let to = folder.file("Shared").join("cut.mp4");

    copy::cut_out(video.path(), part(0., 1.), &to, &never()).unwrap();

    assert!(to.exists());
}

#[test]
fn encoders_are_tried_in_the_reference_s_order() {
    // NVIDIA, AMD, the Windows one, the processor.
    let names: Vec<&str> = ENCODERS.iter().map(|encoder| encoder.ffmpeg_name).collect();

    assert_eq!(names, ["h264_nvenc", "h264_amf", "h264_mf", "libx264"]);
}

#[test]
fn the_encoder_that_made_a_copy_is_named() {
    let folder = Folder::new("encoder");
    let video = TestVideo::new(TestCodec::H264).make();

    let outcome = copy::encode(
        video.path(),
        part(0., 1.),
        &small(CopySound::Silent),
        &folder.file("copy.mp4"),
        &mut |_| {},
        &never(),
    )
    .unwrap();

    let Outcome::Made {
        encoder: Some(encoder),
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(
        ENCODERS.iter().any(|one| one.name == encoder),
        "{encoder} is not one of the encoders"
    );
}

#[test]
fn a_video_s_first_sound_track_says_how_many_bits_a_second_it_takes() {
    let video = TestVideo::new(TestCodec::H264).make();
    let silent = TestVideo {
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();

    let sound = copy::first_sound(video.path()).unwrap().unwrap();

    assert!(sound.aac);
    // A steady tone as AAC, one channel.
    assert!(
        (20_000..200_000).contains(&sound.bits_per_second),
        "{sound:?}"
    );
    assert_eq!(copy::first_sound(silent.path()).unwrap(), None);
}

#[test]
fn a_file_that_is_no_video_is_refused_and_leaves_nothing() {
    let folder = Folder::new("refused");
    let not_a_video = folder.file("notes.mp4");
    fs::write(&not_a_video, b"not a video").unwrap();

    let cut = copy::cut_out(
        &not_a_video,
        part(0., 1.),
        &folder.file("cut.mp4"),
        &never(),
    );

    assert!(cut.is_err());
    assert_eq!(folder.names(), ["notes.mp4"]);
}

// #50: a copy's pictures drawn by the renderer on their way to the encoder.

#[test]
fn a_copy_s_pictures_go_through_the_finish_with_their_hdr_signal_kept() {
    let folder = Folder::new("finish");
    let video = TestVideo {
        hdr: true,
        ..TestVideo::new(TestCodec::Hevc)
    }
    .make();
    let to = folder.file("copy.mp4");
    let mut signals = Vec::new();
    // Stands in for the renderer: takes the HDR picture and hands back a
    // red one at normal brightness.
    let mut finish = |picture: Picture| {
        signals.push(picture.hdr);
        Picture {
            bgra: [0, 0, 255, 255].repeat((picture.width * picture.height) as usize),
            hdr: None,
            ..picture
        }
    };

    let outcome = copy::encode_through(
        video.path(),
        part(0., 1.),
        &small(CopySound::Silent),
        &to,
        &mut finish,
        &mut |_| {},
        &never(),
    )
    .unwrap();

    assert!(matches!(outcome, Outcome::Made { .. }));
    assert!(!signals.is_empty());
    assert!(
        signals
            .iter()
            .all(|signal| *signal == Some(recorder_media::HdrSignal::Pq)),
        "{signals:?}"
    );
    let copied = pictures(&to);
    assert!(!copied.is_empty());
    assert!(copied.iter().all(|picture| shows(picture, [255, 0, 0])));
    let facts = facts(&to);
    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::H264);
    assert!(!picture.hdr);
}
