//! Sound in the editor (#70): each recorded track's level and mute, for
//! the video or a part, the fades, an added sound's chip, and a video
//! joined at the end, seen in the window and heard in the export.

use gpui_kit::{ScrollDelta, point, px};
use recorder_media::SoundFormat;
use recorder_media::testing::TestSound;

use super::*;
use crate::editor::sound::{
    ADD_CLIP, ADD_SOUND, AS_THE_VIDEO, CHIPS, FADE_IN, FADE_IN_SLIDER, FADE_OUT, LEVEL,
    LEVEL_SLIDER, MUTE, PickedFile, SHEET, TILE, TRACK, WHOSE, chip_id, remove_id,
};

const FORMAT: SoundFormat = SoundFormat {
    sample_rate: 48_000,
    channels: 2,
};
/// How loud a test video's tones are in stereo.
const TONE: f32 = 0.125 * std::f32::consts::FRAC_1_SQRT_2;

impl Fixture {
    /// Puts a video with three sound tracks (440, 880 and 1320 Hz), the
    /// second and third titled, in the recordings folder.
    fn put_tracks(&self, path: &str, seconds: u32) -> PathBuf {
        let made = TestVideo {
            seconds,
            sound_tracks: 3,
            sound_track_titles: vec![String::new(), "Game".into(), "Microphone".into()],
            ..TestVideo::new(TestCodec::H264)
        }
        .make();
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(made.path(), &path).unwrap();
        path
    }
}

/// The editor on a four-second video with three tracks, its sound sheet
/// open.
fn the_sheet(f: &mut Fixture, cx: &mut TestAppContext) -> PathBuf {
    let video = f.put_tracks("Deadlock/a.mp4", 4);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| is_shown(PICTURE, cx));
    click(TILE, cx);
    video
}

fn checked(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| window.find(id).checked() == Some(true))
}

/// Drags a slider's handle from its middle to `share` of its width.
fn slide(id: impl Into<ElementId>, share: f32, cx: &mut TestAppContext) {
    let id = id.into();
    let bounds = in_window(cx, |window, _| window.find(id).bounds());
    let from = bounds.center();
    let to = point(bounds.origin.x + bounds.size.width * share, from.y);
    in_window(cx, |window, cx| window.drag(from, to, cx));
}

/// What the sound chips say, from the first added.
fn chips(cx: &mut TestAppContext) -> Vec<String> {
    let mut said = Vec::new();
    while is_shown(chip_id(said.len()), cx) {
        said.push(label(chip_id(said.len()), cx));
    }
    said
}

/// The left channel of each sound track of a file.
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

/// How loud the pitch `hertz` is in `samples` between two times, in
/// seconds.
fn loudness(samples: &[f32], hertz: f64, from: f64, to: f64) -> f32 {
    let frame = |seconds: f64| (seconds * 48_000.0).round() as usize;
    let heard = &samples[frame(from)..frame(to).min(samples.len())];
    let turn = std::f64::consts::TAU * hertz / 48_000.0;
    let (mut real, mut imaginary) = (0.0, 0.0);
    for (place, sample) in heard.iter().enumerate() {
        real += f64::from(*sample) * (turn * place as f64).cos();
        imaginary += f64::from(*sample) * (turn * place as f64).sin();
    }
    (2.0 * real.hypot(imaginary) / heard.len() as f64) as f32
}

fn near(loudness: f32, expected: f32) -> bool {
    (loudness - expected).abs() < 0.012
}

fn export(cx: &mut TestAppContext) {
    click(EXPORT, cx);
    click(crate::editor::export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));
    click(crate::editor::export_panel::DONE, cx);
}

#[gpui_kit::test]
fn the_sound_tile_shows_each_recorded_track_with_its_level(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    the_sheet(&mut f, cx);

    assert!(is_shown(SHEET, cx));
    assert_eq!(shown(WHOSE, cx), "For the whole video");
    assert_eq!(shown((TRACK, 0usize), cx), "Full mix");
    assert_eq!(shown((TRACK, 1usize), cx), "Game");
    assert_eq!(shown((TRACK, 2usize), cx), "Microphone");
    assert!(!is_shown((TRACK, 3usize), cx));
    for track in 0..3usize {
        assert_eq!(shown((LEVEL, track), cx), "100%");
        assert!(!checked((MUTE, track), cx));
    }
    assert_eq!(shown(FADE_IN, cx), "0.0 s");
    assert_eq!(shown(FADE_OUT, cx), "0.0 s");

    // Escape closes the sheet.
    press("escape", cx);
    assert!(!is_shown(SHEET, cx));
}

#[gpui_kit::test]
fn a_muted_track_and_a_louder_one_are_what_the_export_holds(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    the_sheet(&mut f, cx);

    click((MUTE, 1usize), cx);
    // Three quarters of the way along a slider from 0 to 200%.
    slide((LEVEL_SLIDER, 2usize), 0.75, cx);

    assert!(checked((MUTE, 1usize), cx));
    assert_eq!(shown((LEVEL, 2usize), cx), "150%");
    export(cx);

    let export = f.folder().join("Deadlock/a (edited).mp4");
    let tracks = tracks(&export);
    assert_eq!(tracks.len(), 3);
    // The mix: no recorded mix, no Game, the Microphone at 150%.
    assert!(near(loudness(&tracks[0], 440., 0.3, 3.7), 0.));
    assert!(near(loudness(&tracks[0], 880., 0.3, 3.7), 0.));
    assert!(near(loudness(&tracks[0], 1320., 0.3, 3.7), TONE * 1.5));
    assert!(near(loudness(&tracks[1], 880., 0.3, 3.7), 0.));
    assert!(near(loudness(&tracks[2], 1320., 0.3, 3.7), TONE * 1.5));

    // Each change was one undo step.
    click(UNDO, cx);
    assert_eq!(shown((LEVEL, 2usize), cx), "100%");
    click(UNDO, cx);
    assert!(!checked((MUTE, 1usize), cx));
}

#[gpui_kit::test]
fn a_chosen_part_has_levels_of_its_own_until_it_is_given_the_video_s(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    the_sheet(&mut f, cx);
    press("right", cx);
    press("right", cx);
    click(SPLIT, cx);

    click(part_id(1), cx);
    assert_eq!(shown(WHOSE, cx), "For the chosen part");
    assert!(is_disabled(AS_THE_VIDEO, cx));
    click((MUTE, 0usize), cx);

    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0, own sound"]
    );
    click(part_id(1), cx);
    assert!(!checked((MUTE, 0usize), cx), "the video's levels");
    click(part_id(1), cx);
    assert!(checked((MUTE, 0usize), cx));

    click(AS_THE_VIDEO, cx);
    assert!(!checked((MUTE, 0usize), cx));
    assert_eq!(parts(cx), ["Part 1 of 2, 0:02.0", "Part 2 of 2, 0:02.0"]);
}

#[gpui_kit::test]
fn the_edit_fades_in_and_out_and_the_export_holds_the_fades(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    the_sheet(&mut f, cx);

    // A slider from nothing to ten seconds.
    slide(FADE_IN_SLIDER, 0.2, cx);
    assert_eq!(shown(FADE_IN, cx), "2.0 s");
    slide(FADE_IN_SLIDER, 1.5, cx);
    assert_eq!(shown(FADE_IN, cx), "10.0 s", "ten seconds at most");
    click(UNDO, cx);
    assert_eq!(shown(FADE_IN, cx), "2.0 s");
    export(cx);

    let mix = &tracks(&f.folder().join("Deadlock/a (edited).mp4"))[0];
    assert!(near(loudness(mix, 440., 0.45, 0.55), TONE / 4.));
    assert!(near(loudness(mix, 440., 2.2, 3.8), TONE));
}

#[gpui_kit::test]
fn an_added_sound_shows_as_a_chip_and_stays_put_when_a_part_goes(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let sound = TestSound {
        hertz: 1000,
        seconds: 2,
    }
    .make();
    let music = f.folder().join("music.wav");
    fs::copy(sound.path(), &music).unwrap();
    the_sheet(&mut f, cx);
    cx.update(|cx| cx.set_global(PickedFile(music.clone())));
    press("right", cx);
    click(SPLIT, cx);
    press("right", cx);

    click(ADD_SOUND, cx);

    assert_eq!(chips(cx), ["Sound music.wav, 0:02.0 to 0:04.0"]);
    // The first second goes; the sound stays at two seconds in.
    click(part_id(0), cx);
    click(DELETE, cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:03.0"]);
    assert_eq!(chips(cx), ["Sound music.wav, 0:02.0 to 0:03.0"]);
    assert!(is_shown(CHIPS, cx));
    export(cx);

    let mix = &tracks(&f.folder().join("Deadlock/a (edited).mp4"))[0];
    assert!(near(loudness(mix, 1000., 0.2, 1.9), 0.));
    assert!(near(loudness(mix, 1000., 2.1, 2.9), TONE));

    // The sound's row is at the foot of the sheet.
    in_window(cx, |window, cx| {
        let down = ScrollDelta::Pixels(point(px(0.), px(-2000.)));
        window.scroll(SHEET, down, cx);
    });
    click(remove_id(0), cx);
    assert!(chips(cx).is_empty());
}

#[gpui_kit::test]
fn a_sound_file_that_cannot_be_read_is_not_added(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let words = f.folder().join("notes.txt");
    fs::write(&words, "not a sound").unwrap();
    the_sheet(&mut f, cx);
    cx.update(|cx| cx.set_global(PickedFile(words)));

    click(ADD_SOUND, cx);

    assert!(chips(cx).is_empty());
    assert!(shown(EXPORT_STATE, cx).starts_with("The sound could not be added"));
}

#[gpui_kit::test]
fn another_video_is_joined_at_the_end_and_played_after_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let other = f.put_video("Deadlock/b.mp4", 2);
    the_sheet(&mut f, cx);
    cx.update(|cx| cx.set_global(PickedFile(other)));

    click(ADD_CLIP, cx);

    assert_eq!(
        parts(cx),
        ["Part 1 of 2, 0:04.0", "Part 2 of 2, 0:02.0, from b"]
    );
    assert_eq!(shown(TIME, cx), "0:00.0 / 0:06.0");
    press("end", cx);
    until("went to the end", cx, |cx| playhead(cx) > 5.5);
    export(cx);

    let export = f.folder().join("Deadlock/a (edited).mp4");
    let length = recorder_media::open(&export).unwrap().facts().length;
    assert!(length.abs_diff(Duration::from_secs(6)) < Duration::from_millis(60));

    click(UNDO, cx);
    assert_eq!(parts(cx), ["Part 1 of 1, 0:04.0"]);
}

#[gpui_kit::test]
fn the_sound_of_an_edit_is_in_its_draft(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = the_sheet(&mut f, cx);
    click((MUTE, 2usize), cx);

    click(BACK, cx);
    click(crate::editor::drafts::LEAVE, cx);
    cx.update(|cx| crate::editor::open(video.clone(), cx));
    cx.run_until_parked();
    click(crate::editor::drafts::CONTINUE, cx);
    click(TILE, cx);

    assert!(checked((MUTE, 2usize), cx));
}

#[gpui_kit::test]
fn the_sound_sheet_takes_the_place_of_another_sheet_and_gives_it_up(cx: &mut TestAppContext) {
    use crate::editor::{pace, transitions, vertical, zoom};
    let mut f = Fixture::new();
    the_sheet(&mut f, cx);
    assert!(is_shown(SHEET, cx));

    // One sheet beside the picture at a time.
    for (tile, sheet) in [
        (pace::SPEED, pace::SHEET),
        (zoom::TILE, zoom::SHEET),
        (transitions::TILE, transitions::SHEET),
        (vertical::TILE, vertical::SHEET),
    ] {
        click(tile, cx);
        assert!(is_shown(sheet, cx), "{sheet} opens");
        assert!(
            !is_shown(SHEET, cx),
            "{sheet} takes the sound sheet's place"
        );
        click(TILE, cx);
        assert!(is_shown(SHEET, cx));
        assert!(
            !is_shown(sheet, cx),
            "the sound sheet takes {sheet}'s place"
        );
    }
}
