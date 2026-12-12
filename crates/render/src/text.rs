//! A text's letters, drawn into a small picture of their own that the
//! canvas lays over the frame.
//!
//! [`Letters`] holds the fonts a text can be set in. They are files in
//! `crates/render/fonts`, compiled into the app, each under the SIL Open
//! Font License (`THIRD-PARTY-NOTICES.md`); no font of the PC is ever
//! read, so a text looks the same on every machine. The words are laid
//! out and their letters filled in by cosmic-text, on the processor; what
//! sets them off (a box, a shadow, an outline) is worked out here from
//! the letters' shape. What is relied on is in `docs/apis/cosmic-text.md`.
//!
//! Everything is measured in shares of the letters' height, which is a
//! share of the picture's height, so a text drawn for a small preview and
//! for a large export differ only in how fine they are.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{
    Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap,
    fontdb,
};
use recorder_core::edit::text::{Colour, Font, Place, Style, Text};

use crate::Size;

/// How wide a line of words may be, as a share of the picture's width.
const WIDEST_LINE: f32 = 0.92;
/// How far a text at the top or the bottom stays from the picture's
/// edge, as a share of its height.
const MARGIN: f32 = 0.08;
/// From one line's letters to the next's, in letter heights.
const LINE_HEIGHT: f32 = 1.2;
/// The room kept around the words for what reaches past them, in letter
/// heights.
const ROOM: f32 = 0.4;
/// How see-through a box and a shadow are: 1 is not at all.
const BOX_OPACITY: f32 = 0.6;
const SHADOW_OPACITY: f32 = 0.75;
/// A box: how far it reaches past the words, and how round its corners
/// are, in letter heights.
const BOX_REACH: (f32, f32) = (0.3, 0.1);
const BOX_CORNER: f32 = 0.18;
/// A shadow: how far it falls to the right and down, and how soft it
/// is, in letter heights.
const SHADOW_FALLS: (f32, f32) = (0.03, 0.05);
const SHADOW_SOFT: f32 = 0.05;
/// An outline's thickness, in letter heights.
const OUTLINE: f32 = 0.06;

fn file(font: Font) -> &'static [u8] {
    match font {
        Font::Poppins => include_bytes!("../fonts/Poppins-Bold.ttf"),
        Font::Anton => include_bytes!("../fonts/Anton-Regular.ttf"),
        Font::BebasNeue => include_bytes!("../fonts/BebasNeue-Regular.ttf"),
        Font::DmSerifDisplay => include_bytes!("../fonts/DMSerifDisplay-Regular.ttf"),
        Font::Pacifico => include_bytes!("../fonts/Pacifico-Regular.ttf"),
        Font::SpaceMono => include_bytes!("../fonts/SpaceMono-Bold.ttf"),
    }
}

/// The fonts, ready to draw words with.
pub(crate) struct Letters {
    fonts: FontSystem,
    filled: SwashCache,
    /// What each font is called in its own file, and how heavy it is.
    names: HashMap<Font, (String, Weight)>,
}

/// A text drawn for a picture of one size.
pub(crate) struct Drawn {
    /// Where its left and top edges are in the picture, in pixels.
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Red, green, blue and how solid, a byte each, the colours already
    /// scaled by how solid the pixel is.
    pub rgba: Vec<u8>,
}

impl Letters {
    pub fn new() -> Self {
        let mut found = fontdb::Database::new();
        let mut names = HashMap::new();
        for font in Font::ALL {
            let source = fontdb::Source::Binary(Arc::new(file(font)));
            let face = found.load_font_source(source).first().copied();
            if let Some(face) = face.and_then(|id| found.face(id)) {
                let family = face.families.first().map(|(name, _)| name.clone());
                names.insert(font, (family.unwrap_or_default(), face.weight));
            }
        }
        Self {
            // A locale of its own choosing: the PC's must not change how
            // a text is laid out.
            fonts: FontSystem::new_with_locale_and_db("en-US".to_string(), found),
            filled: SwashCache::new(),
            names,
        }
    }

    /// Draws `text` as it sits on a picture of `picture`'s size. `None`
    /// for a text with nothing to show.
    pub fn draw(&mut self, text: &Text, picture: Size) -> Option<Drawn> {
        let (wide, high) = (picture.width as f32, picture.height as f32);
        let letter = (text.size as f32 * high).max(2.0);
        let (family, weight) = self.names.get(&text.font)?.clone();

        let mut words = Buffer::new(&mut self.fonts, Metrics::new(letter, letter * LINE_HEIGHT));
        words.set_wrap(Wrap::WordOrGlyph);
        let room = (wide * WIDEST_LINE).max(letter);
        words.set_size(Some(room), None);
        let attrs = Attrs::new().family(Family::Name(&family)).weight(weight);
        words.set_text(
            text.words.trim(),
            &attrs,
            Shaping::Advanced,
            Some(Align::Center),
        );
        words.shape_until_scroll(&mut self.fonts, false);

        // The box the lines of words take, in the room they were laid
        // out in.
        let mut lines: Option<(f32, f32, f32, f32)> = None;
        for run in words.layout_runs() {
            if run.glyphs.is_empty() {
                continue;
            }
            let left = (room - run.line_w) / 2.0;
            let (l, t, r, b) = lines.unwrap_or((left, run.line_top, left, run.line_top));
            lines = Some((
                l.min(left),
                t.min(run.line_top),
                r.max(left + run.line_w),
                b.max(run.line_top + run.line_height),
            ));
        }
        let (left, top, right, bottom) = lines?;
        let around = (letter * ROOM).ceil();
        let origin = ((left - around).floor(), (top - around).floor());
        let width = ((right + around).ceil() - origin.0).max(1.0) as usize;
        let height = ((bottom + around).ceil() - origin.1).max(1.0) as usize;
        // More than the graphics card would take is nothing anyone set.
        if width > 16_384 || height > 16_384 {
            return None;
        }

        // How much of each pixel the letters cover.
        let mut letters = vec![0f32; width * height];
        let white = Color::rgb(255, 255, 255);
        words.draw(&mut self.fonts, &mut self.filled, white, |x, y, w, h, c| {
            let cover = f32::from(c.a()) / 255.0;
            for y in y..y + h as i32 {
                for x in x..x + w as i32 {
                    let (x, y) = (x - origin.0 as i32, y - origin.1 as i32);
                    if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
                        let at = y as usize * width + x as usize;
                        letters[at] = letters[at].max(cover);
                    }
                }
            }
        });

        // What sets the letters off, under them.
        let words_box = (
            left - origin.0,
            top - origin.1,
            right - origin.0,
            bottom - origin.1,
        );
        let under = match text.style {
            Style::Plain => None,
            Style::Box => Some(box_under(width, height, words_box, letter)),
            Style::Shadow => Some(shadow_under(&letters, width, height, letter)),
            Style::Outline => Some(outline_under(&letters, width, height, letter)),
        };

        let Colour([r, g, b]) = text.colour;
        let colour = [r, g, b].map(|v| f32::from(v) / 255.0);
        let against = text.colour.against().0.map(|v| f32::from(v) / 255.0);
        let mut rgba = Vec::with_capacity(width * height * 4);
        for (at, &over) in letters.iter().enumerate() {
            let under = under.as_ref().map_or(0.0, |under| under[at]);
            // The letters over what is under them.
            let solid = over + under * (1.0 - over);
            for i in 0..3 {
                let value = colour[i] * over + against[i] * under * (1.0 - over);
                rgba.push((value * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            rgba.push((solid * 255.0).round().clamp(0.0, 255.0) as u8);
        }

        // Where the words' box goes on the picture.
        let words_high = bottom - top;
        let words_top = match text.place {
            Place::Top => high * MARGIN,
            Place::Middle => (high - words_high) / 2.0,
            Place::Bottom => high * (1.0 - MARGIN) - words_high,
        };
        let words_left = (wide - room) / 2.0 + left;
        Some(Drawn {
            left: (words_left - words_box.0).round() as i32,
            top: (words_top - words_box.1).round() as i32,
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }
}

/// A box with round corners behind the words.
fn box_under(width: usize, height: usize, words: (f32, f32, f32, f32), letter: f32) -> Vec<f32> {
    let (reach_x, reach_y) = (letter * BOX_REACH.0, letter * BOX_REACH.1);
    let corner = letter * BOX_CORNER;
    let middle = ((words.0 + words.2) / 2.0, (words.1 + words.3) / 2.0);
    let half = (
        (words.2 - words.0) / 2.0 + reach_x,
        (words.3 - words.1) / 2.0 + reach_y,
    );
    let mut under = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            // How far the pixel's middle is outside the box.
            let dx = ((x as f32 + 0.5 - middle.0).abs() - (half.0 - corner)).max(0.0);
            let dy = ((y as f32 + 0.5 - middle.1).abs() - (half.1 - corner)).max(0.0);
            let outside = (dx * dx + dy * dy).sqrt() - corner;
            under.push((0.5 - outside).clamp(0.0, 1.0) * BOX_OPACITY);
        }
    }
    under
}

/// The letters' shape, moved down and to the right and made soft.
fn shadow_under(letters: &[f32], width: usize, height: usize, letter: f32) -> Vec<f32> {
    let falls = (
        (letter * SHADOW_FALLS.0).round() as isize,
        (letter * SHADOW_FALLS.1).round() as isize,
    );
    let mut under = vec![0f32; letters.len()];
    for y in 0..height as isize {
        for x in 0..width as isize {
            let (from_x, from_y) = (x - falls.0, y - falls.1);
            if from_x >= 0 && from_y >= 0 {
                let from = from_y as usize * width + from_x as usize;
                under[y as usize * width + x as usize] = letters[from];
            }
        }
    }
    let soft = (letter * SHADOW_SOFT).round() as usize;
    // Three passes of an even blur are near enough a bell-shaped one.
    for _ in 0..3 {
        soften(&mut under, width, height, soft);
    }
    for value in &mut under {
        *value *= SHADOW_OPACITY;
    }
    under
}

/// Every pixel becomes the mean of those within `reach` of it, first
/// along the rows and then along the columns.
fn soften(values: &mut [f32], width: usize, height: usize, reach: usize) {
    if reach == 0 {
        return;
    }
    let mut line = vec![0f32; width.max(height)];
    let mut pass = |start: usize, step: usize, count: usize, values: &mut [f32]| {
        let span = (2 * reach + 1) as f32;
        let mut sum = 0.0;
        for i in 0..count.min(reach + 1) {
            sum += values[start + i * step];
        }
        for i in 0..count {
            line[i] = sum / span;
            if i + reach + 1 < count {
                sum += values[start + (i + reach + 1) * step];
            }
            if i >= reach {
                sum -= values[start + (i - reach) * step];
            }
        }
        for i in 0..count {
            values[start + i * step] = line[i];
        }
    };
    for y in 0..height {
        pass(y * width, 1, width, values);
    }
    for x in 0..width {
        pass(x, width, height, values);
    }
}

/// Everything within the outline's thickness of the letters.
fn outline_under(letters: &[f32], width: usize, height: usize, letter: f32) -> Vec<f32> {
    let thick = (letter * OUTLINE).max(1.0);
    let far = distances(letters, width, height);
    far.iter()
        .map(|&distance| (thick + 0.5 - distance).clamp(0.0, 1.0))
        .collect()
}

/// For every pixel, how far the nearest pixel is that the letters cover
/// half of or more. (Felzenszwalb and Huttenlocher's distance transform:
/// the lower envelope of parabolas, along the columns and then along the
/// rows.)
fn distances(letters: &[f32], width: usize, height: usize) -> Vec<f32> {
    const NOWHERE: f32 = 1e20;
    let mut squared: Vec<f32> = letters
        .iter()
        .map(|&cover| if cover >= 0.5 { 0.0 } else { NOWHERE })
        .collect();
    let longest = width.max(height);
    let mut line = vec![0f32; longest];
    let mut out = vec![0f32; longest];
    // The parabolas of the lower envelope, and where each takes over.
    let mut lowest = vec![0usize; longest];
    let mut from = vec![0f32; longest + 1];
    let mut along = |start: usize, step: usize, count: usize, squared: &mut [f32]| {
        for i in 0..count {
            line[i] = squared[start + i * step];
        }
        let mut last = 0;
        lowest[0] = 0;
        from[0] = f32::NEG_INFINITY;
        from[1] = f32::INFINITY;
        for q in 1..count {
            // Where this parabola goes under the last one kept; one it
            // goes under from before that one's start is not kept.
            let meet = loop {
                let p = lowest[last];
                let meet = ((line[q] + (q * q) as f32) - (line[p] + (p * p) as f32))
                    / (2.0 * (q as f32 - p as f32));
                if meet > from[last] {
                    break meet;
                }
                last -= 1;
            };
            last += 1;
            lowest[last] = q;
            from[last] = meet;
            from[last + 1] = f32::INFINITY;
        }
        let mut k = 0;
        for (q, out) in out.iter_mut().enumerate().take(count) {
            while from[k + 1] < q as f32 {
                k += 1;
            }
            let p = lowest[k];
            let apart = q as f32 - p as f32;
            *out = apart * apart + line[p];
        }
        for i in 0..count {
            squared[start + i * step] = out[i];
        }
    };
    for x in 0..width {
        along(x, width, height, &mut squared);
    }
    for y in 0..height {
        along(y * width, 1, width, &mut squared);
    }
    squared.iter().map(|&d| d.min(NOWHERE).sqrt()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distance_to_the_letters_is_measured_in_a_straight_line() {
        // One covered pixel at (2, 1) in a five by four picture.
        let (width, height) = (5, 4);
        let mut letters = vec![0f32; width * height];
        letters[width + 2] = 1.0;

        let far = distances(&letters, width, height);

        let at = |x: usize, y: usize| far[y * width + x];
        assert_eq!(at(2, 1), 0.0);
        assert_eq!(at(4, 1), 2.0);
        assert_eq!(at(2, 3), 2.0);
        assert!((at(0, 0) - 5f32.sqrt()).abs() < 1e-4);
        assert!((at(4, 3) - 8f32.sqrt()).abs() < 1e-4);
    }

    #[test]
    fn softening_spreads_a_pixel_and_keeps_its_weight() {
        let (width, height) = (7, 7);
        let mut values = vec![0f32; width * height];
        values[3 * width + 3] = 9.0;

        soften(&mut values, width, height, 1);

        // Nine pixels share what the one had.
        assert!((values[3 * width + 3] - 1.0).abs() < 1e-5);
        assert!((values[2 * width + 2] - 1.0).abs() < 1e-5);
        assert_eq!(values[width + 3], 0.0);
        assert!((values.iter().sum::<f32>() - 9.0).abs() < 1e-4);
    }

    #[test]
    fn every_font_offered_is_among_the_letters() {
        let letters = Letters::new();

        for font in Font::ALL {
            let (family, _) = &letters.names[&font];
            assert_eq!(family, font.name());
        }
    }
}
