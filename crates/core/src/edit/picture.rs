//! An edit of a screenshot (#72): a picture cropped, written and drawn on,
//! with parts of it hidden and its colours changed, saved as a new picture
//! beside the original.
//!
//! It is plain data, as a video's [`Edit`](super::Edit) is, and the
//! renderer draws it the way it draws a video's frame: what a text, a blur
//! and colours are, and how they look, is the same here as there
//! (`text`, `blur`, `colours`). What only a picture has is here: the crop,
//! with its shapes, and the marks drawn on it with a pen or as shapes.
//!
//! Every place is a share of the whole picture's width or height, counted
//! from its top left, whatever is cropped. [`PictureEdit::dressed`] gives
//! the same things as shares of the cropped picture, which is what is
//! drawn.

use std::io;
use std::path::{Path, PathBuf};

use super::Area;
use super::colours::Colours;
use super::text::{Colour, Text};

/// A crop's side is never smaller than this share of the picture's side.
pub const SMALLEST_CROP: f64 = 0.05;
/// How thick a new mark's line is, as a share of the picture's height.
pub const THICKNESS: f64 = 0.008;
/// The colour a mark is drawn in until another is picked: the red a
/// text is offered.
pub const MARK_COLOUR: Colour = Colour::OFFERED[4].1;
/// A pen's line keeps a point only this far from the one before, as a
/// share of the picture's height: a drag gives many more.
pub const PEN_STEP: f64 = 0.002;
/// An arrow's head: how long its two strokes are, as a share of the
/// arrow's length, and never longer than `HEAD_LONGEST` of the picture's
/// height.
pub const HEAD_SHARE: f64 = 0.3;
pub const HEAD_LONGEST: f64 = 0.08;
/// No more blurs than the renderer takes in one picture.
pub const MOST_BLURS: usize = super::blur::MOST_BLURS;

/// The shapes a crop can have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Shape {
    /// Any shape at all.
    #[default]
    Free,
    /// 16:9, wide.
    Wide,
    /// 9:16, tall.
    Tall,
    /// 1:1.
    Square,
}

impl Shape {
    pub const ALL: [Shape; 4] = [Shape::Free, Shape::Wide, Shape::Tall, Shape::Square];

    pub fn name(self) -> &'static str {
        match self {
            Shape::Free => "Free",
            Shape::Wide => "16:9",
            Shape::Tall => "9:16",
            Shape::Square => "1:1",
        }
    }

    /// The width over the height, in pixels. `None` for any shape.
    pub fn ratio(self) -> Option<f64> {
        match self {
            Shape::Free => None,
            Shape::Wide => Some(16.0 / 9.0),
            Shape::Tall => Some(9.0 / 16.0),
            Shape::Square => Some(1.0),
        }
    }
}

/// What a mark is: a line drawn with the pen, or a shape.
#[derive(Clone, Debug, PartialEq)]
pub enum Stroke {
    /// Through these places, in order.
    Pen(Vec<(f64, f64)>),
    /// From its tail to its head, which has the point.
    Arrow { from: (f64, f64), to: (f64, f64) },
    /// The circle, or the ellipse, that fills this area.
    Circle(Area),
    /// The outline of this area.
    Rectangle(Area),
}

/// The shapes a mark can be drawn as. The pen is not one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShapeMark {
    #[default]
    Arrow,
    Circle,
    Rectangle,
}

impl ShapeMark {
    pub const ALL: [ShapeMark; 3] = [ShapeMark::Arrow, ShapeMark::Circle, ShapeMark::Rectangle];

    pub fn name(self) -> &'static str {
        match self {
            ShapeMark::Arrow => "Arrow",
            ShapeMark::Circle => "Circle",
            ShapeMark::Rectangle => "Rectangle",
        }
    }

    /// The mark a drag from one place to another draws. `None` for what
    /// is too small to be anything but a click.
    pub fn drawn(self, from: (f64, f64), to: (f64, f64)) -> Option<Stroke> {
        let (from, to) = (inside(from), inside(to));
        let length = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
        if length < super::blur::A_CLICK {
            return None;
        }
        let area = || {
            let (left, top) = (from.0.min(to.0), from.1.min(to.1));
            Area {
                left,
                top,
                width: (to.0 - from.0).abs(),
                height: (to.1 - from.1).abs(),
            }
        };
        Some(match self {
            ShapeMark::Arrow => Stroke::Arrow { from, to },
            ShapeMark::Circle => Stroke::Circle(area()),
            ShapeMark::Rectangle => Stroke::Rectangle(area()),
        })
    }
}

/// A line or a shape drawn on the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub stroke: Stroke,
    pub colour: Colour,
    /// How thick its line is, as a share of the picture's height.
    pub thickness: f64,
}

/// A screenshot and what is done to it.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureEdit {
    pub source: PathBuf,
    /// The picture's size in pixels: what a crop's shape is measured on.
    pub width: u32,
    pub height: u32,
    /// What is kept of the picture. `None` keeps all of it.
    pub crop: Option<Area>,
    /// Laid over the picture, the last on top. When a text shows is no
    /// part of a picture: every text shows.
    pub texts: Vec<Text>,
    /// What is hidden.
    pub blurs: Vec<Area>,
    pub colours: Colours,
    /// Drawn over the picture, in the order they were drawn, under the
    /// texts.
    pub marks: Vec<Mark>,
}

/// What a picture edit draws, with every place a share of the cropped
/// picture: what the renderer is handed.
#[derive(Clone, Debug, PartialEq)]
pub struct Dressed {
    /// What is kept of the picture, as shares of the whole of it.
    pub crop: Area,
    pub blurs: Vec<Area>,
    pub colours: Colours,
    pub marks: Vec<Mark>,
    pub texts: Vec<Text>,
}

impl PictureEdit {
    /// The whole picture at `source`, `width` by `height` pixels, as it is.
    pub fn of(source: &Path, width: u32, height: u32) -> Self {
        Self {
            source: source.to_path_buf(),
            width,
            height,
            crop: None,
            texts: Vec::new(),
            blurs: Vec::new(),
            colours: Colours::default(),
            marks: Vec::new(),
        }
    }

    /// Whether anything is done to the picture: whether saving it makes
    /// a picture that differs from the original.
    pub fn changes_anything(&self) -> bool {
        self.crop.is_some()
            || self.texts.iter().any(Text::has_words)
            || !self.blurs.is_empty()
            || !self.colours.changes_nothing()
            || !self.marks.is_empty()
    }

    // ---- Crop ----

    /// The width over the height of a share of the picture, for a shape
    /// of `ratio` in pixels.
    fn share_ratio(&self, ratio: f64) -> f64 {
        ratio * f64::from(self.height.max(1)) / f64::from(self.width.max(1))
    }

    /// Crops to the largest area of `shape` there is, in the middle of
    /// the picture. Free takes the crop away. Returns whether the edit
    /// changed.
    pub fn crop_to(&mut self, shape: Shape) -> bool {
        let crop = shape.ratio().map(|ratio| {
            let ratio = self.share_ratio(ratio);
            let (width, height) = if ratio <= 1.0 {
                (ratio, 1.0)
            } else {
                (1.0, 1.0 / ratio)
            };
            Area {
                left: (1.0 - width) / 2.0,
                top: (1.0 - height) / 2.0,
                width,
                height,
            }
        });
        self.set_crop(crop)
    }

    /// The crop a drag from one place to another asks for, in `shape`.
    /// A shape that is not free gives the area of that shape around the
    /// middle of what was drawn that holds all of it, made smaller where
    /// the picture is too small for it, and moved to lie inside it.
    /// `None` for a drag too small to be anything but a click.
    pub fn crop_drawn(&self, shape: Shape, from: (f64, f64), to: (f64, f64)) -> Option<Area> {
        let (from, to) = (inside(from), inside(to));
        let (width, height) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
        if width < SMALLEST_CROP && height < SMALLEST_CROP {
            return None;
        }
        let middle = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        let (width, height) = match shape.ratio() {
            None => (width.max(SMALLEST_CROP), height.max(SMALLEST_CROP)),
            Some(ratio) => {
                let ratio = self.share_ratio(ratio);
                // As wide as holds what was drawn, then no larger than
                // the picture.
                let wide = width.max(height * ratio).max(SMALLEST_CROP);
                let wide = wide.min(1.0).min(ratio);
                (wide, wide / ratio)
            }
        };
        let place = |middle: f64, side: f64| (middle - side / 2.0).clamp(0.0, 1.0 - side);
        Some(Area {
            left: place(middle.0, width),
            top: place(middle.1, height),
            width,
            height,
        })
    }

    /// Crops to `crop`, or with `None` keeps the whole picture. Returns
    /// whether the edit changed.
    pub fn set_crop(&mut self, crop: Option<Area>) -> bool {
        let crop = crop.filter(|area| *area != Area::WHOLE);
        let changed = self.crop != crop;
        self.crop = crop;
        changed
    }

    /// The size in pixels of what is saved: the cropped picture.
    pub fn size(&self) -> (u32, u32) {
        let crop = self.crop.unwrap_or(Area::WHOLE);
        let side =
            |share: f64, of: u32| ((share * f64::from(of)).round() as u32).clamp(1, of.max(1));
        (side(crop.width, self.width), side(crop.height, self.height))
    }

    // ---- Text ----

    /// Adds a text with no words yet, in the middle. Returns its place.
    pub fn add_text(&mut self) -> usize {
        self.texts.push(Text {
            place: super::text::Place::Middle,
            ..Text::default()
        });
        self.texts.len() - 1
    }

    /// Puts `text` in place of the one at `place`. Returns whether the
    /// edit changed.
    pub fn put_text(&mut self, place: usize, text: Text) -> bool {
        match self.texts.get_mut(place) {
            Some(was) if *was != text => {
                *was = text;
                true
            }
            _ => false,
        }
    }

    pub fn delete_text(&mut self, place: usize) -> bool {
        if place < self.texts.len() {
            self.texts.remove(place);
            true
        } else {
            false
        }
    }

    // ---- Blur ----

    /// Hides what is in `area`. Refused once there are
    /// [`MOST_BLURS`]. Returns whether the edit changed.
    pub fn add_blur(&mut self, area: Area) -> bool {
        if self.blurs.len() >= MOST_BLURS {
            return false;
        }
        self.blurs.push(area);
        true
    }

    pub fn delete_blur(&mut self, place: usize) -> bool {
        if place < self.blurs.len() {
            self.blurs.remove(place);
            true
        } else {
            false
        }
    }

    // ---- Colours ----

    /// Puts the picture in `colours`. Returns whether the edit changed.
    pub fn set_colours(&mut self, colours: Colours) -> bool {
        let colours = colours.within_range();
        let changed = self.colours != colours;
        self.colours = colours;
        changed
    }

    // ---- Marks ----

    /// Draws `stroke` in `colour`. Returns whether the edit changed.
    pub fn add_mark(&mut self, stroke: Stroke, colour: Colour) -> bool {
        self.marks.push(Mark {
            stroke,
            colour,
            thickness: THICKNESS,
        });
        true
    }

    pub fn delete_mark(&mut self, place: usize) -> bool {
        if place < self.marks.len() {
            self.marks.remove(place);
            true
        } else {
            false
        }
    }

    // ---- Drawn ----

    /// What the picture shows once it is cropped, everything placed on
    /// the cropped picture. A mark's thickness and a text's size stay
    /// shares of the whole picture's height, so cropping does not make
    /// them larger.
    pub fn dressed(&self) -> Dressed {
        let crop = self.crop.unwrap_or(Area::WHOLE);
        let point =
            |(x, y): (f64, f64)| ((x - crop.left) / crop.width, (y - crop.top) / crop.height);
        let area = |a: &Area| Area {
            left: (a.left - crop.left) / crop.width,
            top: (a.top - crop.top) / crop.height,
            width: a.width / crop.width,
            height: a.height / crop.height,
        };
        let marks = self
            .marks
            .iter()
            .map(|mark| Mark {
                stroke: match &mark.stroke {
                    Stroke::Pen(points) => Stroke::Pen(points.iter().copied().map(point).collect()),
                    Stroke::Arrow { from, to } => Stroke::Arrow {
                        from: point(*from),
                        to: point(*to),
                    },
                    Stroke::Circle(a) => Stroke::Circle(area(a)),
                    Stroke::Rectangle(a) => Stroke::Rectangle(area(a)),
                },
                colour: mark.colour,
                thickness: mark.thickness / crop.height,
            })
            .collect();
        let texts = self
            .texts
            .iter()
            .filter(|text| text.has_words())
            .map(|text| Text {
                size: text.size / crop.height,
                ..text.clone()
            })
            .collect();
        Dressed {
            crop,
            blurs: self.blurs.iter().map(area).collect(),
            colours: self.colours,
            marks,
            texts,
        }
    }

    /// The place in the whole picture of a place in the cropped one: where
    /// a press on the picture as it is shown lands.
    pub fn uncropped(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let crop = self.crop.unwrap_or(Area::WHOLE);
        (crop.left + x * crop.width, crop.top + y * crop.height)
    }
}

/// A pen's line: the places of a drag, each kept only when it is
/// [`PEN_STEP`] from the last one kept, and the last always. `None` for
/// a drag that went nowhere.
pub fn pen_line(places: &[(f64, f64)]) -> Option<Stroke> {
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for &place in places {
        let place = inside(place);
        match kept.last() {
            Some(last) if distance(*last, place) < PEN_STEP => {}
            _ => kept.push(place),
        }
    }
    if let (Some(&last), Some(&end)) = (kept.last(), places.last())
        && last != inside(end)
    {
        kept.push(inside(end));
    }
    (kept.len() >= 2).then_some(Stroke::Pen(kept))
}

fn distance(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn inside((x, y): (f64, f64)) -> (f64, f64) {
    (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))
}

/// The name a picture edit of `source` is written under until it is
/// whole: beside the source, `name (edited).png.part`.
pub fn temporary(source: &Path) -> PathBuf {
    super::export::temporary_as(source, SAVED_EXTENSION)
}

/// Gives the whole picture at `temporary` its name beside `source`:
/// `name (edited).png`, or `name (edited) (2).png` and so on when that is
/// taken. Nothing is ever replaced. Returns the picture's path.
pub fn keep(temporary: &Path, source: &Path) -> io::Result<PathBuf> {
    super::export::keep_as(temporary, source, SAVED_EXTENSION)
}

/// What can be asked of the picture editor from the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureRequest {
    Undo,
    Redo,
    Save,
    /// Escape: out of typing, then out of the tool. It never leaves.
    StepBack,
    /// Takes away the chosen text.
    Delete,
}

/// What a key asks of the picture editor. `key` is the key's name as GPUI
/// gives it. A key the editor does not use is `None`.
pub fn picture_key_request(key: &str, control: bool, shift: bool) -> Option<PictureRequest> {
    use PictureRequest::*;
    if control {
        return match (key, shift) {
            ("z", false) => Some(Undo),
            ("z", true) | ("y", false) => Some(Redo),
            ("s", false) => Some(Save),
            _ => None,
        };
    }
    Some(match key {
        "escape" => StepBack,
        "delete" | "backspace" => Delete,
        _ => return None,
    })
}

/// What an edited picture is saved as, whatever the original was.
pub const SAVED_EXTENSION: &str = "png";

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;
    use crate::edit::colours::Look;

    /// A 1920 by 1080 screenshot.
    fn screenshot() -> PictureEdit {
        PictureEdit::of(Path::new("Deadlock 2026-12-10 21-03-11.png"), 1920, 1080)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn an_untouched_picture_changes_nothing_and_keeps_its_size() {
        let edit = screenshot();
        assert!(!edit.changes_anything());
        assert_eq!(edit.size(), (1920, 1080));
    }

    #[test]
    fn each_shape_crops_the_largest_area_of_its_shape_in_the_middle() {
        let mut edit = screenshot();

        assert!(!edit.crop_to(Shape::Wide), "the picture is 16:9 already");
        assert_eq!(edit.crop, None);

        assert!(edit.crop_to(Shape::Square));
        assert_eq!(edit.size(), (1080, 1080));
        let crop = edit.crop.unwrap();
        assert!(close(crop.left, 420.0 / 1920.0) && close(crop.top, 0.0));

        assert!(edit.crop_to(Shape::Tall));
        // 1080 × 9 / 16 = 607.5
        assert_eq!(edit.size(), (608, 1080));
        let crop = edit.crop.unwrap();
        assert!(close(crop.left + crop.width / 2.0, 0.5));

        assert!(edit.crop_to(Shape::Free));
        assert_eq!(edit.crop, None);
        assert!(!edit.changes_anything());
    }

    #[test]
    fn a_tall_picture_crops_to_16_by_9_across_its_width() {
        let mut edit = PictureEdit::of(Path::new("a.png"), 1080, 1920);
        assert!(edit.crop_to(Shape::Wide));
        // 1080 × 9 / 16 = 607.5
        assert_eq!(edit.size(), (1080, 608));
    }

    #[test]
    fn a_free_drag_crops_to_what_was_drawn() {
        let edit = screenshot();
        let crop = edit
            .crop_drawn(Shape::Free, (0.6, 0.7), (0.1, 0.2))
            .unwrap();
        assert!(close(crop.left, 0.1) && close(crop.top, 0.2));
        assert!(close(crop.width, 0.5) && close(crop.height, 0.5));
    }

    #[test]
    fn a_drag_in_a_shape_keeps_the_shape_and_holds_what_was_drawn() {
        let mut edit = screenshot();
        // 480 by 270 pixels drawn, a square asked for: 480 by 480 around
        // its middle.
        let crop = edit
            .crop_drawn(Shape::Square, (0.25, 0.25), (0.5, 0.5))
            .unwrap();
        assert!(close(crop.width, 0.25) && close(crop.height, 480.0 / 1080.0));
        assert!(close(crop.left + crop.width / 2.0, 0.375));
        assert!(close(crop.top + crop.height / 2.0, 0.375));
        edit.set_crop(Some(crop));
        assert_eq!(edit.size(), (480, 480));

        // Near the edge it is moved in, and it is never larger than the
        // picture.
        let crop = edit
            .crop_drawn(Shape::Tall, (0.9, 0.0), (1.0, 1.0))
            .unwrap();
        assert!(close(crop.height, 1.0));
        assert!(close(crop.left + crop.width, 1.0));
    }

    #[test]
    fn a_click_is_no_crop() {
        let edit = screenshot();
        assert_eq!(edit.crop_drawn(Shape::Free, (0.5, 0.5), (0.51, 0.52)), None);
        assert_eq!(edit.crop_drawn(Shape::Square, (0.5, 0.5), (0.5, 0.5)), None);
    }

    #[test]
    fn a_crop_of_the_whole_picture_is_no_crop() {
        let mut edit = screenshot();
        assert!(!edit.set_crop(Some(Area::WHOLE)));
        assert_eq!(edit.crop, None);
    }

    #[test]
    fn every_kind_of_change_counts_and_an_empty_text_does_not() {
        let mut edit = screenshot();
        let place = edit.add_text();
        assert!(
            !edit.changes_anything(),
            "a text without words draws nothing"
        );
        let mut text = edit.texts[place].clone();
        text.words = "gg".into();
        assert!(edit.put_text(place, text));
        assert!(edit.changes_anything());

        let mut edit = screenshot();
        assert!(edit.add_blur(Area::times(2.0)));
        assert!(edit.changes_anything());

        let mut edit = screenshot();
        let colours = Colours {
            look: Some(crate::edit::colours::Chosen {
                look: Look::Sepia,
                strength: 1.0,
            }),
            ..Colours::default()
        };
        assert!(edit.set_colours(colours));
        assert!(edit.changes_anything());

        let mut edit = screenshot();
        let arrow = ShapeMark::Arrow.drawn((0.1, 0.1), (0.4, 0.4)).unwrap();
        assert!(edit.add_mark(arrow, MARK_COLOUR));
        assert!(edit.changes_anything());
    }

    #[test]
    fn no_more_blurs_than_the_renderer_takes() {
        let mut edit = screenshot();
        for _ in 0..MOST_BLURS {
            assert!(edit.add_blur(Area::times(2.0)));
        }
        assert!(!edit.add_blur(Area::times(2.0)));
    }

    #[test]
    fn a_shape_is_drawn_from_one_corner_to_the_other() {
        assert_eq!(
            ShapeMark::Rectangle.drawn((0.5, 0.6), (0.2, 0.1)),
            Some(Stroke::Rectangle(Area {
                left: 0.2,
                top: 0.1,
                width: 0.3,
                height: 0.5
            }))
        );
        assert_eq!(
            ShapeMark::Arrow.drawn((0.5, 0.6), (1.5, 0.1)),
            Some(Stroke::Arrow {
                from: (0.5, 0.6),
                to: (1.0, 0.1)
            }),
            "a drag past the picture ends at its edge"
        );
        assert_eq!(ShapeMark::Circle.drawn((0.5, 0.5), (0.501, 0.5)), None);
    }

    #[test]
    fn a_pen_keeps_the_places_of_a_drag_that_are_apart() {
        let places = [
            (0.1, 0.1),
            (0.1005, 0.1),
            (0.2, 0.1),
            (0.2, 0.2),
            (0.2001, 0.2),
        ];
        assert_eq!(
            pen_line(&places),
            Some(Stroke::Pen(vec![
                (0.1, 0.1),
                (0.2, 0.1),
                (0.2, 0.2),
                (0.2001, 0.2)
            ]))
        );
        assert_eq!(pen_line(&[(0.3, 0.3)]), None);
        assert_eq!(
            pen_line(&[(0.3, 0.3), (0.3001, 0.3)]),
            Some(Stroke::Pen(vec![(0.3, 0.3), (0.3001, 0.3)]))
        );
    }

    #[test]
    fn what_is_drawn_is_placed_on_the_cropped_picture() {
        let mut edit = screenshot();
        edit.set_crop(Some(Area {
            left: 0.5,
            top: 0.5,
            width: 0.5,
            height: 0.5,
        }));
        edit.add_blur(Area {
            left: 0.75,
            top: 0.5,
            width: 0.25,
            height: 0.25,
        });
        edit.add_mark(
            Stroke::Arrow {
                from: (0.5, 0.5),
                to: (1.0, 0.75),
            },
            MARK_COLOUR,
        );
        let place = edit.add_text();
        edit.texts[place].words = "gg".into();
        edit.add_text();

        let dressed = edit.dressed();

        assert_eq!(
            dressed.blurs,
            [Area {
                left: 0.5,
                top: 0.0,
                width: 0.5,
                height: 0.5
            }]
        );
        assert_eq!(
            dressed.marks[0].stroke,
            Stroke::Arrow {
                from: (0.0, 0.0),
                to: (1.0, 0.5)
            }
        );
        // As thick, and as large, as on the whole picture: the cropped
        // picture is half as high.
        assert!(close(dressed.marks[0].thickness, THICKNESS * 2.0));
        assert_eq!(dressed.texts.len(), 1, "a text without words is left out");
        assert!(close(dressed.texts[0].size, edit.texts[0].size * 2.0));
        assert_eq!(edit.uncropped((0.5, 0.5)), (0.75, 0.75));
    }

    #[test]
    fn the_result_is_named_beside_the_original_and_never_replaces_a_file() {
        let dir = TempDir::new().unwrap();
        let source = dir.path().join("Deadlock 2026-12-10 21-03-11.png");
        fs::write(&source, b"original").unwrap();

        let first = temporary(&source);
        assert_eq!(
            first.file_name().unwrap(),
            "Deadlock 2026-12-10 21-03-11 (edited).png.part"
        );
        fs::write(&first, b"one").unwrap();
        let kept = keep(&first, &source).unwrap();
        assert_eq!(
            kept.file_name().unwrap(),
            "Deadlock 2026-12-10 21-03-11 (edited).png"
        );

        let second = temporary(&source);
        fs::write(&second, b"two").unwrap();
        let kept_again = keep(&second, &source).unwrap();
        assert_eq!(
            kept_again.file_name().unwrap(),
            "Deadlock 2026-12-10 21-03-11 (edited) (2).png"
        );
        assert_eq!(fs::read(&kept).unwrap(), b"one");
        assert_eq!(fs::read(&source).unwrap(), b"original");
    }

    #[test]
    fn a_picture_edit_is_undone_and_redone_as_a_video_s_is() {
        let mut history = crate::edit::History::new(screenshot());
        assert!(history.change(|edit| _ = edit.crop_to(Shape::Square)));
        assert!(!history.change(|edit| _ = edit.crop_to(Shape::Square)));
        assert!(history.undo());
        assert_eq!(history.edit(), &screenshot());
        assert!(history.redo());
        assert_eq!(history.edit().size(), (1080, 1080));
    }

    #[test]
    fn the_keys_of_the_picture_editor() {
        use PictureRequest::*;
        let key = |key, control, shift| picture_key_request(key, control, shift);
        assert_eq!(key("z", true, false), Some(Undo));
        assert_eq!(key("z", true, true), Some(Redo));
        assert_eq!(key("y", true, false), Some(Redo));
        assert_eq!(key("s", true, false), Some(Save));
        assert_eq!(key("escape", false, false), Some(StepBack));
        assert_eq!(key("delete", false, false), Some(Delete));
        assert_eq!(key("backspace", false, false), Some(Delete));
        assert_eq!(key("z", false, false), None, "a letter alone is nothing");
        assert_eq!(key("space", false, false), None);
    }

    #[test]
    fn a_jpeg_is_saved_as_a_png() {
        let source = Path::new("folder/Photo.jpg");
        assert_eq!(
            temporary(source),
            Path::new("folder/Photo (edited).png.part")
        );
    }
}
