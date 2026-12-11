//! The picture editor as a person uses it (#72): opened on a screenshot,
//! worked with clicks, drags and keys, and read from the picture the
//! preview shows and from the file Save writes. The screenshots are made
//! when the tests run.

use std::fs;
use std::time::{Duration, Instant};

use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, Point, TestAppContext, point};
use recorder_core::edit::colours::Look;
use recorder_core::edit::picture::{Shape, ShapeMark};
use recorder_core::settings::Settings;
use tempfile::TempDir;

use super::tools::*;
use super::*;
use crate::app::tests::{click, shown, start_app_with};

/// The app with a recordings folder in a temp folder.
struct Fixture {
    dir: TempDir,
    files: LibraryFiles,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("videos")).unwrap();
        let files = LibraryFiles::in_folder(&dir.path().join("data"));
        Self { dir, files }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("videos").canonicalize().unwrap()
    }

    /// Puts a 320 by 240 screenshot in the recordings folder: four
    /// coloured quarters, red, green, blue and white from the top left,
    /// with a fine black and white check over the top left one's middle.
    fn put_screenshot(&self, path: &str) -> PathBuf {
        let picture = image::RgbImage::from_fn(320, 240, |x, y| {
            if (40..120).contains(&x) && (30..90).contains(&y) {
                let light = (x / 2 + y / 2) % 2 == 0;
                return image::Rgb(if light { [255; 3] } else { [0; 3] });
            }
            image::Rgb(match (x < 160, y < 120) {
                (true, true) => [200, 30, 30],
                (false, true) => [30, 200, 30],
                (true, false) => [30, 30, 200],
                (false, false) => [230, 230, 230],
            })
        });
        let path = self.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        picture.save(&path).unwrap();
        path
    }

    /// Starts the app and opens the picture editor on `picture`, once it
    /// shows the picture.
    fn edit(&mut self, picture: &Path, cx: &mut TestAppContext) {
        let settings = Settings {
            recordings_folder: Some(self.folder().to_string_lossy().into_owned()),
            ..Settings::default()
        };
        let settings = crate::settings::SettingsStore::detached(settings);
        start_app_with(settings, self.files.clone(), None, false, cx);
        cx.update(|cx| open(picture.to_path_buf(), cx));
        until("showed the picture", cx, |cx| is_shown(PICTURE, cx));
    }
}

fn until(what: &str, cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let started = Instant::now();
    while !done(cx) {
        assert!(
            started.elapsed() < crate::window::testing::REAL_WORK_WITHIN,
            "never {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
}

fn in_window<R>(cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    let window = cx.windows()[0];
    let result = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    result
}

fn is_shown(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| {
        window.try_find(id).is_some_and(|element| element.visible())
    })
}

fn is_disabled(id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(cx, |window, _| window.find(id).disabled() == Some(true))
}

fn label(id: impl Into<ElementId>, cx: &mut TestAppContext) -> String {
    let id = id.into();
    in_window(cx, |window, _| {
        window.find(id).label().unwrap_or_default().to_string()
    })
}

fn press(key: &str, cx: &mut TestAppContext) {
    in_window(cx, |window, cx| window.press(key, cx));
}

/// The picture the preview shows: its size and its BGRA bytes.
struct Shown {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

impl Shown {
    /// The colour (red, green, blue) at a place, as shares of the width
    /// and the height.
    fn at(&self, (x, y): (f32, f32)) -> [u8; 3] {
        let x = ((self.width as f32 * x) as u32).min(self.width - 1);
        let y = ((self.height as f32 * y) as u32).min(self.height - 1);
        let at = ((y * self.width + x) * 4) as usize;
        [self.bgra[at + 2], self.bgra[at + 1], self.bgra[at]]
    }

    /// Whether a line of `colour` runs through a place: a line is two
    /// pixels thick here, so the pixels around the place are looked at
    /// too.
    fn line_at(&self, (x, y): (f32, f32), colour: [u8; 3]) -> bool {
        let (x, y) = (
            (self.width as f32 * x) as i32,
            (self.height as f32 * y) as i32,
        );
        (-1..=1).any(|dx| {
            (-1..=1).any(|dy| {
                let (x, y) = (
                    (x + dx).clamp(0, self.width as i32 - 1),
                    (y + dy).clamp(0, self.height as i32 - 1),
                );
                let at = ((y as u32 * self.width + x as u32) * 4) as usize;
                near(
                    [self.bgra[at + 2], self.bgra[at + 1], self.bgra[at]],
                    colour,
                )
            })
        })
    }

    /// How much there is to see in a stretch: the mean step in brightness
    /// from each pixel to the next along its row, in levels of 255.
    fn detail(&self, ((left, top), (right, bottom)): ((f32, f32), (f32, f32))) -> f64 {
        let across = (self.width as f32 * left) as u32..(self.width as f32 * right) as u32;
        let down = (self.height as f32 * top) as u32..(self.height as f32 * bottom) as u32;
        let light = |x: u32, y: u32| {
            let at = ((y * self.width + x) * 4) as usize;
            self.bgra[at..at + 3]
                .iter()
                .map(|c| f64::from(*c))
                .sum::<f64>()
                / 3.0
        };
        let (mut sum, mut steps) = (0.0, 0.0);
        for y in down {
            for x in across.start..across.end - 1 {
                sum += (light(x, y) - light(x + 1, y)).abs();
                steps += 1.0;
            }
        }
        sum / steps
    }
}

fn shown_picture(cx: &mut TestAppContext) -> Shown {
    in_window(cx, |_, cx| {
        let editor = shown_editor(cx).expect("an editor");
        let editor = editor.read(cx);
        let (image, _) = editor.open.as_ref()?.shown.as_ref()?.clone();
        let size = image.size(0);
        Some(Shown {
            width: size.width.0 as u32,
            height: size.height.0 as u32,
            bgra: image.as_bytes(0)?.to_vec(),
        })
    })
    .expect("a picture on show")
}

/// Waits for the preview to show a picture of this size.
fn until_shown_at(width: u32, height: u32, cx: &mut TestAppContext) {
    until(&format!("showed {width}×{height}"), cx, |cx| {
        let shown = shown_picture(cx);
        (shown.width, shown.height) == (width, height)
    });
}

/// Waits for the preview to draw the edit as it now is.
fn until_drawn(cx: &mut TestAppContext) {
    until("drew the edit", cx, |cx| {
        in_window(cx, |_, cx| {
            let editor = shown_editor(cx).unwrap();
            let editor = editor.read(cx);
            let open = editor.open.as_ref().unwrap();
            open.shown
                .as_ref()
                .is_some_and(|(_, edit)| *edit == PictureEditor::edit_to_show(open))
        })
    });
}

/// Drags over the preview from one place in the picture on show to
/// another, each as shares of its width and height.
fn drag_over_the_picture(from: (f32, f32), to: (f32, f32), cx: &mut TestAppContext) {
    let shown = shown_picture(cx);
    let area = in_window(cx, |window, _| window.find(PREVIEW).bounds());
    let shape = shown.width as f32 / shown.height as f32;
    let picture = crate::editor::zoom::picture_in(area, shape);
    let place = |(x, y): (f32, f32)| -> Point<Pixels> {
        point(
            picture.origin.x + picture.size.width * x,
            picture.origin.y + picture.size.height * y,
        )
    };
    in_window(cx, |window, cx| window.drag(place(from), place(to), cx));
}

fn names(f: &Fixture, folder: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(f.folder().join(folder))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

const GREEN: [u8; 3] = [30, 200, 30];
const BLUE: [u8; 3] = [30, 30, 200];
const WHITE: [u8; 3] = [230, 230, 230];

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 12)
}

#[gpui_kit::test]
fn a_screenshot_opens_as_it_is_with_nothing_to_save(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);

    assert_eq!(shown(TITLE, cx), "Edit a");
    let shown = shown_picture(cx);
    assert_eq!((shown.width, shown.height), (320, 240));
    assert!(near(shown.at((0.9, 0.1)), GREEN));
    assert!(near(shown.at((0.1, 0.9)), BLUE));
    assert!(is_disabled(SAVE, cx));
    assert!(is_disabled(UNDO, cx));
    for tile in [CROP, TEXT, DRAW, SHAPES, BLUR, COLOURS] {
        assert!(!is_disabled(tile, cx), "{tile}");
    }
    assert!(!is_shown(PANEL, cx));
}

#[gpui_kit::test]
fn each_shape_crops_the_picture_at_once(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);

    click(CROP, cx);
    assert_eq!(shown(HINT, cx), "Drag over the picture to crop it");
    click(shape_id(Shape::Square), cx);
    until_drawn(cx);

    // While the crop is worked on the whole picture shows, with the crop
    // outlined.
    assert_eq!(
        (shown_picture(cx).width, shown_picture(cx).height),
        (320, 240)
    );
    assert!(is_shown(OUTLINE, cx));

    // Out of the tool, the picture is cropped.
    press("escape", cx);
    until_shown_at(240, 240, cx);
    // 40 pixels are cut from the left: the green begins at 120 of 240.
    let shown = shown_picture(cx);
    assert!(near(shown.at((0.49, 0.8)), BLUE));
    assert!(near(shown.at((0.51, 0.8)), WHITE));
    assert!(!is_disabled(SAVE, cx));

    click(CROP, cx);
    click(shape_id(Shape::Tall), cx);
    click(CROP, cx);
    until_shown_at(135, 240, cx);

    click(CROP, cx);
    click(shape_id(Shape::Wide), cx);
    click(CROP, cx);
    until_shown_at(320, 180, cx);

    // And the whole picture back.
    click(CROP, cx);
    click(WHOLE, cx);
    click(CROP, cx);
    until_shown_at(320, 240, cx);
}

#[gpui_kit::test]
fn a_free_crop_is_dragged_over_the_picture(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);

    click(CROP, cx);
    assert!(!is_shown(OUTLINE, cx), "nothing is cropped yet");
    drag_over_the_picture((0.5, 0.5), (1.0, 1.0), cx);
    click(CROP, cx);

    until_shown_at(160, 120, cx);
    let shown = shown_picture(cx);
    assert!(near(shown.at((0.5, 0.5)), WHITE));

    // A drag in a shape keeps the shape: the bottom right quarter is
    // 160 by 120, the square that holds it 160 by 160.
    click(CROP, cx);
    click(shape_id(Shape::Square), cx);
    drag_over_the_picture((0.5, 0.5), (1.0, 1.0), cx);
    click(CROP, cx);
    until_shown_at(160, 160, cx);
}

#[gpui_kit::test]
fn undo_and_redo_take_back_a_crop_and_make_it_again(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    click(CROP, cx);
    click(shape_id(Shape::Square), cx);
    click(CROP, cx);
    until_shown_at(240, 240, cx);

    click(UNDO, cx);
    until_shown_at(320, 240, cx);
    assert!(is_disabled(SAVE, cx));

    press("ctrl-y", cx);
    until_shown_at(240, 240, cx);
    press("ctrl-z", cx);
    until_shown_at(320, 240, cx);
    press("ctrl-shift-z", cx);
    until_shown_at(240, 240, cx);
}

// ---- Text, blur and colours, as on a video ----

#[gpui_kit::test]
fn a_text_is_added_typed_and_styled_and_its_typing_is_one_undo_step(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    let before = shown_picture(cx);

    click(TEXT, cx);
    click(ADD_TEXT, cx);
    assert_eq!(label(text_id(0), cx), "Text 1: empty");
    // An empty text draws nothing and is nothing to save.
    assert!(is_disabled(SAVE, cx));

    // The words have the keyboard: letters are typed, not keys.
    for letter in ["G", "G"] {
        in_window(cx, |window, cx| window.input(letter, cx));
    }
    until_drawn(cx);
    assert_eq!(label(text_id(0), cx), "Text 1: GG");
    let typed = shown_picture(cx);
    let middle = ((0.4, 0.4), (0.6, 0.6));
    assert!(
        typed.detail(middle) > before.detail(middle) + 5.0,
        "the words are drawn in the middle"
    );
    assert!(!is_disabled(SAVE, cx));

    // A style, a place and a colour, as on a video.
    click(style_id(1), cx);
    click(place_id(0), cx);
    until_drawn(cx);
    let at_the_top = shown_picture(cx);
    assert!(at_the_top.detail(((0.3, 0.05), (0.7, 0.25))) > 5.0);
    assert!(at_the_top.detail(middle) < typed.detail(middle));

    // Undo takes back the place, the style, then all of the typing.
    click(UNDO, cx);
    click(UNDO, cx);
    click(UNDO, cx);
    until_drawn(cx);
    assert_eq!(label(text_id(0), cx), "Text 1: empty");
    click(UNDO, cx);
    assert!(!is_shown(text_id(0), cx));
}

#[gpui_kit::test]
fn delete_takes_the_chosen_text_away(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    click(TEXT, cx);
    click(ADD_TEXT, cx);
    in_window(cx, |window, cx| window.input("x", cx));

    // Escape leaves the words first; then Delete is the editor's.
    press("escape", cx);
    press("delete", cx);

    assert!(!is_shown(text_id(0), cx));
    assert!(is_disabled(SAVE, cx));
}

#[gpui_kit::test]
fn a_box_dragged_with_blur_hides_what_is_under_it(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    // The check over the top left quarter's middle.
    let check = ((0.15, 0.15), (0.35, 0.35));
    assert!(shown_picture(cx).detail(check) > 100.0);

    click(BLUR, cx);
    assert_eq!(shown(HINT, cx), "Drag a box over what to hide");
    drag_over_the_picture((0.1, 0.1), (0.4, 0.4), cx);
    until_drawn(cx);

    assert!(shown_picture(cx).detail(check) < 10.0);
    // What is outside it is as it was.
    assert!(near(shown_picture(cx).at((0.9, 0.9)), WHITE));

    click(REMOVE_BLURS, cx);
    until_drawn(cx);
    assert!(shown_picture(cx).detail(check) > 100.0);
}

#[gpui_kit::test]
fn colours_change_the_whole_picture_and_reset_takes_them_back(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);

    click(COLOURS, cx);
    assert!(is_disabled(RESET, cx));
    click(look_id(Some(Look::BlackAndWhite)), cx);
    until_drawn(cx);

    for place in [(0.1, 0.9), (0.9, 0.1)] {
        let [r, g, b] = shown_picture(cx).at(place);
        assert!(
            r.abs_diff(g) <= 3 && g.abs_diff(b) <= 3,
            "grey at {place:?}"
        );
    }
    assert!(!is_disabled(SAVE, cx));

    click(RESET, cx);
    until_drawn(cx);
    assert!(near(shown_picture(cx).at((0.1, 0.9)), BLUE));
    assert!(is_disabled(SAVE, cx));
}

// ---- Drawing: a pen, and shapes ----

/// The red the pen and the shapes start in.
const MARK: [u8; 3] = [255, 59, 48];

#[gpui_kit::test]
fn a_drag_with_the_pen_draws_a_line(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);

    click(DRAW, cx);
    assert_eq!(shown(HINT, cx), "Drag over the picture to draw");
    drag_over_the_picture((0.55, 0.75), (0.95, 0.75), cx);
    until_drawn(cx);

    let shown = shown_picture(cx);
    assert!(shown.line_at((0.75, 0.75), MARK));
    // Off the line the picture is as it was.
    assert!(near(shown.at((0.75, 0.85)), WHITE));
    assert!(!is_disabled(SAVE, cx));

    // Another colour for the next line.
    click(colour_id(7), cx);
    drag_over_the_picture((0.55, 0.9), (0.95, 0.9), cx);
    until_drawn(cx);
    assert!(shown_picture(cx).line_at((0.75, 0.9), [10, 132, 255]));
}

#[gpui_kit::test]
fn shapes_are_drawn_from_one_corner_of_a_drag_to_the_other(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    click(SHAPES, cx);

    // A rectangle around the bottom right quarter's middle.
    click(mark_shape_id(ShapeMark::Rectangle), cx);
    drag_over_the_picture((0.6, 0.6), (0.9, 0.9), cx);
    until_drawn(cx);
    let shown = shown_picture(cx);
    assert!(shown.line_at((0.75, 0.6), MARK), "its top edge");
    assert!(shown.line_at((0.6, 0.75), MARK), "its left edge");
    assert!(near(shown.at((0.75, 0.75)), WHITE), "inside it");

    // A circle in the top right quarter.
    click(mark_shape_id(ShapeMark::Circle), cx);
    drag_over_the_picture((0.6, 0.1), (0.9, 0.4), cx);
    until_drawn(cx);
    let shown = shown_picture(cx);
    assert!(shown.line_at((0.75, 0.1), MARK), "its top");
    assert!(near(shown.at((0.61, 0.11)), GREEN), "not its corner");

    // An arrow across the bottom left quarter.
    click(mark_shape_id(ShapeMark::Arrow), cx);
    drag_over_the_picture((0.1, 0.9), (0.4, 0.6), cx);
    until_drawn(cx);
    let shown = shown_picture(cx);
    assert!(shown.line_at((0.25, 0.75), MARK), "its middle");
    assert!(near(shown.at((0.25, 0.65)), BLUE), "beside it");

    // Each is one undo step.
    click(UNDO, cx);
    until_drawn(cx);
    assert!(!shown_picture(cx).line_at((0.25, 0.75), MARK));
    assert!(shown_picture(cx).line_at((0.75, 0.6), MARK));
}

#[gpui_kit::test]
fn a_click_draws_no_shape_and_escape_lets_go_of_the_tool(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    click(SHAPES, cx);

    drag_over_the_picture((0.5, 0.5), (0.501, 0.501), cx);
    assert!(is_disabled(SAVE, cx));

    press("escape", cx);
    assert!(!is_shown(PANEL, cx));
    // A drag with no tool does nothing.
    drag_over_the_picture((0.1, 0.1), (0.9, 0.9), cx);
    assert!(is_disabled(SAVE, cx));
    // Escape never leaves.
    press("escape", cx);
    assert!(is_shown(EDITOR, cx));
}

#[gpui_kit::test]
fn marks_are_drawn_on_the_picture_where_it_is_cropped(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    // Only the bottom right quarter is kept.
    click(CROP, cx);
    drag_over_the_picture((0.5, 0.5), (1.0, 1.0), cx);
    click(CROP, cx);
    until_shown_at(160, 120, cx);

    click(DRAW, cx);
    drag_over_the_picture((0.1, 0.5), (0.9, 0.5), cx);
    until_drawn(cx);
    assert!(shown_picture(cx).line_at((0.5, 0.5), MARK));

    // On the whole picture it is in the bottom right quarter.
    click(CROP, cx);
    until_shown_at(320, 240, cx);
    let shown = shown_picture(cx);
    assert!(shown.line_at((0.75, 0.75), MARK));
    assert!(near(shown.at((0.25, 0.75)), BLUE));
}

// ---- Save ----

/// Waits for the editor to say what became of a save.
fn until_said(cx: &mut TestAppContext) -> String {
    until("said what became of the save", cx, |cx| is_shown(SAID, cx));
    shown(SAID, cx)
}

#[gpui_kit::test]
fn save_writes_a_new_picture_beside_the_original(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/Deadlock 2026-12-10 21-03-11.png");
    let original = fs::read(&picture).unwrap();
    f.edit(&picture, cx);
    click(CROP, cx);
    click(shape_id(Shape::Square), cx);
    click(DRAW, cx);
    drag_over_the_picture((0.1, 0.5), (0.9, 0.5), cx);

    click(SAVE, cx);

    assert_eq!(
        until_said(cx),
        "Saved as Deadlock 2026-12-10 21-03-11 (edited).png"
    );
    assert_eq!(
        names(&f, "Deadlock"),
        [
            "Deadlock 2026-12-10 21-03-11 (edited).png",
            "Deadlock 2026-12-10 21-03-11.png"
        ]
    );
    assert_eq!(
        fs::read(&picture).unwrap(),
        original,
        "the original is untouched"
    );

    // The saved picture is the edit at full size: square, with the line.
    let saved = image::open(
        f.folder()
            .join("Deadlock/Deadlock 2026-12-10 21-03-11 (edited).png"),
    )
    .unwrap()
    .into_rgb8();
    assert_eq!(saved.dimensions(), (240, 240));
    let line = (90..=150).any(|y| near(saved.get_pixel(120, y).0, MARK));
    assert!(line, "the line is in the saved picture");
    assert!(near(saved.get_pixel(60, 200).0, BLUE));
    assert!(near(saved.get_pixel(180, 200).0, WHITE));

    // It is listed as a screenshot the app made.
    let file = f
        .folder()
        .join("Deadlock/Deadlock 2026-12-10 21-03-11 (edited).png");
    let kind = f.files.index(|index| index.made_as(&file));
    assert_eq!(kind, Some(recorder_core::library::Kind::Screenshot));
}

#[gpui_kit::test]
fn a_second_save_never_replaces_the_first(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    click(CROP, cx);
    click(shape_id(Shape::Square), cx);
    click(SAVE, cx);
    assert_eq!(until_said(cx), "Saved as a (edited).png");

    click(shape_id(Shape::Wide), cx);
    // A change says nothing of the save before it.
    assert!(!is_shown(SAID, cx));
    press("ctrl-s", cx);

    assert_eq!(until_said(cx), "Saved as a (edited) (2).png");
    assert_eq!(
        names(&f, "Deadlock"),
        ["a (edited) (2).png", "a (edited).png", "a.png"]
    );
    let first = image::open(f.folder().join("Deadlock/a (edited).png")).unwrap();
    let second = image::open(f.folder().join("Deadlock/a (edited) (2).png")).unwrap();
    assert_eq!((first.width(), first.height()), (240, 240));
    assert_eq!((second.width(), second.height()), (320, 180));
}

#[gpui_kit::test]
fn a_save_that_cannot_be_written_says_so_and_leaves_nothing(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let picture = f.put_screenshot("Deadlock/a.png");
    f.edit(&picture, cx);
    click(COLOURS, cx);
    click(look_id(Some(Look::Sepia)), cx);
    // Every name a save could take is taken by a folder.
    fs::create_dir(f.folder().join("Deadlock/a (edited).png.part")).unwrap();

    click(SAVE, cx);

    assert!(until_said(cx).starts_with("Couldn't save the picture: "));
    assert_eq!(names(&f, "Deadlock"), ["a (edited).png.part", "a.png"]);
    assert!(!is_disabled(SAVE, cx), "it can be tried again");
}
