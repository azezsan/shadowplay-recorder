//! What opening a video file reports about it.

use std::time::Duration;

use recorder_media::testing::{TestCodec, TestVideo};
use recorder_media::{Codec, FrameRate};

#[test]
fn opening_a_video_reports_its_length_picture_and_sound() {
    let file = TestVideo::new(TestCodec::H264).make();

    let media = recorder_media::open(file.path()).unwrap();
    let facts = media.facts();

    let off_by = facts.length.abs_diff(Duration::from_secs(2));
    assert!(off_by < Duration::from_millis(50), "{:?}", facts.length);
    let picture = facts.picture.as_ref().expect("the video has a picture");
    assert_eq!((picture.width, picture.height), (320, 240));
    assert_eq!(picture.frame_rate, FrameRate::new(30, 1));
    assert_eq!(picture.codec, Codec::H264);
    assert!(!picture.hdr);
    assert_eq!(facts.sound_tracks.len(), 1);
    assert_eq!(facts.sound_tracks[0].codec, Codec::Aac);
    assert_eq!(facts.sound_tracks[0].sample_rate, 48_000);
    assert_eq!(facts.sound_tracks[0].channels, 1);
}

#[test]
fn an_hdr_video_with_two_sound_tracks_reports_both() {
    let file = TestVideo {
        hdr: true,
        sound_tracks: 2,
        ..TestVideo::new(TestCodec::Hevc)
    }
    .make();

    let media = recorder_media::open(file.path()).unwrap();
    let facts = media.facts();

    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::Hevc);
    assert!(picture.hdr);
    assert_eq!(facts.sound_tracks.len(), 2);
}

#[test]
fn an_av1_video_without_sound_reports_no_sound_tracks() {
    let file = TestVideo {
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::Av1)
    }
    .make();

    let media = recorder_media::open(file.path()).unwrap();

    assert_eq!(media.facts().picture.as_ref().unwrap().codec, Codec::Av1);
    assert!(media.facts().sound_tracks.is_empty());
}

#[test]
fn a_file_that_is_not_a_video_is_an_error() {
    let path = std::env::temp_dir().join(format!("not-a-video-{}.mp4", std::process::id()));
    std::fs::write(&path, b"not a video").unwrap();

    let opened = recorder_media::open(&path);

    std::fs::remove_file(&path).unwrap();
    assert!(opened.is_err());
}

// ---- #45: HLG ----

#[test]
fn an_hlg_video_is_hdr_too() {
    let file = TestVideo {
        hdr: true,
        hlg: true,
        ..TestVideo::new(TestCodec::Hevc)
    }
    .make();

    let media = recorder_media::open(file.path()).unwrap();

    assert!(media.facts().picture.as_ref().unwrap().hdr);
}
