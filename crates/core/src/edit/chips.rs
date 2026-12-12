//! The chips under the parts: one for each blur (#69) and each text
//! (#65) whose footage is kept, packed together into a few rows so that
//! two chips in one row never overlap.

use super::Edit;

/// What a chip on the timeline stands for, by its place in its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    Blur(usize),
    Text(usize),
}

impl Edit {
    /// The row of each chip, blurs first and then texts, each in their
    /// own order, among `rows` rows: the first row in which it overlaps
    /// no chip already there, or the last when it overlaps one in every
    /// row. A blur or text whose footage is all cut away has no chip.
    pub fn chip_rows(&self, rows: usize) -> Vec<(Chip, usize)> {
        let blurs = (0..self.blurs.len()).map(|place| (Chip::Blur(place), self.blur_span(place)));
        let texts = (0..self.texts.len()).map(|place| (Chip::Text(place), self.text_span(place)));
        let mut taken: Vec<Vec<(f64, f64)>> = vec![Vec::new(); rows.max(1)];
        blurs
            .chain(texts)
            .filter_map(|(chip, span)| {
                let (start, end) = span?;
                let free = |row: &Vec<(f64, f64)>| {
                    row.iter()
                        .all(|&(from, to)| end <= from + 1e-9 || start >= to - 1e-9)
                };
                let row = taken.iter().position(free).unwrap_or(taken.len() - 1);
                taken[row].push((start, end));
                Some((chip, row))
            })
            .collect()
    }

    /// The row of the chip of each blur, in the order of the blurs, as
    /// [`chip_rows`](Self::chip_rows) packs them.
    pub fn blur_rows(&self, rows: usize) -> Vec<Option<usize>> {
        let mut each = vec![None; self.blurs.len()];
        for (chip, row) in self.chip_rows(rows) {
            if let Chip::Blur(place) = chip {
                each[place] = Some(row);
            }
        }
        each
    }

    /// The row of the chip of each text, in the order of the texts, as
    /// [`chip_rows`](Self::chip_rows) packs them.
    pub fn text_rows(&self, rows: usize) -> Vec<Option<usize>> {
        let mut each = vec![None; self.texts.len()];
        for (chip, row) in self.chip_rows(rows) {
            if let Chip::Text(place) = chip {
                each[place] = Some(row);
            }
        }
        each
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;
    use crate::edit::Area;

    fn twenty_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(20))
    }

    #[test]
    fn blurs_and_texts_share_the_rows_and_never_overlap_in_one() {
        let mut edit = twenty_seconds();
        edit.add_blur(0.0, Area::times(4.0));
        edit.add_text(2.0);
        edit.add_text(10.0);
        edit.add_blur(12.0, Area::times(4.0));

        assert_eq!(
            edit.chip_rows(3),
            [
                (Chip::Blur(0), 0),
                (Chip::Blur(1), 0),
                (Chip::Text(0), 1),
                (Chip::Text(1), 1),
            ]
        );
        // Each kind's rows are read from the same packing.
        assert_eq!(edit.blur_rows(3), [Some(0), Some(0)]);
        assert_eq!(edit.text_rows(3), [Some(1), Some(1)]);
    }

    #[test]
    fn past_the_last_row_a_chip_goes_in_the_last_and_a_cut_away_one_in_none() {
        let mut edit = twenty_seconds();
        edit.add_blur(0.0, Area::times(4.0));
        edit.add_text(0.0);
        edit.add_text(0.0);
        // Its footage is cut away: a text with no span.
        edit.texts.push(crate::edit::text::Text {
            start: 30.0,
            end: 31.0,
            ..Default::default()
        });

        assert_eq!(
            edit.chip_rows(2),
            [(Chip::Blur(0), 0), (Chip::Text(0), 1), (Chip::Text(1), 1)]
        );
        assert_eq!(edit.text_rows(2), [Some(1), Some(1), None]);
    }
}
