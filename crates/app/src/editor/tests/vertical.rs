//! Vertical 9:16 in the editor (#67): the tile's sheet offers the
//! picture as it is, a crop with a position, and the blurred background;
//! the preview takes the frame's shape and an export is 1080 by 1920.

use super::*;
use crate::editor::vertical::{BLURRED, CROP, ORIGINAL, POSITION, SHEET, TILE};
use recorder_core::edit::keys::Request;
use recorder_core::edit::vertical::Vertical;

fn is_selected(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| window.find(id).selected() == Some(true))
}

/// The size of the picture the preview shows.
fn preview_size(cx: &mut TestAppContext) -> Option<(u32, u32)> {
    in_window(cx, |_, cx| {
        let editor = crate::editor::zoom::shown_editor(cx)?;
        let picture = editor
            .read(cx)
            .open
            .as_ref()?
            .playback
            .as_ref()?
            .picture()?;
        let size = picture.size(0);
        Some((size.width.0 as u32, size.height.0 as u32))
    })
}

/// Asks the editor for something, as a control of the sheet would.
fn ask(request: Request, cx: &mut TestAppContext) {
    in_window(cx, |_, cx| {
        let editor = crate::editor::zoom::shown_editor(cx).expect("an editor");
        editor.update(cx, |editor, cx| editor.ask(request, cx));
    });
}

fn vertical_now(cx: &mut TestAppContext) -> Option<Vertical> {
    in_window(cx, |_, cx| {
        let editor = crate::editor::zoom::shown_editor(cx)?;
        editor.read(cx).open.as_ref()?.history.edit().vertical
    })
}

#[gpui_kit::test]
fn the_tile_offers_original_crop_with_a_position_and_blurred_background(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.edit(&video, cx);
    assert_eq!(label(TILE, cx), "9:16");
    assert!(!is_shown(SHEET, cx));

    click(TILE, cx);

    assert!(is_shown(SHEET, cx));
    assert_eq!(label(ORIGINAL, cx), "Original");
    assert_eq!(label(CROP, cx), "Crop");
    assert_eq!(label(BLURRED, cx), "Blurred background");
    assert!(is_selected(ORIGINAL, cx));
    assert!(!is_shown(POSITION, cx), "a position is for a crop");

    click(CROP, cx);

    assert!(is_selected(CROP, cx) && !is_selected(ORIGINAL, cx));
    assert!(is_shown(POSITION, cx));
    assert_eq!(vertical_now(cx), Some(Vertical::CROP));

    // The position slider asks for the crop at another place.
    ask(
        Request::Vertical(Some(Vertical::Crop { position: 0.0 })),
        cx,
    );
    assert_eq!(vertical_now(cx), Some(Vertical::Crop { position: 0.0 }));

    click(BLURRED, cx);
    assert!(is_selected(BLURRED, cx));
    assert!(!is_shown(POSITION, cx));

    // Each was one change.
    press("ctrl-z", cx);
    assert_eq!(vertical_now(cx), Some(Vertical::Crop { position: 0.0 }));
    press("ctrl-z", cx);
    press("ctrl-z", cx);
    assert_eq!(vertical_now(cx), None);
    assert!(is_selected(ORIGINAL, cx));

    // The tile closes the sheet; Escape does too.
    click(TILE, cx);
    assert!(!is_shown(SHEET, cx));
    click(TILE, cx);
    press("escape", cx);
    assert!(!is_shown(SHEET, cx));
}

#[gpui_kit::test]
fn the_preview_stands_upright_once_the_edit_is_vertical(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.edit(&video, cx);
    until("showed the preview", cx, |cx| {
        preview_size(cx).is_some_and(|(w, h)| w > h)
    });

    click(TILE, cx);
    click(BLURRED, cx);

    until("showed a 9:16 frame", cx, |cx| {
        preview_size(cx).is_some_and(|(w, h)| w * 16 == h * 9)
    });

    click(ORIGINAL, cx);
    until("showed the picture's own shape", cx, |cx| {
        preview_size(cx).is_some_and(|(w, h)| w > h)
    });
}

#[gpui_kit::test]
fn a_vertical_export_is_1080_by_1920(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 1);
    f.edit(&video, cx);
    click(TILE, cx);
    click(CROP, cx);

    click(EXPORT, cx);
    click(export_panel::START, cx);
    until("exported", cx, |cx| is_shown(EXPORT_STATE, cx));

    let export = f.folder().join("Deadlock/a (edited).mp4");
    let media = recorder_media::open(&export).unwrap();
    let picture = media.facts().picture.clone().unwrap();
    assert_eq!((picture.width, picture.height), (1080, 1920));
}
