//! What an export's options ask of the encoder (#63): another codec, a
//! bitrate, the next encoder when one fails, and a GIF. Each written file
//! is judged by its facts and by decoding it.

use std::path::PathBuf;
use std::time::Duration;

use recorder_media::testing::COLOURS;
use recorder_media::{
    Codec, DecodeOptions, Decoded, EncodeSettings, EncodedSound, FileEncoder, FrameRate,
    GifEncoder, PictureCodec, SoundFormat, encoders,
};

/// A file name for a test to write, removed when dropped.
struct Written(PathBuf);

impl Written {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join("recorder-media-tests");
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder.join(format!("{}-{name}", std::process::id())))
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn settings() -> EncodeSettings {
    EncodeSettings::new(320, 240, FrameRate::new(30, 1))
}

fn flat([r, g, b]: [u8; 3]) -> Vec<u8> {
    [b, g, r, 255].repeat(320 * 240)
}

/// A 320 by 240 frame of noise that differs with `seed`: nothing an
/// encoder can make small.
fn noise(seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..320 * 240 * 4)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect()
}

/// Writes a second of red and a second of blue.
fn write_red_then_blue(encoder: &mut FileEncoder) {
    for frame in 0..60 {
        let colour = if frame < 30 { COLOURS[0] } else { COLOURS[2] };
        encoder.write_frame(&flat(colour)).unwrap();
    }
}

/// The colour in the middle of each decoded picture of a file.
fn colours(file: &std::path::Path) -> Vec<[u8; 3]> {
    let media = recorder_media::open(file).unwrap();
    let mut decoder = media.decoder(DecodeOptions::default()).unwrap();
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

#[test]
fn hevc_and_av1_are_written_when_asked_for() {
    for (codec, expected, name) in [
        (PictureCodec::Hevc, Codec::Hevc, "hevc.mp4"),
        (PictureCodec::Av1, Codec::Av1, "av1.mp4"),
    ] {
        let written = Written::new(name);
        let settings = EncodeSettings {
            // The graphics card's encoders are a real PC's to try.
            encoders: vec![encoders::on_the_processor(codec)],
            ..settings().with_codec(codec)
        };
        let mut encoder = FileEncoder::create(&written.0, &settings).unwrap();
        write_red_then_blue(&mut encoder);
        encoder.finish().unwrap();

        let media = recorder_media::open(&written.0).unwrap();
        let picture = media.facts().picture.clone().unwrap();
        assert_eq!(picture.codec, expected);
        assert_eq!((picture.width, picture.height), (320, 240));
        let shown = colours(&written.0);
        assert_eq!(shown.len(), 60, "{codec:?}");
        assert_eq!((shown[5], shown[55]), (COLOURS[0], COLOURS[2]), "{codec:?}");
    }
}

#[test]
fn an_encoder_that_fails_to_open_falls_to_the_next() {
    let written = Written::new("fallen.mp4");
    let settings = EncodeSettings {
        // The first is not in any FFmpeg; the second is, and refuses
        // these pictures when it is opened.
        encoders: vec!["no_such_encoder", "gif", "libx264"],
        ..settings()
    };

    let mut encoder = FileEncoder::create(&written.0, &settings).unwrap();
    assert_eq!(encoder.name(), "libx264");
    write_red_then_blue(&mut encoder);
    encoder.finish().unwrap();

    let media = recorder_media::open(&written.0).unwrap();
    assert_eq!(media.facts().picture.clone().unwrap().codec, Codec::H264);
}

#[test]
fn when_every_encoder_fails_the_file_is_not_started() {
    let written = Written::new("none.mp4");
    let settings = EncodeSettings {
        encoders: vec!["no_such_encoder", "gif"],
        ..settings()
    };

    assert!(FileEncoder::create(&written.0, &settings).is_err());
}

#[test]
fn a_bitrate_holds_the_file_near_a_size() {
    let size = |picture_bits: Option<u64>, name: &str| {
        let written = Written::new(name);
        let settings = EncodeSettings {
            picture_bits,
            encoders: vec!["libx264"],
            sound: vec![EncodedSound {
                format: SoundFormat {
                    sample_rate: 48_000,
                    channels: 2,
                },
                title: None,
            }],
            sound_bits: picture_bits.map(|_| 64_000),
            ..settings()
        };
        let mut encoder = FileEncoder::create(&written.0, &settings).unwrap();
        for frame in 0..90 {
            encoder.write_sound(0, &vec![0.25; 3200]).unwrap();
            encoder.write_frame(&noise(frame)).unwrap();
        }
        encoder.finish().unwrap();
        std::fs::metadata(&written.0).unwrap().len()
    };

    // Three seconds at 400 kbit/s and 64 of sound are 174 kB.
    let sized = size(Some(400_000), "sized.mp4");
    let by_quality = size(None, "quality.mp4");

    assert!(sized < 260_000, "{sized}");
    assert!(by_quality > sized * 4, "{by_quality} against {sized}");
}

#[test]
fn the_encoders_are_tried_in_the_reference_s_order() {
    assert_eq!(
        encoders::order(PictureCodec::H264),
        ["h264_nvenc", "h264_amf", "h264_mf", "libx264"]
    );
    // The chosen codec on NVIDIA, AMD and Windows's own, then H.264 on
    // the graphics card, then the processor.
    assert_eq!(
        encoders::order(PictureCodec::Hevc),
        [
            "hevc_nvenc",
            "hevc_amf",
            "hevc_mf",
            "h264_nvenc",
            "h264_amf",
            "h264_mf",
            "libx265",
            "libx264"
        ]
    );
    assert_eq!(
        encoders::order(PictureCodec::Av1),
        [
            "av1_nvenc",
            "av1_amf",
            "av1_mf",
            "h264_nvenc",
            "h264_amf",
            "h264_mf",
            "libsvtav1",
            "libx264"
        ]
    );
    assert_eq!(
        settings().with_codec(PictureCodec::Av1).encoders[0],
        "av1_nvenc"
    );
}

#[test]
fn a_gif_holds_the_pictures_in_their_colours_and_no_sound() {
    let written = Written::new("made.gif");
    let red = flat([230, 30, 20]);
    let blue = flat([20, 40, 220]);
    let mut encoder =
        GifEncoder::create(&written.0, 320, 240, FrameRate::new(10, 1), &[&red, &blue]).unwrap();
    for frame in 0..20 {
        encoder
            .write_frame(if frame < 10 { &red } else { &blue })
            .unwrap();
    }
    encoder.finish().unwrap();

    let media = recorder_media::open(&written.0).unwrap();
    let facts = media.facts();
    let picture = facts.picture.as_ref().unwrap();
    assert_eq!(picture.codec, Codec::Other("gif".into()));
    assert_eq!((picture.width, picture.height), (320, 240));
    assert!(facts.sound_tracks.is_empty());
    assert!(
        facts.length.abs_diff(Duration::from_secs(2)) < Duration::from_millis(150),
        "{:?}",
        facts.length
    );
    let mut decoder = media.decoder(DecodeOptions::default()).unwrap();
    let mut middles = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        if let Decoded::Picture(picture) = decoded {
            let middle = ((picture.height / 2 * picture.width + picture.width / 2) * 4) as usize;
            middles.push([
                picture.bgra[middle + 2],
                picture.bgra[middle + 1],
                picture.bgra[middle],
            ]);
        }
    }
    assert_eq!(middles.len(), 20);
    // The palette is made from the pictures, so their colours are kept.
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 8);
    assert!(near(middles[3], [230, 30, 20]), "{:?}", middles[3]);
    assert!(near(middles[16], [20, 40, 220]), "{:?}", middles[16]);
}

#[test]
fn a_gif_of_many_colours_stays_close_to_them() {
    let written = Written::new("ramp.gif");
    // Red rising left to right, green rising top to bottom.
    let mut ramp = Vec::with_capacity(320 * 240 * 4);
    for y in 0..240u32 {
        for x in 0..320u32 {
            ramp.extend([64, (y * 255 / 239) as u8, (x * 255 / 319) as u8, 255]);
        }
    }
    let mut encoder =
        GifEncoder::create(&written.0, 320, 240, FrameRate::new(10, 1), &[&ramp]).unwrap();
    encoder.write_frame(&ramp).unwrap();
    encoder.finish().unwrap();

    let media = recorder_media::open(&written.0).unwrap();
    let mut decoder = media.decoder(DecodeOptions::default()).unwrap();
    let Some(Decoded::Picture(picture)) = decoder.next().unwrap() else {
        panic!("the GIF has no picture");
    };
    // Averaged over the picture, a pixel is within a few levels of what
    // it was: 256 colours and a dither, not eight colours.
    let off: u64 = picture
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(ramp.as_chunks::<4>().0)
        .map(|(a, b)| (0..3).map(|c| u64::from(a[c].abs_diff(b[c]))).sum::<u64>())
        .sum();
    let mean = off as f64 / (320. * 240. * 3.);
    assert!(mean < 6., "{mean}");
}
