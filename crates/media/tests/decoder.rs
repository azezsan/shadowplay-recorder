//! Decoding pictures and sound from a video file.

use std::time::Duration;

use recorder_media::testing::{COLOURS, TestCodec, TestVideo};
use recorder_media::{DecodeOptions, Decoded, Decoder, Picture, SoundFormat};

fn decoder(
    video: &TestVideo,
    options: DecodeOptions,
) -> (Decoder, recorder_media::testing::TestFile) {
    let file = video.make();
    let decoder = recorder_media::open(file.path())
        .unwrap()
        .decoder(options)
        .unwrap();
    (decoder, file)
}

fn next_picture(decoder: &mut Decoder) -> Option<Picture> {
    loop {
        match decoder.next().unwrap()? {
            Decoded::Picture(picture) => return Some(picture),
            Decoded::Sound(_) => {}
        }
    }
}

/// Whether the middle of `picture` is `colour` (red, green, blue), give or
/// take what compression and colour conversion change.
fn shows(picture: &Picture, colour: [u8; 3]) -> bool {
    let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
    let [b, g, r, a] = picture.bgra[middle..middle + 4] else {
        unreachable!()
    };
    let close = |a: u8, b: u8| a.abs_diff(b) <= 24;
    a == 255 && close(r, colour[0]) && close(g, colour[1]) && close(b, colour[2])
}

#[test]
fn the_first_picture_of_each_codec_is_the_videos_first() {
    for codec in [TestCodec::H264, TestCodec::Hevc, TestCodec::Av1] {
        for hardware in [true, false] {
            let options = DecodeOptions {
                hardware,
                ..DecodeOptions::default()
            };
            let (mut decoder, _file) = decoder(&TestVideo::new(codec), options);

            let picture = next_picture(&mut decoder)
                .unwrap_or_else(|| panic!("{codec:?} hardware {hardware} gave no picture"));

            assert_eq!(picture.at, Duration::ZERO, "{codec:?}");
            assert_eq!((picture.width, picture.height), (320, 240));
            assert_eq!(picture.bgra.len(), 320 * 240 * 4);
            assert!(shows(&picture, COLOURS[0]), "{codec:?} hardware {hardware}");
            if !hardware {
                assert_eq!(decoder.accelerator(), None);
            }
        }
    }
}

#[test]
fn every_picture_comes_out_once_and_in_order() {
    let (mut decoder, _file) = decoder(&TestVideo::new(TestCodec::H264), DecodeOptions::default());

    let mut times = Vec::new();
    while let Some(picture) = next_picture(&mut decoder) {
        times.push(picture.at);
    }

    assert_eq!(times.len(), 60);
    assert!(times.is_sorted());
    assert_eq!(times[30], Duration::from_secs(1));
}

#[test]
fn a_picture_wider_than_asked_is_scaled_down_in_proportion() {
    let video = TestVideo {
        width: 640,
        height: 360,
        ..TestVideo::new(TestCodec::H264)
    };
    let options = DecodeOptions {
        max_width: 320,
        ..DecodeOptions::default()
    };
    let (mut decoder, _file) = decoder(&video, options);

    let picture = next_picture(&mut decoder).unwrap();

    assert_eq!((picture.width, picture.height), (320, 180));
    assert_eq!(picture.bgra.len(), 320 * 180 * 4);
    assert!(shows(&picture, COLOURS[0]));
}

#[test]
fn an_hdr_picture_still_decodes_to_eight_bit_colour() {
    let video = TestVideo {
        hdr: true,
        ..TestVideo::new(TestCodec::Hevc)
    };
    let (mut decoder, _file) = decoder(&video, DecodeOptions::default());

    let picture = next_picture(&mut decoder).unwrap();

    assert_eq!(picture.bgra.len(), 320 * 240 * 4);
}

#[test]
fn sound_comes_in_the_format_asked_for_and_covers_the_whole_video() {
    let options = DecodeOptions {
        sound: Some(SoundFormat {
            sample_rate: 44_100,
            channels: 2,
        }),
        ..DecodeOptions::default()
    };
    let (mut decoder, _file) = decoder(&TestVideo::new(TestCodec::H264), options);

    let mut samples = 0;
    let mut loudest = 0f32;
    let mut first_at = None;
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Sound(sound) = decoded {
            first_at.get_or_insert(sound.at);
            samples += sound.samples.len();
            loudest = sound.samples.iter().fold(loudest, |l, s| l.max(s.abs()));
        }
    }

    assert_eq!(first_at, Some(Duration::ZERO));
    // Two seconds of two channels, give or take the encoder's padding.
    assert!((174_000..180_000).contains(&samples), "{samples}");
    assert!(loudest > 0.05, "the tone should be heard, peak {loudest}");
}

#[test]
fn no_sound_is_decoded_unless_asked_for() {
    let (mut decoder, _file) = decoder(&TestVideo::new(TestCodec::H264), DecodeOptions::default());

    while let Some(decoded) = decoder.next().unwrap() {
        assert!(matches!(decoded, Decoded::Picture(_)));
    }
}

#[test]
fn seeking_continues_from_the_picture_shown_at_that_time() {
    for codec in [TestCodec::H264, TestCodec::Hevc, TestCodec::Av1] {
        let options = DecodeOptions {
            sound: Some(SoundFormat {
                sample_rate: 48_000,
                channels: 2,
            }),
            ..DecodeOptions::default()
        };
        let (mut decoder, _file) = decoder(&TestVideo::new(codec), options);
        next_picture(&mut decoder).unwrap_or_else(|| panic!("{codec:?} gave no picture"));

        decoder.seek(Duration::from_millis(1500)).unwrap();

        let mut picture = None;
        let mut sound_at = None;
        while picture.is_none() || sound_at.is_none() {
            match decoder.next().unwrap().expect("the video goes on") {
                Decoded::Picture(p) => picture = picture.or(Some(p)),
                Decoded::Sound(s) => sound_at = sound_at.or(Some(s.at)),
            }
        }
        let picture = picture.unwrap();
        assert_eq!(picture.at, Duration::from_millis(1500), "{codec:?}");
        assert!(shows(&picture, COLOURS[1]), "{codec:?}");
        assert_eq!(sound_at, Some(Duration::from_millis(1500)), "{codec:?}");

        // Back to the start, after the end was reached.
        while decoder.next().unwrap().is_some() {}
        decoder.seek(Duration::ZERO).unwrap();
        let picture = next_picture(&mut decoder).unwrap();
        assert_eq!(picture.at, Duration::ZERO);
        assert!(shows(&picture, COLOURS[0]), "{codec:?}");
    }
}

#[test]
fn a_still_is_the_picture_on_show_at_a_time_no_wider_than_asked() {
    let video = TestVideo {
        width: 640,
        height: 360,
        ..TestVideo::new(TestCodec::H264)
    };
    let file = video.make();
    let media = recorder_media::open(file.path()).unwrap();

    let first = media.still(Duration::ZERO, 320).unwrap();
    let second = media.still(Duration::from_millis(1500), 320).unwrap();

    assert_eq!((first.width, first.height), (320, 180));
    assert!(shows(&first, COLOURS[0]));
    assert!(shows(&second, COLOURS[1]));
}

#[test]
fn a_still_past_the_end_is_the_last_picture() {
    let file = TestVideo::new(TestCodec::H264).make();
    let media = recorder_media::open(file.path()).unwrap();

    let still = media.still(Duration::from_secs(60), 320).unwrap();

    assert!(shows(&still, COLOURS[1]));
}

// The renderer's side of decoding (#60).

#[test]
fn an_hdr_picture_keeps_its_signal_in_ten_bits_when_asked() {
    use recorder_media::HdrSignal;
    use recorder_media::testing::TestPicture;

    // Grey at 148 of 255 is 594 of 1023, whatever weights mix the colours.
    let video = TestVideo {
        hdr: true,
        shows: TestPicture::Flat([148, 148, 148]),
        ..TestVideo::new(TestCodec::Hevc)
    };
    for hardware in [true, false] {
        let options = DecodeOptions {
            keep_hdr: true,
            hardware,
            ..DecodeOptions::default()
        };
        let (mut decoder, _file) = decoder(&video, options);

        let picture = next_picture(&mut decoder).unwrap();

        assert_eq!(picture.hdr, Some(HdrSignal::Pq));
        assert_eq!(picture.bgra.len(), 320 * 240 * 4);
        let middle = ((120 * 320 + 160) * 4) as usize;
        let pixel = u32::from_le_bytes(picture.bgra[middle..middle + 4].try_into().unwrap());
        let [red, green, blue] = [0, 10, 20].map(|shift| (pixel >> shift) & 0x3ff);
        for colour in [red, green, blue] {
            assert!(colour.abs_diff(594) <= 8, "{red} {green} {blue}");
        }
    }
}

#[test]
fn a_normal_picture_has_no_hdr_signal_to_keep() {
    let options = DecodeOptions {
        keep_hdr: true,
        ..DecodeOptions::default()
    };
    let (mut decoder, _file) = decoder(&TestVideo::new(TestCodec::H264), options);

    let picture = next_picture(&mut decoder).unwrap();

    assert_eq!(picture.hdr, None);
    assert!(shows(&picture, COLOURS[0]));
}

// ---- #45: HLG ----

#[test]
fn an_hlg_picture_keeps_its_signal_and_says_which() {
    use recorder_media::HdrSignal;
    use recorder_media::testing::TestPicture;

    // Grey at 191 of 255 is 766 of 1023.
    let video = TestVideo {
        hdr: true,
        hlg: true,
        shows: TestPicture::Flat([191, 191, 191]),
        ..TestVideo::new(TestCodec::Hevc)
    };
    let options = DecodeOptions {
        keep_hdr: true,
        ..DecodeOptions::default()
    };
    let (mut decoder, _file) = decoder(&video, options);

    let picture = next_picture(&mut decoder).unwrap();

    assert_eq!(picture.hdr, Some(HdrSignal::Hlg));
    let middle = ((120 * 320 + 160) * 4) as usize;
    let pixel = u32::from_le_bytes(picture.bgra[middle..middle + 4].try_into().unwrap());
    let [red, green, blue] = [0, 10, 20].map(|shift| (pixel >> shift) & 0x3ff);
    for colour in [red, green, blue] {
        assert!(colour.abs_diff(766) <= 8, "{red} {green} {blue}");
    }
}
