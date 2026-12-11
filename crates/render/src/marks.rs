//! Marks drawn on a screenshot (#72): a pen's line, an arrow, a circle and
//! a rectangle, filled in on the processor into one picture the size of
//! the picture under them, which the canvas lays over it as it lays a
//! text.
//!
//! Every line is as thick as its mark says, with round ends and joins,
//! and its edge is smoothed over one pixel. A pixel's share of a line is
//! worked out from how far it is from the line's middle, so a line looks
//! the same drawn for a small preview and for the saved picture, only
//! finer.

use std::f64::consts::PI;

use recorder_core::edit::picture::{HEAD_LONGEST, HEAD_SHARE, Mark, Stroke};

use crate::Size;
use crate::text::Drawn;

/// How far each stroke of an arrow's head turns back from the arrow.
const HEAD_TURN: f64 = PI / 6.0;

/// The marks drawn, in order, over a picture of `size`. `None` when there
/// is nothing to draw.
pub(crate) fn draw(marks: &[Mark], size: Size) -> Option<Drawn> {
    if marks.is_empty() || size.width == 0 || size.height == 0 {
        return None;
    }
    let (wide, high) = (f64::from(size.width), f64::from(size.height));
    let mut rgba = vec![0u8; size.width as usize * size.height as usize * 4];
    for mark in marks {
        let half = (mark.thickness * high / 2.0).max(0.5);
        let pixel = |(x, y): (f64, f64)| (x * wide, y * high);
        let lines: Vec<Line> = match &mark.stroke {
            Stroke::Pen(points) => {
                let points: Vec<_> = points.iter().copied().map(pixel).collect();
                match points.as_slice() {
                    [only] => vec![Line::Segment(*only, *only)],
                    _ => points
                        .windows(2)
                        .map(|w| Line::Segment(w[0], w[1]))
                        .collect(),
                }
            }
            Stroke::Arrow { from, to } => {
                let (from, to) = (pixel(*from), pixel(*to));
                let (dx, dy) = (to.0 - from.0, to.1 - from.1);
                let length = (dx * dx + dy * dy).sqrt();
                let head = (length * HEAD_SHARE).min(HEAD_LONGEST * high);
                let back = dy.atan2(dx) + PI;
                let stroke = |turn: f64| {
                    let angle = back + turn;
                    (to.0 + head * angle.cos(), to.1 + head * angle.sin())
                };
                vec![
                    Line::Segment(from, to),
                    Line::Segment(to, stroke(HEAD_TURN)),
                    Line::Segment(to, stroke(-HEAD_TURN)),
                ]
            }
            Stroke::Circle(area) => vec![Line::Ellipse {
                middle: pixel((area.left + area.width / 2.0, area.top + area.height / 2.0)),
                radii: (area.width * wide / 2.0, area.height * high / 2.0),
            }],
            Stroke::Rectangle(area) => vec![Line::Box {
                middle: pixel((area.left + area.width / 2.0, area.top + area.height / 2.0)),
                halves: (area.width * wide / 2.0, area.height * high / 2.0),
            }],
        };
        let Some((left, top, right, bottom)) = lines
            .iter()
            .map(Line::reach)
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
        else {
            continue;
        };
        let reach = half + 1.0;
        let across = |low: f64, high: f64, most: u32| {
            let low = (low - reach).floor().max(0.0) as u32;
            let high = ((high + reach).ceil().max(0.0) as u32).min(most);
            low..high
        };
        let [red, green, blue] = mark.colour.0.map(f64::from);
        for y in across(top, bottom, size.height) {
            for x in across(left, right, size.width) {
                let at = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let apart = lines
                    .iter()
                    .map(|line| line.apart(at))
                    .fold(f64::INFINITY, f64::min);
                let share = (half + 0.5 - apart).clamp(0.0, 1.0);
                if share <= 0.0 {
                    continue;
                }
                // This mark over what is drawn already; the colours are
                // scaled by how solid the pixel is.
                let pixel = &mut rgba[(y as usize * size.width as usize + x as usize) * 4..][..4];
                let under = 1.0 - share;
                for (byte, colour) in pixel.iter_mut().zip([red, green, blue, 255.0]) {
                    *byte = (colour * share + f64::from(*byte) * under).round() as u8;
                }
            }
        }
    }
    Some(Drawn {
        left: 0,
        top: 0,
        width: size.width,
        height: size.height,
        rgba,
    })
}

/// The middle of a part of a mark's line, in pixels.
enum Line {
    Segment((f64, f64), (f64, f64)),
    Ellipse {
        middle: (f64, f64),
        radii: (f64, f64),
    },
    Box {
        middle: (f64, f64),
        halves: (f64, f64),
    },
}

impl Line {
    /// Left, top, right and bottom of where it runs.
    fn reach(&self) -> (f64, f64, f64, f64) {
        match *self {
            Line::Segment(a, b) => (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)),
            Line::Ellipse {
                middle,
                radii: halves,
            }
            | Line::Box { middle, halves } => (
                middle.0 - halves.0,
                middle.1 - halves.1,
                middle.0 + halves.0,
                middle.1 + halves.1,
            ),
        }
    }

    /// How far `at` is from it.
    fn apart(&self, at: (f64, f64)) -> f64 {
        match *self {
            Line::Segment(a, b) => {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let long = dx * dx + dy * dy;
                let along = if long == 0.0 {
                    0.0
                } else {
                    (((at.0 - a.0) * dx + (at.1 - a.1) * dy) / long).clamp(0.0, 1.0)
                };
                let near = (a.0 + dx * along, a.1 + dy * along);
                ((at.0 - near.0).powi(2) + (at.1 - near.1).powi(2)).sqrt()
            }
            Line::Ellipse { middle, radii } => {
                let (rx, ry) = (radii.0.max(0.5), radii.1.max(0.5));
                let (x, y) = (at.0 - middle.0, at.1 - middle.1);
                // A close guess at the distance to an ellipse, exact on a
                // circle.
                let k0 = ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
                let k1 = ((x / (rx * rx)).powi(2) + (y / (ry * ry)).powi(2)).sqrt();
                if k1 == 0.0 {
                    rx.min(ry)
                } else {
                    (k0 * (k0 - 1.0) / k1).abs()
                }
            }
            Line::Box { middle, halves } => {
                let qx = (at.0 - middle.0).abs() - halves.0;
                let qy = (at.1 - middle.1).abs() - halves.1;
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                (outside + qx.max(qy).min(0.0)).abs()
            }
        }
    }
}
