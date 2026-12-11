//! Colours (#68): how the video, or one part of it, is made to look.
//!
//! [`Colours`] is the one description of it: a [`Look`] at a strength, and
//! the manual sliders beside it. The edit holds one for the whole video
//! (`Edit::colours`) and a part may hold its own (`Part::colours`), which
//! then takes the place of the video's while that part plays.
//!
//! Whatever a `Colours` holds comes down to one [`Matrix`]
//! ([`Colours::matrix`]): each of red, green and blue of the result is a
//! weighted sum of the picture's three plus a constant, cut off at black
//! and at white. The renderer applies exactly that to every pixel, for the
//! preview and the export alike, so the formulas live here and nowhere
//! else. [`Matrix::apply`] is the same sum for one colour.
//!
//! Everything works on the picture's signal as a screen takes it (sRGB,
//! 0 to 1), after an HDR picture was brought down to normal brightness.

use serde::{Deserialize, Deserializer, Serialize};

use super::Edit;

/// A ready-made way for a video to look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Look {
    Vivid,
    Warm,
    Cool,
    Punchy,
    Soft,
    Faded,
    Film,
    Sunset,
    Mint,
    Sepia,
    BlackAndWhite,
    Noir,
    Night,
}

/// Every look, in the order the editor offers them.
pub const LOOKS: [Look; 13] = [
    Look::Vivid,
    Look::Warm,
    Look::Cool,
    Look::Punchy,
    Look::Soft,
    Look::Faded,
    Look::Film,
    Look::Sunset,
    Look::Mint,
    Look::Sepia,
    Look::BlackAndWhite,
    Look::Noir,
    Look::Night,
];

impl Look {
    /// What the editor calls the look.
    pub fn name(self) -> &'static str {
        match self {
            Look::Vivid => "Vivid",
            Look::Warm => "Warm",
            Look::Cool => "Cool",
            Look::Punchy => "Punchy",
            Look::Soft => "Soft",
            Look::Faded => "Faded",
            Look::Film => "Film",
            Look::Sunset => "Sunset",
            Look::Mint => "Mint",
            Look::Sepia => "Sepia",
            Look::BlackAndWhite => "Black & white",
            Look::Noir => "Noir",
            Look::Night => "Night",
        }
    }

    /// What the look does at full strength.
    fn recipe(self) -> Recipe {
        let plain = Recipe::default();
        match self {
            Look::Vivid => Recipe {
                saturation: 0.35,
                contrast: 0.1,
                ..plain
            },
            Look::Warm => Recipe {
                warmth: 0.5,
                saturation: 0.05,
                ..plain
            },
            Look::Cool => Recipe {
                warmth: -0.5,
                ..plain
            },
            Look::Punchy => Recipe {
                contrast: 0.3,
                saturation: 0.2,
                ..plain
            },
            Look::Soft => Recipe {
                contrast: -0.25,
                brightness: 0.08,
                ..plain
            },
            Look::Faded => Recipe {
                fade: 0.8,
                saturation: -0.25,
                ..plain
            },
            Look::Film => Recipe {
                contrast: 0.15,
                saturation: -0.15,
                warmth: 0.15,
                fade: 0.3,
                ..plain
            },
            Look::Sunset => Recipe {
                warmth: 0.7,
                tint: 0.3,
                saturation: 0.15,
                ..plain
            },
            Look::Mint => Recipe {
                tint: -0.5,
                warmth: -0.15,
                ..plain
            },
            Look::Sepia => Recipe {
                sepia: 1.0,
                ..plain
            },
            Look::BlackAndWhite => Recipe {
                saturation: -1.0,
                ..plain
            },
            Look::Noir => Recipe {
                saturation: -1.0,
                contrast: 0.45,
                brightness: -0.05,
                ..plain
            },
            Look::Night => Recipe {
                brightness: -0.15,
                warmth: -0.45,
                saturation: -0.2,
                contrast: 0.1,
                ..plain
            },
        }
    }
}

/// A look and how much of it is applied.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chosen {
    pub look: Look,
    /// From 0, which leaves the picture as it is, to 1, the whole look.
    pub strength: f64,
}

/// How the video, or one part of it, is made to look. The default changes
/// nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Colours {
    /// A look a version does not know reads as no look, so that a newer
    /// version's draft still opens.
    #[serde(default, deserialize_with = "known_look")]
    pub look: Option<Chosen>,
    /// The manual sliders, each from -1 to 1 with 0 changing nothing. They
    /// are applied after the look.
    #[serde(default)]
    pub brightness: f64,
    #[serde(default)]
    pub contrast: f64,
    #[serde(default)]
    pub saturation: f64,
    /// Above 0 warmer (more red, less blue), below it cooler.
    #[serde(default)]
    pub warmth: f64,
    /// Above 0 towards magenta, below it towards green.
    #[serde(default)]
    pub tint: f64,
}

fn known_look<'de, D: Deserializer<'de>>(stored: D) -> Result<Option<Chosen>, D::Error> {
    let stored = Option::<serde_json::Value>::deserialize(stored)?;
    Ok(stored.and_then(|look| serde_json::from_value(look).ok()))
}

/// One of the manual sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Brightness,
    Contrast,
    Saturation,
    Warmth,
    Tint,
}

/// Every manual slider, in the order the editor shows them.
pub const SLIDERS: [Slider; 5] = [
    Slider::Brightness,
    Slider::Contrast,
    Slider::Saturation,
    Slider::Warmth,
    Slider::Tint,
];

impl Slider {
    pub fn name(self) -> &'static str {
        match self {
            Slider::Brightness => "Brightness",
            Slider::Contrast => "Contrast",
            Slider::Saturation => "Saturation",
            Slider::Warmth => "Warmth",
            Slider::Tint => "Tint",
        }
    }
}

impl Colours {
    /// Where a manual slider stands.
    pub fn slider(&self, slider: Slider) -> f64 {
        match slider {
            Slider::Brightness => self.brightness,
            Slider::Contrast => self.contrast,
            Slider::Saturation => self.saturation,
            Slider::Warmth => self.warmth,
            Slider::Tint => self.tint,
        }
    }

    /// These colours with a manual slider at `value`.
    pub fn with_slider(mut self, slider: Slider, value: f64) -> Self {
        let place = match slider {
            Slider::Brightness => &mut self.brightness,
            Slider::Contrast => &mut self.contrast,
            Slider::Saturation => &mut self.saturation,
            Slider::Warmth => &mut self.warmth,
            Slider::Tint => &mut self.tint,
        };
        *place = value;
        self
    }

    /// These colours with `look` at full strength, or with no look.
    pub fn with_look(mut self, look: Option<Look>) -> Self {
        self.look = look.map(|look| Chosen {
            look,
            strength: 1.0,
        });
        self
    }

    /// These colours with their look at `strength`. Without a look
    /// nothing changes.
    pub fn with_strength(mut self, strength: f64) -> Self {
        if let Some(chosen) = &mut self.look {
            chosen.strength = strength;
        }
        self
    }

    /// Whether the picture is left exactly as it is.
    pub fn changes_nothing(&self) -> bool {
        self.look.is_none_or(|chosen| chosen.strength == 0.0)
            && SLIDERS.iter().all(|slider| self.slider(*slider) == 0.0)
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Every number brought into the range it may have.
    pub(crate) fn within_range(mut self) -> Self {
        let fit = |value: f64, low: f64| {
            if value.is_nan() {
                0.0
            } else {
                value.clamp(low, 1.0)
            }
        };
        if let Some(chosen) = &mut self.look {
            chosen.strength = fit(chosen.strength, 0.0);
        }
        for slider in SLIDERS {
            self = self.with_slider(slider, fit(self.slider(slider), -1.0));
        }
        self
    }

    /// What these colours do to every pixel.
    pub fn matrix(&self) -> Matrix {
        let manual = Recipe {
            brightness: self.brightness,
            contrast: self.contrast,
            saturation: self.saturation,
            warmth: self.warmth,
            tint: self.tint,
            ..Recipe::default()
        };
        let look = match self.look {
            Some(chosen) => chosen.look.recipe().sums().mixed(chosen.strength),
            None => Sums::SAME,
        };
        let sums = look.then(manual.sums());
        Matrix(sums.0.map(|row| row.map(|number| number as f32)))
    }
}

/// What is done to every pixel: row by row, the red, green and blue of the
/// result as `row[0] * red + row[1] * green + row[2] * blue + row[3]`, cut
/// off below 0 and above 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [[f32; 4]; 3]);

impl Matrix {
    /// The matrix that changes nothing.
    pub const SAME: Matrix = Matrix([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// One colour (red, green, blue, each 0 to 1) as the matrix makes it.
    pub fn apply(&self, [red, green, blue]: [f32; 3]) -> [f32; 3] {
        self.0
            .map(|row| (row[0] * red + row[1] * green + row[2] * blue + row[3]).clamp(0.0, 1.0))
    }
}

/// How bright a colour looks: the share each of red, green and blue has in
/// it (BT.709).
const BRIGHTNESS_OF: [f64; 3] = [0.2126, 0.7152, 0.0722];
/// How far the brightness slider moves every colour at its end.
const BRIGHTNESS_REACH: f64 = 0.25;
/// How much contrast the slider adds or takes at its end.
const CONTRAST_REACH: f64 = 0.75;
/// How much warmth moves red up and blue down at its end.
const WARMTH_REACH: f64 = 0.2;
/// How much tint moves green down at its end.
const TINT_REACH: f64 = 0.15;
/// A full fade: black is lifted to this, and white comes down by as much
/// again.
const FADE_LIFT: f64 = 0.12;
/// The colour a white page has in sepia.
const SEPIA: [f64; 3] = [1.0, 0.86, 0.66];

/// Everything a look can be made of: the manual sliders and two more.
#[derive(Clone, Copy, Default)]
struct Recipe {
    brightness: f64,
    contrast: f64,
    saturation: f64,
    warmth: f64,
    tint: f64,
    /// 0 to 1: blacks lifted and whites brought down, as on old film.
    fade: f64,
    /// 0 to 1: how far the picture goes to brown and white.
    sepia: f64,
}

impl Recipe {
    fn sums(&self) -> Sums {
        let gains = [
            1.0 + WARMTH_REACH * self.warmth,
            1.0 - TINT_REACH * self.tint,
            1.0 - WARMTH_REACH * self.warmth,
        ];
        let contrast = 1.0 + CONTRAST_REACH * self.contrast;
        Sums::gains(gains)
            // Each colour moves away from, or towards, its own brightness.
            .then(Sums::towards([1.0; 3], -self.saturation))
            .then(Sums::towards(SEPIA, self.sepia))
            // Around the middle grey, which stays where it is.
            .then(Sums::line(contrast, 0.5 * (1.0 - contrast)))
            .then(Sums::line(1.0, BRIGHTNESS_REACH * self.brightness))
            .then(Sums::line(
                1.0 - 2.0 * FADE_LIFT * self.fade,
                FADE_LIFT * self.fade,
            ))
    }
}

/// A [`Matrix`] while it is being worked out.
#[derive(Clone, Copy)]
struct Sums([[f64; 4]; 3]);

impl Sums {
    const SAME: Sums = Sums([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// Each colour times its own number.
    fn gains(gains: [f64; 3]) -> Self {
        let mut sums = Self::SAME;
        for (colour, gain) in gains.into_iter().enumerate() {
            sums.0[colour][colour] = gain;
        }
        sums
    }

    /// Every colour times `slope`, plus `lift`.
    fn line(slope: f64, lift: f64) -> Self {
        let mut sums = Self::gains([slope; 3]);
        for row in &mut sums.0 {
            row[3] = lift;
        }
        sums
    }

    /// Each pixel moved by `share` of the way to its own brightness in
    /// the colour `page` (white for grey). A share below 0 moves it away.
    fn towards(page: [f64; 3], share: f64) -> Self {
        let mut sums = Self::SAME;
        for (row, page) in sums.0.iter_mut().zip(page) {
            for (place, weight) in BRIGHTNESS_OF.into_iter().enumerate() {
                row[place] = row[place] * (1.0 - share) + page * weight * share;
            }
        }
        sums
    }

    /// `share` of this, the rest left as it was.
    fn mixed(self, share: f64) -> Self {
        let mut sums = self;
        for (row, same) in sums.0.iter_mut().zip(Self::SAME.0) {
            for (number, same) in row.iter_mut().zip(same) {
                *number = same + (*number - same) * share;
            }
        }
        sums
    }

    /// This, and then `next` on what it gives.
    fn then(self, next: Sums) -> Self {
        let mut sums = Self::SAME;
        for (row, next) in sums.0.iter_mut().zip(next.0) {
            for (place, number) in row.iter_mut().enumerate() {
                *number = (0..3)
                    .map(|colour| next[colour] * self.0[colour][place])
                    .sum();
            }
            row[3] += next[3];
        }
        sums
    }
}

/// A picture's time is kept to the microsecond and a cut is a sum of
/// parts' lengths, so a picture this close before a cut, in seconds,
/// belongs to the part after it.
const ON_A_CUT: f64 = 0.0005;

impl Edit {
    /// The colours the picture at the edit time `at` is shown with: its
    /// part's own, or the video's.
    pub fn colours_at(&self, at: f64) -> Colours {
        self.colours_of(&[self.part_at(at + ON_A_CUT)])
    }

    /// The colours of what is chosen: the first of the parts at `places`,
    /// with the video's where it has none of its own, or the video's when
    /// no part is chosen.
    pub fn colours_of(&self, places: &[usize]) -> Colours {
        let part = places
            .iter()
            .filter_map(|place| self.parts.get(*place))
            .next();
        part.and_then(|part| part.colours).unwrap_or(self.colours)
    }

    /// Gives the parts at `places` colours of their own, or the whole
    /// video when no part is chosen. Returns whether anything changed.
    pub fn set_colours(&mut self, places: &[usize], colours: Colours) -> bool {
        self.put_colours(places, Some(colours.within_range()))
    }

    /// Takes the colours back: the parts at `places` look as the video
    /// does again, or, with no part chosen, the video as it was recorded.
    /// Returns whether anything changed.
    pub fn reset_colours(&mut self, places: &[usize]) -> bool {
        self.put_colours(places, None)
    }

    fn put_colours(&mut self, places: &[usize], colours: Option<Colours>) -> bool {
        let before = (self.colours, self.parts.clone());
        if places.is_empty() {
            self.colours = colours.unwrap_or_default();
        }
        for place in places {
            if let Some(part) = self.parts.get_mut(*place) {
                part.colours = colours;
            }
        }
        before != (self.colours, self.parts.clone())
    }

    /// Whether any picture of the result is shown in other colours than
    /// the video's own.
    pub fn changes_colours(&self) -> bool {
        self.parts
            .iter()
            .any(|part| !part.colours.unwrap_or(self.colours).changes_nothing())
    }
}

/// For serde: whether the colours need not be written.
pub(super) fn unset(colours: &Colours) -> bool {
    colours.is_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    const ORANGE: [f32; 3] = [0.8, 0.5, 0.2];

    fn ten_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(10))
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    fn look(look: Look, strength: f64) -> Colours {
        Colours::default()
            .with_look(Some(look))
            .with_strength(strength)
    }

    #[test]
    fn colours_left_alone_change_nothing() {
        let colours = Colours::default();
        assert!(colours.changes_nothing());
        assert_eq!(colours.matrix(), Matrix::SAME);
        assert_eq!(colours.matrix().apply(ORANGE), ORANGE);
    }

    #[test]
    fn there_are_thirteen_looks_and_each_looks_like_no_other() {
        assert_eq!(LOOKS.len(), 13);
        let made: Vec<[f32; 3]> = LOOKS
            .iter()
            .map(|l| look(*l, 1.0).matrix().apply(ORANGE))
            .collect();
        for (place, colour) in made.iter().enumerate() {
            assert!(
                !close(*colour, ORANGE),
                "{:?} changes nothing",
                LOOKS[place]
            );
            for (other, other_colour) in made.iter().enumerate().skip(place + 1) {
                assert!(
                    !close(*colour, *other_colour),
                    "{:?} is {:?}",
                    LOOKS[place],
                    LOOKS[other]
                );
            }
        }
        let mut names: Vec<&str> = LOOKS.iter().map(|look| look.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 13);
    }

    #[test]
    fn a_look_at_no_strength_changes_nothing_and_at_half_goes_half_the_way() {
        let none = look(Look::Sepia, 0.0);
        assert!(none.changes_nothing());
        assert_eq!(none.matrix(), Matrix::SAME);

        let whole = look(Look::Sepia, 1.0).matrix().apply(ORANGE);
        let half = look(Look::Sepia, 0.5).matrix().apply(ORANGE);
        let halfway = [0, 1, 2].map(|c| (ORANGE[c] + whole[c]) / 2.0);
        assert!(close(half, halfway), "{half:?} is not {halfway:?}");
    }

    #[test]
    fn black_and_white_leaves_each_colour_only_its_brightness() {
        let grey = look(Look::BlackAndWhite, 1.0).matrix();
        // Pure red is 21.26% as bright as white, pure green 71.52%.
        assert!(close(grey.apply([1.0, 0.0, 0.0]), [0.2126; 3]));
        assert!(close(grey.apply([0.0, 1.0, 0.0]), [0.7152; 3]));
        assert!(close(grey.apply([1.0, 1.0, 1.0]), [1.0; 3]));
    }

    #[test]
    fn each_manual_slider_does_its_own_thing() {
        let with = |slider, value| Colours::default().with_slider(slider, value).matrix();
        let grey = [0.5, 0.5, 0.5];

        // Brightness moves every colour by the same amount.
        assert!(close(
            with(Slider::Brightness, 1.0).apply(ORANGE),
            [1.0, 0.75, 0.45]
        ));
        assert!(close(
            with(Slider::Brightness, -1.0).apply(ORANGE),
            [0.55, 0.25, 0.0]
        ));

        // Contrast leaves the middle grey and pushes the rest from it.
        assert!(close(with(Slider::Contrast, 1.0).apply(grey), grey));
        assert!(close(
            with(Slider::Contrast, 1.0).apply([0.6, 0.4, 0.5]),
            [0.675, 0.325, 0.5]
        ));
        assert!(close(
            with(Slider::Contrast, -1.0).apply([0.9, 0.1, 0.5]),
            [0.6, 0.4, 0.5]
        ));

        // No saturation is grey; more of it leaves a grey grey.
        assert!(close(
            with(Slider::Saturation, -1.0).apply([0.0, 0.0, 1.0]),
            [0.0722; 3]
        ));
        assert!(close(with(Slider::Saturation, 1.0).apply(grey), grey));
        let more = with(Slider::Saturation, 1.0).apply(ORANGE);
        assert!(more[0] > ORANGE[0] && more[2] < ORANGE[2]);

        // Warmth trades blue for red; tint trades green for the others.
        assert!(close(
            with(Slider::Warmth, 1.0).apply(grey),
            [0.6, 0.5, 0.4]
        ));
        assert!(close(
            with(Slider::Warmth, -1.0).apply(grey),
            [0.4, 0.5, 0.6]
        ));
        assert!(close(
            with(Slider::Tint, 1.0).apply(grey),
            [0.5, 0.425, 0.5]
        ));
        assert!(close(
            with(Slider::Tint, -1.0).apply(grey),
            [0.5, 0.575, 0.5]
        ));
    }

    #[test]
    fn the_sliders_come_after_the_look() {
        // Black and white, then warmer: a grey that leans to red. The
        // other way round would be plain grey.
        let colours = look(Look::BlackAndWhite, 1.0).with_slider(Slider::Warmth, 1.0);
        let made = colours.matrix().apply([0.0, 1.0, 0.0]);
        assert!(
            close(made, [0.7152 * 1.2, 0.7152, 0.7152 * 0.8]),
            "{made:?}"
        );
    }

    #[test]
    fn the_whole_video_has_colours_and_a_part_may_have_its_own() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        let warm = look(Look::Warm, 1.0);
        let noir = look(Look::Noir, 0.5);

        assert!(edit.set_colours(&[], warm));
        assert_eq!(edit.colours_at(1.0), warm);
        assert_eq!(edit.colours_at(5.0), warm);

        assert!(edit.set_colours(&[1], noir));
        assert_eq!(edit.colours_at(1.0), warm);
        assert_eq!(edit.colours_at(5.0), noir);
        assert_eq!(edit.colours_of(&[1]), noir);
        assert_eq!(edit.colours_of(&[0]), warm);
        assert_eq!(edit.colours_of(&[]), warm);

        // Setting what is already there is no change.
        assert!(!edit.set_colours(&[1], noir));
        assert!(!edit.set_colours(&[7], noir));
    }

    #[test]
    fn a_picture_on_a_cut_has_the_colours_of_the_part_after_it() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        let noir = look(Look::Noir, 1.0);
        edit.set_colours(&[1], noir);
        assert_eq!(edit.colours_at(4.0), noir);
        // A picture's time is rounded to the microsecond.
        assert_eq!(edit.colours_at(3.999_999), noir);
        assert_eq!(edit.colours_at(3.99), Colours::default());
    }

    #[test]
    fn reset_gives_a_part_the_video_s_colours_and_the_video_its_own() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        let warm = look(Look::Warm, 1.0);
        edit.set_colours(&[], warm);
        edit.set_colours(&[0], look(Look::Cool, 1.0));

        assert!(edit.reset_colours(&[0]));
        assert_eq!(edit.colours_at(1.0), warm);
        assert!(!edit.reset_colours(&[0]));

        assert!(edit.reset_colours(&[]));
        assert_eq!(edit.colours_at(1.0), Colours::default());
        assert!(!edit.changes_colours());
    }

    #[test]
    fn a_part_cut_in_two_keeps_its_colours_on_both_sides() {
        let mut edit = ten_seconds();
        let cool = look(Look::Cool, 1.0);
        edit.set_colours(&[0], cool);
        edit.split(4.0);
        assert_eq!(edit.colours_at(1.0), cool);
        assert_eq!(edit.colours_at(9.0), cool);
    }

    #[test]
    fn numbers_are_kept_within_what_a_slider_can_give() {
        let mut edit = ten_seconds();
        let wild = look(Look::Warm, 7.0)
            .with_slider(Slider::Contrast, -3.0)
            .with_slider(Slider::Tint, f64::NAN);
        edit.set_colours(&[], wild);
        let kept = edit.colours;
        assert_eq!(kept.look.unwrap().strength, 1.0);
        assert_eq!(kept.contrast, -1.0);
        assert_eq!(kept.tint, 0.0);
    }

    #[test]
    fn an_edit_changes_colours_only_when_a_picture_looks_different() {
        let mut edit = ten_seconds();
        edit.split(4.0);
        assert!(!edit.changes_colours());
        edit.set_colours(&[1], look(Look::Vivid, 0.0));
        assert!(!edit.changes_colours());
        edit.set_colours(&[1], look(Look::Vivid, 0.3));
        assert!(edit.changes_colours());
        // The video has colours, but every part has its own plain ones.
        let mut edit = ten_seconds();
        edit.set_colours(&[], look(Look::Vivid, 1.0));
        edit.set_colours(&[0], Colours::default());
        assert!(!edit.changes_colours());
    }

    #[test]
    fn colours_are_stored_with_the_edit_and_an_untouched_edit_stores_none() {
        let mut edit = ten_seconds();
        let untouched = serde_json::to_string(&edit).unwrap();
        assert!(!untouched.contains("colours"), "{untouched}");

        edit.split(4.0);
        edit.set_colours(&[], look(Look::Film, 0.6).with_slider(Slider::Tint, -0.2));
        edit.set_colours(&[1], look(Look::BlackAndWhite, 1.0));
        let stored = serde_json::to_string(&edit).unwrap();
        let read: Edit = serde_json::from_str(&stored).unwrap();
        assert_eq!(read, edit);
    }

    #[test]
    fn an_edit_stored_before_there_were_colours_still_reads() {
        let stored = r#"{"source":"video.mp4","parts":[{"start":0.0,"end":10.0}]}"#;
        let read: Edit = serde_json::from_str(stored).unwrap();
        assert_eq!(read, ten_seconds());
    }

    #[test]
    fn a_look_this_version_does_not_know_reads_as_no_look() {
        let stored = r#"{"source":"video.mp4",
            "parts":[{"start":0.0,"end":10.0,
                "colours":{"look":{"look":"Hologram","strength":0.5},"warmth":0.25}}],
            "colours":{"look":{"look":"Hologram","strength":1.0},"contrast":0.5}}"#;
        let read: Edit = serde_json::from_str(stored).unwrap();
        assert_eq!(read.parts.len(), 1);
        let part = read.parts[0].colours.unwrap();
        assert_eq!(part.look, None);
        assert_eq!(part.warmth, 0.25);
        assert_eq!(read.colours.look, None);
        assert_eq!(read.colours.contrast, 0.5);
    }
}
