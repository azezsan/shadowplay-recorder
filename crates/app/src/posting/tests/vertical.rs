//! Vertical 9:16 in the share panel (#67): offered once a site is
//! picked, remembered per site, on for TikTok and Instagram from the
//! start, and drawn by the editor's renderer into a copy of exactly 1080
//! by 1920.

use recorder_core::edit::Edit;
use recorder_core::edit::vertical::Vertical;
use recorder_media::{DecodeOptions, Decoded, Picture};
use recorder_render::{EditFrames, Size};

use super::*;
use crate::share::vertical::{BLURRED, CROP, ORIGINAL, ROW};

fn is_selected(id: &'static str, cx: &mut TestAppContext) -> bool {
    in_window(cx, |window, _| window.find(id).selected() == Some(true))
}

/// A video's first picture, at normal brightness.
fn first_picture(video: &Path) -> Picture {
    let media = recorder_media::open(video).unwrap();
    let mut decoder = media.decoder(DecodeOptions::default()).unwrap();
    loop {
        if let Decoded::Picture(picture) = decoder.next().unwrap().expect("a picture") {
            return picture;
        }
    }
}

fn colour_at(picture: &Picture, x: u32, y: u32) -> [u8; 3] {
    let at = ((y * picture.width + x) * 4) as usize;
    [picture.bgra[at + 2], picture.bgra[at + 1], picture.bgra[at]]
}

#[gpui_kit::test]
fn the_vertical_form_is_offered_once_a_site_is_picked(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.start(cx);
    cx.update(|cx| share::open(video.clone(), cx));
    cx.run_until_parked();
    assert!(!is_shown(ROW, cx), "nothing is offered before a site is");

    click(site_id("x"), cx);

    assert!(is_shown(ROW, cx));
    assert_eq!(text(ORIGINAL, cx), "Original");
    assert_eq!(text(CROP, cx), "Crop");
    assert_eq!(text(BLURRED, cx), "Blurred background");
    // X shows a video in its own shape unless asked.
    assert!(is_selected(ORIGINAL, cx));
}

#[gpui_kit::test]
fn a_new_install_has_it_on_for_tiktok_and_instagram_with_the_blurred_background(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.start(cx);
    cx.update(|cx| share::open(video.clone(), cx));
    cx.run_until_parked();

    for site in ["tiktok", "instagram"] {
        click(site_id(site), cx);
        assert!(is_selected(BLURRED, cx), "{site}");
    }
    for site in ["x", "youtube"] {
        click(site_id(site), cx);
        assert!(is_selected(ORIGINAL, cx), "{site}");
    }
}

#[gpui_kit::test]
fn the_choice_is_remembered_per_site(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_to_x(&video, cx);

    click(CROP, cx);
    assert!(is_selected(CROP, cx));
    click(site_id("tiktok"), cx);
    click(ORIGINAL, cx);

    // Another site keeps its own, and coming back finds this one's.
    click(site_id("instagram"), cx);
    assert!(is_selected(BLURRED, cx));
    click(site_id("x"), cx);
    assert!(is_selected(CROP, cx));
    click(site_id("tiktok"), cx);
    assert!(is_selected(ORIGINAL, cx));

    let remembered = f.remembered();
    assert_eq!(remembered.vertical("x"), Some(Vertical::CROP));
    assert_eq!(remembered.vertical("tiktok"), None);
    assert_eq!(remembered.vertical("instagram"), Some(Vertical::Blurred));
}

#[gpui_kit::test]
fn a_vertical_post_goes_up_as_1080_by_1920_drawn_by_the_editors_renderer(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 1);
    f.share_to_x(&video, cx);
    click(BLURRED, cx);

    click(POST, cx);
    until_line(IN_PANEL, PRESS_POST, cx);

    let attached = f.world().attached.clone();
    assert_eq!(attached.len(), 1);
    let copy = &attached[0];
    let name = copy.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.ends_with(" x 9x16 blurred.mp4"), "{name}");
    let picture = first_picture(copy);
    assert_eq!((picture.width, picture.height), (1080, 1920));

    // The editor draws the same frame for the same form.
    let length = recorder_media::open(&video).unwrap().facts().length;
    let mut edit = Edit::of(&video, length);
    edit.set_vertical(Some(Vertical::Blurred));
    let renderer = crate::renderer::shared().expect("a renderer");
    let mut frames = EditFrames::open(&renderer, &edit, u32::MAX).unwrap();
    let drawn = frames.frame(Duration::ZERO, Size::new(1080, 1920)).unwrap();
    for (x, y) in [(540, 100), (100, 960), (540, 960), (980, 960), (540, 1800)] {
        let (a, b) = (colour_at(&picture, x, y), colour_at(&drawn, x, y));
        let apart = (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap();
        assert!(apart <= 24, "at {x}, {y}: {a:?} against {b:?}");
    }
}

#[test]
fn everywhere_makes_a_file_in_its_own_shape_for_x_and_one_upright_for_the_others() {
    use recorder_core::posting::everywhere;
    use recorder_core::share::{Cut, Source, Work};

    let posting = Posting::new(None, PathBuf::from("copies"));
    let sites = everywhere::sites();
    let limits: Vec<Limits> = sites.iter().map(|site| site.limits).collect();
    let source = Source {
        bytes: 80 * 1024 * 1024,
        length: Duration::from_secs(600),
        width: 1920,
        height: 1080,
        frames_per_second: 60.,
        sound: None,
    };

    let files = posting.everywhere_files(&sites, &source, true, Cut::whole(source.length), &limits);

    let names: Vec<&str> = sites.iter().map(|site| site.name).collect();
    let goes_to =
        |at: usize| -> Vec<&str> { files[at].0.sites.iter().map(|s| names[*s]).collect() };
    assert_eq!(files.len(), 2);
    assert_eq!(goes_to(0), ["x"]);
    assert_eq!(files[0].2, None);
    assert_eq!(goes_to(1), ["tiktok", "instagram"]);
    assert_eq!(files[1].2, Some(Vertical::Blurred));
    let Work::Encode(upright) = files[1].0.plan.work else {
        panic!("an upright file is drawn");
    };
    assert_eq!((upright.width, upright.height), (1080, 1920));
    // One cut for all: what X takes.
    assert_eq!(files[0].0.plan.cut, files[1].0.plan.cut);
    assert_eq!(files[1].0.plan.cut.length(), x::LIMITS.longest);
}
