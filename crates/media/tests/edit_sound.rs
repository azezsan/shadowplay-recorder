//! The sound of an edit, mixed: judged by measuring what comes out. Each
//! sound track of a test video is a steady tone of its own pitch, so how
//! loud a track is in a mix is how loud its pitch is there.

use std::ops::Range;
use std::path::Path;
use std::time::{Duration, Instant};

use recorder_media::testing::{COLOURS, TestCodec, TestFile, TestSound, TestVideo};
use recorder_media::{
    AddedSound, Decoded, EditSound, Pace, Picture, Piece, Player, PlayerOptions, SoundFormat,
    SoundPlan, SoundStretch,
};

const FORMAT: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};
/// How loud a test video's tones are once they are in stereo: FFmpeg's
/// tone is an eighth of full scale in mono, and a mono track is spread
/// over two channels at 3 dB less.
const TONE: f32 = 0.125 * std::f32::consts::FRAC_1_SQRT_2;

fn millis(from: u64, to: u64) -> Range<Duration> {
    Duration::from_millis(from)..Duration::from_millis(to)
}

/// Four seconds with three sound tracks: 440, 880 and 1320 Hz.
fn three_tracks() -> TestFile {
    TestVideo {
        seconds: 4,
        sound_tracks: 3,
        ..TestVideo::new(TestCodec::H264)
    }
    .make()
}

/// All of `file`'s `range` with these weights.
fn stretch(file: &TestFile, range: Range<Duration>, mix: &[f32], own: &[f32]) -> SoundStretch {
    SoundStretch {
        file: file.path().to_path_buf(),
        pieces: vec![Piece::as_it_is(range)],
        mix: mix.to_vec(),
        own: own.to_vec(),
        follows: false,
    }
}

fn plan(stretches: Vec<SoundStretch>) -> SoundPlan {
    SoundPlan {
        stretches,
        added: Vec::new(),
        fade_in: Duration::ZERO,
        fade_out: Duration::ZERO,
    }
}

/// Everything an edit's sound gives, as the left channel of the mix and
/// of each track beside it.
fn all_of(mut sound: EditSound) -> (Vec<f32>, Vec<Vec<f32>>) {
    let mut mix = Vec::new();
    let mut tracks: Vec<Vec<f32>> = Vec::new();
    let mut expected = Duration::ZERO;
    while let Some(block) = sound.next().unwrap() {
        assert!(
            block.at.abs_diff(expected) < Duration::from_micros(50),
            "a block at {:?} where {expected:?} was due",
            block.at
        );
        expected = block.at + Duration::from_secs_f64(block.mix.len() as f64 / 2.0 / 48_000.0);
        mix.extend(block.mix.iter().step_by(2));
        tracks.resize(block.tracks.len(), Vec::new());
        for (track, samples) in block.tracks.iter().enumerate() {
            assert_eq!(samples.len(), block.mix.len());
            tracks[track].extend(samples.iter().step_by(2));
        }
    }
    (mix, tracks)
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

/// The biggest step from one sample to the next: a click is a big one.
fn biggest_step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

fn near(loudness: f32, expected: f32) -> bool {
    (loudness - expected).abs() < 0.008
}

#[test]
fn untouched_sound_is_the_first_track_as_it_was_recorded() {
    let file = three_tracks();
    let plan = plan(vec![stretch(
        &file,
        millis(0, 4000),
        &[1., 0., 0.],
        &[1., 1., 1.],
    )]);

    let sound = EditSound::open(plan, FORMAT, 2).unwrap();
    assert_eq!(sound.length(), Duration::from_secs(4));
    let (mix, tracks) = all_of(sound);

    assert_eq!(mix.len(), 4 * 48_000);
    let middle = millis(500, 3500);
    assert!(near(loudness(&mix, 440., middle.clone()), TONE));
    assert!(near(loudness(&mix, 880., middle.clone()), 0.));
    // Each track beside the mix is itself.
    assert_eq!(tracks.len(), 2);
    assert!(near(loudness(&tracks[0], 880., middle.clone()), TONE));
    assert!(near(loudness(&tracks[1], 1320., middle.clone()), TONE));
    assert!(near(loudness(&tracks[1], 880., middle), 0.));
}

#[test]
fn each_track_is_as_loud_as_its_level_says_in_the_mix_and_by_itself() {
    let file = three_tracks();
    // The second track at half, the third at twice, and no recorded mix.
    let weights = [0., 0.5, 2.];
    let plan = plan(vec![stretch(&file, millis(0, 4000), &weights, &weights)]);

    let (mix, tracks) = all_of(EditSound::open(plan, FORMAT, 2).unwrap());

    let middle = millis(500, 3500);
    assert!(near(loudness(&mix, 440., middle.clone()), 0.));
    assert!(near(loudness(&mix, 880., middle.clone()), TONE / 2.));
    assert!(near(loudness(&mix, 1320., middle.clone()), TONE * 2.));
    assert!(near(loudness(&tracks[0], 880., middle.clone()), TONE / 2.));
    assert!(near(loudness(&tracks[1], 1320., middle), TONE * 2.));
}

#[test]
fn a_muted_track_is_silent() {
    let file = three_tracks();
    let weights = [0., 0., 1.];
    let plan = plan(vec![stretch(&file, millis(0, 4000), &weights, &weights)]);

    let (mix, tracks) = all_of(EditSound::open(plan, FORMAT, 2).unwrap());

    assert!(tracks[0].iter().all(|sample| *sample == 0.0));
    assert!(near(loudness(&mix, 880., millis(500, 3500)), 0.));
    assert!(near(loudness(&mix, 1320., millis(500, 3500)), TONE));
}

#[test]
fn a_part_with_levels_of_its_own_is_heard_at_them_with_no_click_where_it_starts() {
    let file = three_tracks();
    let plan = plan(vec![
        stretch(&file, millis(0, 2000), &[1., 0., 0.], &[1., 1., 1.]),
        SoundStretch {
            follows: true,
            ..stretch(&file, millis(2000, 4000), &[0., 2., 0.], &[0., 2., 0.])
        },
    ]);

    let (mix, _) = all_of(EditSound::open(plan, FORMAT, 2).unwrap());

    assert_eq!(mix.len(), 4 * 48_000);
    assert!(near(loudness(&mix, 440., millis(500, 1900)), TONE));
    assert!(near(loudness(&mix, 880., millis(500, 1900)), 0.));
    assert!(near(loudness(&mix, 440., millis(2100, 3500)), 0.));
    assert!(near(loudness(&mix, 880., millis(2100, 3500)), TONE * 2.));
    // 880 Hz at twice its level steps by 0.021 at most by itself.
    assert!(biggest_step(&mix) < 0.04, "{}", biggest_step(&mix));
}

#[test]
fn a_cut_does_not_click() {
    let file = three_tracks();
    // The tone is at its top where the first stretch ends and at its
    // bottom where the second starts: cut on the sample, that is a step
    // of twice the tone.
    let quarter_turn = Duration::from_micros(568);
    let first = Duration::ZERO..Duration::from_secs(1) + quarter_turn;
    let second = Duration::from_secs(2) + quarter_turn * 3..Duration::from_secs(4);
    let plan = plan(vec![
        stretch(&file, first.clone(), &[1.], &[1.]),
        stretch(&file, second.clone(), &[1.], &[1.]),
    ]);

    let (mix, _) = all_of(EditSound::open(plan, FORMAT, 0).unwrap());

    // 440 Hz steps by 0.0051 at most by itself.
    assert!(biggest_step(&mix) < 0.012, "{}", biggest_step(&mix));
    // The sound is down to nothing on the cut, for a moment only.
    let cut = (first.end.as_secs_f64() * 48_000.0).round() as usize;
    assert!(mix[cut - 2..cut + 2].iter().all(|s| s.abs() < 0.005));
    assert!(near(loudness(&mix, 440., millis(500, 990)), TONE));
    assert!(near(loudness(&mix, 440., millis(1015, 1500)), TONE));
    // The edit's own two ends are left as they are.
    let length = first.end - first.start + second.end - second.start;
    assert_eq!(
        mix.len(),
        (length.as_secs_f64() * 48_000.0).round() as usize
    );
}

#[test]
fn a_stretch_at_twice_the_speed_is_heard_for_half_as_long_at_its_own_pitch() {
    let file = three_tracks();
    let fast = Piece {
        source: millis(0, 4000),
        length: Duration::from_secs(2),
        pace: Pace::Forward { from: 2.0, to: 2.0 },
    };
    let plan = plan(vec![
        SoundStretch {
            pieces: vec![fast],
            ..stretch(&file, millis(0, 4000), &[1.], &[1.])
        },
        // Then a second played backwards: silent.
        SoundStretch {
            pieces: vec![Piece {
                pace: Pace::Backward,
                ..Piece::as_it_is(millis(0, 1000))
            }],
            ..stretch(&file, millis(0, 1000), &[1.], &[1.])
        },
    ]);

    let sound = EditSound::open(plan, FORMAT, 0).unwrap();
    assert_eq!(sound.length(), Duration::from_secs(3));
    let (mix, _) = all_of(sound);

    assert_eq!(mix.len(), 3 * 48_000);
    assert!(near(loudness(&mix, 440., millis(200, 1800)), TONE));
    assert!(loudness(&mix, 880., millis(200, 1800)) < 0.01);
    assert!(mix[2 * 48_000 + 480..].iter().all(|sample| *sample == 0.0));
}

#[test]
fn the_whole_edit_fades_in_and_out() {
    let file = three_tracks();
    let weights = [0., 1., 1.];
    let plan = SoundPlan {
        fade_in: Duration::from_secs(1),
        fade_out: Duration::from_secs(2),
        ..plan(vec![stretch(&file, millis(0, 4000), &weights, &weights)])
    };

    let (mix, tracks) = all_of(EditSound::open(plan, FORMAT, 2).unwrap());

    // A quarter of the way into the fade in, and half-way.
    assert!(near(loudness(&mix, 880., millis(225, 275)), TONE * 0.25));
    assert!(near(loudness(&mix, 880., millis(475, 525)), TONE * 0.5));
    assert!(near(loudness(&mix, 880., millis(1200, 1800)), TONE));
    // Half-way out, and nearly gone.
    assert!(near(loudness(&mix, 880., millis(2975, 3025)), TONE * 0.5));
    assert!(near(loudness(&mix, 880., millis(3775, 3825)), TONE * 0.1));
    assert!(mix[0].abs() < 0.001 && mix[mix.len() - 1].abs() < 0.001);
    // The tracks beside the mix fade with it.
    assert!(near(
        loudness(&tracks[1], 1320., millis(475, 525)),
        TONE * 0.5
    ));
}

#[test]
fn an_added_sound_is_heard_from_its_time_in_the_edit() {
    let file = three_tracks();
    let added = TestSound {
        hertz: 1000,
        seconds: 2,
    }
    .make();
    let plan = SoundPlan {
        added: vec![AddedSound {
            file: added.path().to_path_buf(),
            at: Duration::from_millis(1500),
            from: Duration::ZERO,
            length: Duration::from_secs(2),
        }],
        ..plan(vec![stretch(
            &file,
            millis(0, 4000),
            &[1., 0., 0.],
            &[1., 1., 1.],
        )])
    };

    let (mix, tracks) = all_of(EditSound::open(plan, FORMAT, 2).unwrap());

    assert!(near(loudness(&mix, 1000., millis(500, 1480)), 0.));
    assert!(near(loudness(&mix, 1000., millis(1520, 3480)), TONE));
    assert!(near(loudness(&mix, 1000., millis(3520, 4000)), 0.));
    // The video's own sound goes on under it, and the tracks beside the
    // mix do not hold it.
    assert!(near(loudness(&mix, 440., millis(500, 3500)), TONE));
    assert!(near(loudness(&tracks[0], 1000., millis(1520, 3480)), 0.));
}

#[test]
fn an_added_sound_that_runs_past_the_end_is_cut_off_there() {
    let file = three_tracks();
    let added = TestSound {
        hertz: 1000,
        seconds: 3,
    }
    .make();
    let plan = SoundPlan {
        added: vec![AddedSound {
            file: added.path().to_path_buf(),
            at: Duration::from_millis(3000),
            // From one second into the sound.
            from: Duration::from_secs(1),
            length: Duration::from_secs(2),
        }],
        ..plan(vec![stretch(&file, millis(0, 4000), &[1.], &[1.])])
    };

    let (mix, _) = all_of(EditSound::open(plan, FORMAT, 0).unwrap());

    assert_eq!(mix.len(), 4 * 48_000);
    assert!(near(loudness(&mix, 1000., millis(3020, 3980)), TONE));
    assert!(biggest_step(&mix) < 0.04, "{}", biggest_step(&mix));
}

#[test]
fn a_sound_file_that_is_not_there_fails_rather_than_going_unheard() {
    let file = three_tracks();
    let plan = SoundPlan {
        added: vec![AddedSound {
            file: file.path().with_file_name("no such sound.mp3"),
            at: Duration::ZERO,
            from: Duration::ZERO,
            length: Duration::from_secs(2),
        }],
        ..plan(vec![stretch(&file, millis(0, 4000), &[1.], &[1.])])
    };

    assert!(EditSound::open(plan, FORMAT, 0).is_err());
}

#[test]
fn a_seek_continues_from_a_time_in_the_edit() {
    let file = three_tracks();
    let added = TestSound {
        hertz: 1000,
        seconds: 1,
    }
    .make();
    let plan = SoundPlan {
        added: vec![AddedSound {
            file: added.path().to_path_buf(),
            at: Duration::from_millis(1200),
            from: Duration::ZERO,
            length: Duration::from_secs(1),
        }],
        ..plan(vec![
            stretch(&file, millis(0, 1000), &[1., 0., 0.], &[1., 1., 1.]),
            stretch(&file, millis(2000, 4000), &[0., 1., 0.], &[0., 1., 0.]),
        ])
    };
    let mut sound = EditSound::open(plan, FORMAT, 0).unwrap();

    // Into the second stretch, with the added sound already playing.
    sound.seek(Duration::from_millis(1500)).unwrap();

    let first = sound.next().unwrap().unwrap();
    assert!(first.at.abs_diff(Duration::from_millis(1500)) < Duration::from_micros(50));
    let mut heard: Vec<f32> = first.mix.iter().step_by(2).copied().collect();
    while let Some(block) = sound.next().unwrap() {
        heard.extend(block.mix.iter().step_by(2));
    }
    assert_eq!(heard.len(), 48_000 * 3 / 2);
    assert!(near(loudness(&heard, 880., millis(20, 1400)), TONE));
    assert!(near(loudness(&heard, 440., millis(20, 1400)), 0.));
    // The added sound ends 2.2 s into the edit: 0.7 s from here.
    assert!(near(loudness(&heard, 1000., millis(20, 680)), TONE));
    assert!(near(loudness(&heard, 1000., millis(720, 1400)), 0.));

    // And back to the start.
    sound.seek(Duration::ZERO).unwrap();
    let first = sound.next().unwrap().unwrap();
    assert_eq!(first.at, Duration::ZERO);
}

#[test]
fn stretches_of_two_videos_are_heard_one_after_the_other() {
    let video = three_tracks();
    let other = TestVideo {
        seconds: 2,
        tone: 1000,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let plan = plan(vec![
        stretch(&video, millis(0, 4000), &[1., 0., 0.], &[1., 1., 1.]),
        // The other video has one track: a track it lacks is silent.
        stretch(&other, millis(0, 2000), &[1.], &[1.]),
    ]);

    let sound = EditSound::open(plan, FORMAT, 2).unwrap();
    assert_eq!(sound.length(), Duration::from_secs(6));
    let (mix, tracks) = all_of(sound);

    assert!(near(loudness(&mix, 440., millis(500, 3900)), TONE));
    assert!(near(loudness(&mix, 1000., millis(500, 3900)), 0.));
    assert!(near(loudness(&mix, 1000., millis(4100, 5900)), TONE));
    assert!(near(loudness(&mix, 440., millis(4100, 5900)), 0.));
    assert!(tracks[0][4 * 48_000 + 480..].iter().all(|s| *s == 0.0));
}

#[test]
fn a_video_without_sound_is_silence_under_what_is_added() {
    let silent = TestVideo {
        sound_tracks: 0,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    let added = TestSound {
        hertz: 1000,
        seconds: 2,
    }
    .make();
    let plan = SoundPlan {
        added: vec![AddedSound {
            file: added.path().to_path_buf(),
            at: Duration::ZERO,
            from: Duration::ZERO,
            length: Duration::from_secs(2),
        }],
        ..plan(vec![stretch(&silent, millis(0, 2000), &[], &[])])
    };

    let (mix, _) = all_of(EditSound::open(plan, FORMAT, 0).unwrap());

    assert_eq!(mix.len(), 2 * 48_000);
    assert!(near(loudness(&mix, 1000., millis(100, 1900)), TONE));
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

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "never {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The second video is a different size and a different pitch, and runs
/// green then blue where the first runs red then green.
fn two_videos() -> (TestFile, TestFile) {
    let video = TestVideo::new(TestCodec::H264).make();
    let other = TestVideo {
        seconds: 3,
        width: 160,
        height: 120,
        tone: 1000,
        ..TestVideo::new(TestCodec::H264)
    }
    .make();
    (video, other)
}

/// The parts as clips: each video's parts that follow each other
/// together, each played as recorded.
fn files(parts: &[(&TestFile, Range<Duration>)]) -> Vec<(std::path::PathBuf, Vec<Piece>)> {
    let mut clips: Vec<(std::path::PathBuf, Vec<Piece>)> = Vec::new();
    for (file, range) in parts {
        let piece = Piece::as_it_is(range.clone());
        match clips.last_mut() {
            Some((last, pieces)) if last == file.path() => pieces.push(piece),
            _ => clips.push((file.path().to_path_buf(), vec![piece])),
        }
    }
    clips
}

#[test]
fn the_parts_of_two_videos_are_decoded_as_one() {
    let (video, other) = two_videos();
    let parts = files(&[(&video, millis(0, 2000)), (&other, millis(1000, 3000))]);
    let sound = plan(vec![
        stretch(&video, millis(0, 2000), &[1.], &[1.]),
        stretch(&other, millis(1000, 3000), &[0.5], &[0.5]),
    ]);

    let mut decoder =
        recorder_media::EditDecoder::open(parts, sound, Default::default(), Some(FORMAT)).unwrap();

    assert_eq!(decoder.facts().length, Duration::from_secs(4));
    let mut colours = Vec::new();
    let mut heard = Vec::new();
    let mut widths = Vec::new();
    while let Some(decoded) = decoder.next().unwrap() {
        match decoded {
            Decoded::Picture(picture) => {
                colours.push((picture.starts.as_millis(), colour(&picture)));
                widths.push(picture.width);
            }
            Decoded::Sound(sound) => heard.extend(sound.samples.iter().step_by(2).copied()),
        }
    }
    assert_eq!(colours.len(), 120);
    let at = |millis: u128| {
        colours
            .iter()
            .rfind(|(starts, _)| *starts <= millis)
            .unwrap()
            .1
    };
    assert_eq!(at(500), COLOURS[0]);
    assert_eq!(at(1500), COLOURS[1]);
    // The other video from its second second on: green, then blue.
    assert_eq!(at(2500), COLOURS[1]);
    assert_eq!(at(3500), COLOURS[2]);
    assert_eq!((widths[0], widths[119]), (320, 160));
    assert_eq!(heard.len(), 4 * 48_000);
    assert!(near(loudness(&heard, 440., millis(200, 1900)), TONE));
    assert!(near(loudness(&heard, 1000., millis(2100, 3900)), TONE / 2.));
}

#[test]
fn a_player_plays_an_edit_s_mixed_sound_by_the_sound_clock() {
    let file = three_tracks();
    let parts = files(&[(&file, millis(0, 1000)), (&file, millis(2000, 3000))]);
    let weights = [0., 0., 2.];
    let sound = plan(vec![
        stretch(&file, millis(0, 1000), &weights, &weights),
        stretch(&file, millis(2000, 3000), &weights, &weights),
    ]);
    let options = PlayerOptions {
        sound: Some(FORMAT),
        ..PlayerOptions::default()
    };
    let player = Player::open_edit(parts, sound, options, Box::new(|p| p)).unwrap();
    assert_eq!(player.facts().length, Duration::from_secs(2));
    until("showed a picture", || player.take_picture().is_some());
    player.play();

    // The test is the sound device: ten milliseconds at a go.
    let feed = player.sound_feed();
    let mut chunk = [0f32; 480 * 2];
    let mut heard = Vec::new();
    for _ in 0..190 {
        until("decoded ahead", || {
            player.readout().pictures_waiting >= 2 || player.decoded_to_the_end()
        });
        feed.fill(&mut chunk, Duration::ZERO);
        heard.extend(chunk.iter().step_by(2).copied());
        let _ = player.take_picture();
    }

    // The third track at twice its level, and nothing of the others.
    assert!(near(loudness(&heard, 1320., millis(100, 900)), TONE * 2.));
    assert!(near(loudness(&heard, 1320., millis(1100, 1800)), TONE * 2.));
    assert!(near(loudness(&heard, 440., millis(100, 1800)), 0.));
    let clock = player.position();
    assert!(clock.abs_diff(Duration::from_millis(1900)) < Duration::from_millis(15));
}

#[test]
fn a_sound_file_s_length_is_read() {
    let added = TestSound {
        hertz: 1000,
        seconds: 2,
    }
    .make();

    let facts = recorder_media::open(added.path()).unwrap().facts().clone();

    assert!(facts.picture.is_none());
    assert_eq!(facts.sound_tracks.len(), 1);
    assert!(facts.length.abs_diff(Duration::from_secs(2)) < Duration::from_millis(50));
    let _: &Path = added.path();
}
