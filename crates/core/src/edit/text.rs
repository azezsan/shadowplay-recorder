//! Text over the video: what a text is, and the rules for adding, moving,
//! trimming and showing one.
//!
//! A [`Text`] sits on its footage: its `start` and `end` are times in the
//! source, like a part's, so cutting footage away before it does not move
//! it off the moment it labels. Everything the editor does to it is given
//! in edit time, which is what the timeline shows; [`Edit::text_span`]
//! goes the other way.
//!
//! [`Edit::texts_at`] is what the renderer draws at a time: each text on
//! show with what its motion in and out makes of it there (how see-through
//! it is, how far it is moved, how large it is). The renderer knows how to
//! draw letters and nothing about time.

use serde::{Deserialize, Serialize};

use super::{Edit, pace};

/// How long a new text shows, in seconds.
pub const TEXT_LENGTH: f64 = 5.0;
/// No text shows for less than this, in seconds.
pub const SHORTEST_TEXT: f64 = 0.1;
/// How long a motion in or out takes, in seconds. A text too short for
/// both gives each half of its time.
pub const MOTION_LENGTH: f64 = 0.3;
/// How far a text that slides in or out travels, as a share of the
/// picture's height.
pub const SLIDE_BY: f64 = 0.08;
/// How large a text that pops in or out is at its smallest.
pub const POP_FROM: f64 = 0.6;
/// The smallest and largest size of a text's letters, as a share of the
/// picture's height.
pub const SMALLEST_SIZE: f64 = 0.03;
pub const LARGEST_SIZE: f64 = 0.25;
/// The size a new text has.
pub const USUAL_SIZE: f64 = 0.08;

/// Words laid over the video for a while.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Text {
    pub words: String,
    /// Where in the source it starts to show, in seconds.
    pub start: f64,
    /// Where in the source it stops showing, in seconds.
    pub end: f64,
    pub font: Font,
    /// The height of its letters as a share of the picture's height.
    pub size: f64,
    pub colour: Colour,
    pub style: Style,
    pub place: Place,
    /// How it arrives.
    pub motion_in: Motion,
    /// How it leaves.
    pub motion_out: Motion,
    /// The video it shows on, counted as a part's: 0 is the edit's
    /// source, and any other number counts into [`Edit::joined`] from one.
    #[serde(skip_serializing_if = "super::sound::is_the_source")]
    pub video: usize,
}

impl Default for Text {
    fn default() -> Self {
        Self {
            words: String::new(),
            start: 0.0,
            end: 0.0,
            font: Font::default(),
            size: USUAL_SIZE,
            colour: Colour::WHITE,
            style: Style::default(),
            place: Place::default(),
            motion_in: Motion::default(),
            motion_out: Motion::default(),
            video: 0,
        }
    }
}

impl Text {
    /// Whether there is anything to draw: words that are not all spaces.
    pub fn has_words(&self) -> bool {
        !self.words.trim().is_empty()
    }
}

/// The fonts a text can be set in. Each ships with the app, under the
/// SIL Open Font License; the files are the renderer's
/// (`crates/render/fonts`). A font is stored by this name, never by a
/// path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Font {
    #[default]
    Poppins,
    Anton,
    BebasNeue,
    DmSerifDisplay,
    Pacifico,
    SpaceMono,
}

impl Font {
    /// Every font, in the order they are offered.
    pub const ALL: [Font; 6] = [
        Font::Poppins,
        Font::Anton,
        Font::BebasNeue,
        Font::DmSerifDisplay,
        Font::Pacifico,
        Font::SpaceMono,
    ];

    /// The font's name as it is shown.
    pub fn name(self) -> &'static str {
        match self {
            Font::Poppins => "Poppins",
            Font::Anton => "Anton",
            Font::BebasNeue => "Bebas Neue",
            Font::DmSerifDisplay => "DM Serif Display",
            Font::Pacifico => "Pacifico",
            Font::SpaceMono => "Space Mono",
        }
    }
}

/// A colour as red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Colour(pub [u8; 3]);

impl Colour {
    pub const WHITE: Colour = Colour([255, 255, 255]);
    pub const BLACK: Colour = Colour([0, 0, 0]);

    /// The colours offered, with their names.
    pub const OFFERED: [(&'static str, Colour); 8] = [
        ("White", Colour::WHITE),
        ("Black", Colour::BLACK),
        ("Yellow", Colour([255, 214, 10])),
        ("Orange", Colour([255, 133, 27])),
        ("Red", Colour([255, 59, 48])),
        ("Pink", Colour([255, 105, 180])),
        ("Green", Colour([52, 199, 89])),
        ("Blue", Colour([10, 132, 255])),
    ];

    /// The colour that stands out against this one: black behind a light
    /// colour, white behind a dark one. It is what a box, a shadow and an
    /// outline are drawn in.
    pub fn against(self) -> Colour {
        let [r, g, b] = self.0.map(f64::from);
        // How bright the eye takes the colour to be (BT.709's weights).
        let brightness = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if brightness < 100.0 {
            Colour::WHITE
        } else {
            Colour::BLACK
        }
    }
}

/// How a text is set off from the picture behind it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Style {
    /// The letters and nothing else.
    Plain,
    /// The letters on a see-through box.
    Box,
    /// The letters with a soft shadow under them.
    #[default]
    Shadow,
    /// The letters with a line around them.
    Outline,
}

impl Style {
    pub const ALL: [Style; 4] = [Style::Plain, Style::Box, Style::Shadow, Style::Outline];

    pub fn name(self) -> &'static str {
        match self {
            Style::Plain => "Plain",
            Style::Box => "Box",
            Style::Shadow => "Shadow",
            Style::Outline => "Outline",
        }
    }
}

/// Where on the picture a text is: always in the middle from side to
/// side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Place {
    Top,
    Middle,
    #[default]
    Bottom,
}

impl Place {
    pub const ALL: [Place; 3] = [Place::Top, Place::Middle, Place::Bottom];

    pub fn name(self) -> &'static str {
        match self {
            Place::Top => "Top",
            Place::Middle => "Middle",
            Place::Bottom => "Bottom",
        }
    }
}

/// How a text arrives or leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Motion {
    /// It is there, or it is not.
    #[default]
    None,
    /// It grows clear, or fades away.
    Fade,
    /// It rises into place while it grows clear, or sinks away.
    Slide,
    /// It grows to its size while it grows clear, or shrinks away.
    Pop,
}

impl Motion {
    pub const ALL: [Motion; 4] = [Motion::None, Motion::Fade, Motion::Slide, Motion::Pop];

    pub fn name(self) -> &'static str {
        match self {
            Motion::None => "None",
            Motion::Fade => "Fade",
            Motion::Slide => "Slide",
            Motion::Pop => "Pop",
        }
    }
}

/// One end of a text's time on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// A text as it is drawn at one time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown<'a> {
    pub text: &'a Text,
    /// Its place among the edit's texts.
    pub place: usize,
    /// From 0, not there, to 1, all there.
    pub opacity: f64,
    /// How far down from its place it is drawn, as a share of the
    /// picture's height.
    pub down: f64,
    /// How large it is drawn: 1 is its own size. It grows from its
    /// middle.
    pub scale: f64,
}

/// How far a motion has come, eased: quick at first, then settling.
fn eased(progress: f64) -> f64 {
    1.0 - (1.0 - progress).powi(3)
}

impl Edit {
    /// When the text at `place` shows, as a start and an end in edit
    /// time. `None` for a text that is not there or whose footage was
    /// all cut away.
    pub fn text_span(&self, place: usize) -> Option<(f64, f64)> {
        let text = self.texts.get(place)?;
        let (start, end) = (
            pace::edit_time_in(self, text.video, text.start),
            pace::edit_time_in(self, text.video, text.end),
        );
        (end - start > 1e-9).then_some((start, end))
    }

    /// Adds a text that shows from the edit time `at` for
    /// [`TEXT_LENGTH`], or to the end of the edit when that comes first.
    /// It has no words yet. Returns its place among the texts.
    pub fn add_text(&mut self, at: f64) -> usize {
        let length = self.length();
        let start = at.clamp(0.0, (length - SHORTEST_TEXT).max(0.0));
        let end = (start + TEXT_LENGTH).min(length);
        let video = self.video_at(start);
        self.texts.push(Text {
            start: self.source_from(video, start),
            end: self.source_until(video, end),
            video,
            ..Text::default()
        });
        self.texts.len() - 1
    }

    /// Moves the text at `place` so that it starts to show at the edit
    /// time `to`, for as long as before. It stays inside the edit.
    /// Returns whether anything changed.
    pub fn move_text(&mut self, place: usize, to: f64) -> bool {
        let Some((start, end)) = self.text_span(place) else {
            return false;
        };
        let shows = end - start;
        let to = to.clamp(0.0, (self.length() - shows).max(0.0));
        // It shows on the video it is moved onto.
        let video = self.video_at(to);
        let moved = std::mem::replace(&mut self.texts[place].video, video) != video;
        self.put_text(place, to, to + shows) || moved
    }

    /// Moves one edge of the text at `place` to the edit time `to`. The
    /// text stays inside the edit and at least [`SHORTEST_TEXT`] long.
    /// Returns whether anything changed.
    pub fn trim_text(&mut self, place: usize, edge: Edge, to: f64) -> bool {
        let Some((start, end)) = self.text_span(place) else {
            return false;
        };
        match edge {
            Edge::Start => {
                let to = to.clamp(0.0, (end - SHORTEST_TEXT).max(0.0));
                self.put_text(place, to, end)
            }
            Edge::End => {
                let to = to.clamp(start + SHORTEST_TEXT, self.length().max(start));
                self.put_text(place, start, to)
            }
        }
    }

    /// Removes the text at `place`. Returns whether there was one.
    pub fn delete_text(&mut self, place: usize) -> bool {
        if place >= self.texts.len() {
            return false;
        }
        self.texts.remove(place);
        true
    }

    /// Whether the edit has a text the renderer would draw.
    pub fn draws_text(&self) -> bool {
        (0..self.texts.len())
            .any(|place| self.texts[place].has_words() && self.text_span(place).is_some())
    }

    /// The texts on show at the edit time `at`, in the order they are
    /// drawn, each as its motion in and out leaves it there.
    pub fn texts_at(&self, at: f64) -> Vec<Shown<'_>> {
        let mut shown = Vec::new();
        for (place, text) in self.texts.iter().enumerate() {
            let Some((start, end)) = self.text_span(place) else {
                continue;
            };
            if !(start <= at && at < end) || !text.has_words() {
                continue;
            }
            let motion = MOTION_LENGTH.min((end - start) / 2.0);
            let mut one = Shown {
                text,
                place,
                opacity: 1.0,
                down: 0.0,
                scale: 1.0,
            };
            let ends = [
                (text.motion_in, (at - start) / motion),
                (text.motion_out, (end - at) / motion),
            ];
            for (kind, progress) in ends {
                let progress = progress.clamp(0.0, 1.0);
                if kind == Motion::None || progress >= 1.0 {
                    continue;
                }
                one.opacity *= progress;
                match kind {
                    Motion::Slide => one.down += SLIDE_BY * (1.0 - eased(progress)),
                    Motion::Pop => one.scale *= POP_FROM + (1.0 - POP_FROM) * eased(progress),
                    Motion::None | Motion::Fade => {}
                }
            }
            shown.push(one);
        }
        shown
    }

    /// Sets when the text at `place` shows, from edit times.
    fn put_text(&mut self, place: usize, start: f64, end: f64) -> bool {
        let video = self.texts[place].video;
        let (start, end) = (
            self.source_from(video, start),
            self.source_until(video, end),
        );
        let text = &mut self.texts[place];
        if (text.start, text.end) == (start, end) {
            return false;
        }
        (text.start, text.end) = (start, end);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    /// An untouched edit of a twenty-second video.
    fn twenty_seconds() -> Edit {
        Edit::of(Path::new("video.mp4"), Duration::from_secs(20))
    }

    /// A twenty-second edit with one text saying "GG" from 4 s to 9 s.
    fn with_a_text() -> Edit {
        let mut edit = twenty_seconds();
        let place = edit.add_text(4.0);
        edit.texts[place].words = "GG".to_string();
        edit
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_new_text_shows_for_five_seconds_from_where_it_was_added() {
        let mut edit = twenty_seconds();

        let place = edit.add_text(4.0);

        assert_eq!(place, 0);
        assert_eq!(edit.text_span(0), Some((4.0, 9.0)));
        assert_eq!(edit.texts[0].words, "");
    }

    #[test]
    fn a_new_text_near_the_end_stops_with_the_edit() {
        let mut edit = twenty_seconds();

        edit.add_text(18.0);
        // Right at the end there is still room for the shortest text.
        edit.add_text(20.0);

        assert_eq!(edit.text_span(0), Some((18.0, 20.0)));
        assert_eq!(edit.text_span(1), Some((19.9, 20.0)));
    }

    #[test]
    fn a_text_stays_on_its_footage_when_footage_before_it_is_deleted() {
        let mut edit = with_a_text();
        edit.split(2.0);

        edit.delete(&[0]);

        // The text labelled 4 s to 9 s of the source, which now plays
        // two seconds earlier.
        assert_eq!(edit.text_span(0), Some((2.0, 7.0)));
        assert_eq!((edit.texts[0].start, edit.texts[0].end), (4.0, 9.0));
    }

    #[test]
    fn a_text_whose_footage_is_all_deleted_shows_nowhere() {
        let mut edit = with_a_text();
        edit.split(3.0);
        edit.split(10.0);

        edit.delete(&[1]);

        assert_eq!(edit.text_span(0), None);
        assert!(edit.texts_at(3.0).is_empty());
        assert!(!edit.draws_text());
    }

    #[test]
    fn a_text_is_moved_whole_and_stays_inside_the_edit() {
        let mut edit = with_a_text();

        assert!(edit.move_text(0, 10.0));
        assert_eq!(edit.text_span(0), Some((10.0, 15.0)));

        assert!(edit.move_text(0, 99.0));
        assert_eq!(edit.text_span(0), Some((15.0, 20.0)));

        assert!(edit.move_text(0, -3.0));
        assert_eq!(edit.text_span(0), Some((0.0, 5.0)));

        assert!(!edit.move_text(0, 0.0));
        assert!(!edit.move_text(7, 1.0));
    }

    #[test]
    fn a_text_is_trimmed_at_either_edge_down_to_a_tenth_of_a_second() {
        let mut edit = with_a_text();

        assert!(edit.trim_text(0, Edge::Start, 6.0));
        assert_eq!(edit.text_span(0), Some((6.0, 9.0)));

        assert!(edit.trim_text(0, Edge::End, 12.5));
        assert_eq!(edit.text_span(0), Some((6.0, 12.5)));

        // An edge dragged past the other stops a tenth of a second short.
        assert!(edit.trim_text(0, Edge::Start, 30.0));
        assert_eq!(edit.text_span(0), Some((12.4, 12.5)));

        assert!(edit.trim_text(0, Edge::End, 99.0));
        assert_eq!(edit.text_span(0), Some((12.4, 20.0)));
        assert!(!edit.trim_text(0, Edge::End, 99.0));
    }

    #[test]
    fn a_text_moved_in_a_cut_edit_lands_on_the_footage_that_plays_there() {
        let mut edit = with_a_text();
        edit.split(10.0);
        edit.split(15.0);
        edit.delete(&[1]);

        // The text now shows over the cut: 12 s of the edit is 17 s of
        // the source.
        assert!(edit.move_text(0, 7.0));

        assert_eq!((edit.texts[0].start, edit.texts[0].end), (7.0, 17.0));
        assert_eq!(edit.text_span(0), Some((7.0, 12.0)));
    }

    #[test]
    fn a_text_that_ends_on_a_cut_ends_with_the_footage_before_it() {
        let mut edit = with_a_text();
        edit.split(10.0);
        edit.split(15.0);
        edit.delete(&[1]);

        assert!(edit.trim_text(0, Edge::End, 10.0));

        assert_eq!(edit.texts[0].end, 10.0);
        assert_eq!(edit.text_span(0), Some((4.0, 10.0)));
    }

    #[test]
    fn chips_that_overlap_go_in_rows_of_their_own_up_to_three() {
        let mut edit = twenty_seconds();
        for at in [0.0, 2.0, 4.0, 4.5, 5.0, 12.0] {
            edit.add_text(at);
        }

        // The fourth overlaps all three rows and shares the last; the
        // fifth fits after the first, and the sixth after everything.
        let rows = edit.text_rows(3);

        let expected = [Some(0), Some(1), Some(2), Some(2), Some(0), Some(0)];
        assert_eq!(rows, expected);
    }

    #[test]
    fn a_text_is_deleted() {
        let mut edit = with_a_text();
        edit.add_text(12.0);

        assert!(edit.delete_text(0));

        assert_eq!(edit.texts.len(), 1);
        assert_eq!(edit.text_span(0), Some((12.0, 17.0)));
        assert!(!edit.delete_text(1));
    }

    #[test]
    fn a_text_shows_from_its_start_up_to_its_end() {
        let edit = with_a_text();

        assert!(edit.texts_at(3.99).is_empty());
        assert_eq!(edit.texts_at(4.0).len(), 1);
        assert_eq!(edit.texts_at(8.99).len(), 1);
        assert!(edit.texts_at(9.0).is_empty());

        let shown = edit.texts_at(6.0)[0];
        assert_eq!(shown.text.words, "GG");
        assert_eq!((shown.opacity, shown.down, shown.scale), (1.0, 0.0, 1.0));
    }

    #[test]
    fn a_text_without_words_is_not_drawn() {
        let mut edit = twenty_seconds();
        edit.add_text(4.0);
        assert!(edit.texts_at(5.0).is_empty());
        assert!(!edit.draws_text());

        edit.texts[0].words = "  ".to_string();
        assert!(edit.texts_at(5.0).is_empty());

        edit.texts[0].words = "GG".to_string();
        assert!(edit.draws_text());
    }

    #[test]
    fn a_fade_takes_three_tenths_of_a_second_in_and_out() {
        let mut edit = with_a_text();
        edit.texts[0].motion_in = Motion::Fade;
        edit.texts[0].motion_out = Motion::Fade;

        assert!(near(edit.texts_at(4.0)[0].opacity, 0.0));
        assert!(near(edit.texts_at(4.15)[0].opacity, 0.5));
        assert!(near(edit.texts_at(4.3)[0].opacity, 1.0));
        assert!(near(edit.texts_at(8.7)[0].opacity, 1.0));
        assert!(near(edit.texts_at(8.85)[0].opacity, 0.5));
        // A fade moves nothing.
        assert_eq!(edit.texts_at(4.15)[0].down, 0.0);
        assert_eq!(edit.texts_at(4.15)[0].scale, 1.0);
    }

    #[test]
    fn a_slide_rises_into_place_and_sinks_away() {
        let mut edit = with_a_text();
        edit.texts[0].motion_in = Motion::Slide;
        edit.texts[0].motion_out = Motion::Slide;

        let arriving = edit.texts_at(4.0)[0];
        assert!(near(arriving.down, 0.08));
        assert!(near(arriving.opacity, 0.0));
        // Halfway through its time it is most of the way there: it
        // settles, it does not creep.
        assert!(near(edit.texts_at(4.15)[0].down, 0.01));
        assert!(near(edit.texts_at(4.3)[0].down, 0.0));
        assert!(near(edit.texts_at(8.85)[0].down, 0.01));
        assert_eq!(edit.texts_at(6.0)[0].scale, 1.0);
    }

    #[test]
    fn a_pop_grows_to_its_size_and_shrinks_away() {
        let mut edit = with_a_text();
        edit.texts[0].motion_in = Motion::Pop;
        edit.texts[0].motion_out = Motion::Pop;

        assert!(near(edit.texts_at(4.0)[0].scale, 0.6));
        assert!(near(edit.texts_at(4.15)[0].scale, 0.95));
        assert!(near(edit.texts_at(4.3)[0].scale, 1.0));
        assert!(near(edit.texts_at(8.85)[0].scale, 0.95));
        assert!(near(edit.texts_at(8.85)[0].opacity, 0.5));
        assert_eq!(edit.texts_at(4.15)[0].down, 0.0);
    }

    #[test]
    fn a_short_text_gives_each_motion_half_of_its_time() {
        let mut edit = with_a_text();
        edit.trim_text(0, Edge::End, 4.4);
        edit.texts[0].motion_in = Motion::Fade;
        edit.texts[0].motion_out = Motion::Fade;

        assert!(near(edit.texts_at(4.1)[0].opacity, 0.5));
        assert!(near(edit.texts_at(4.2)[0].opacity, 1.0));
        assert!(near(edit.texts_at(4.3)[0].opacity, 0.5));
    }

    #[test]
    fn a_box_shadow_or_outline_stands_out_against_the_letters() {
        assert_eq!(Colour::WHITE.against(), Colour::BLACK);
        assert_eq!(Colour([255, 214, 10]).against(), Colour::BLACK);
        assert_eq!(Colour::BLACK.against(), Colour::WHITE);
        assert_eq!(Colour([20, 20, 120]).against(), Colour::WHITE);
    }

    #[test]
    fn a_text_is_stored_with_its_edit_and_read_back() {
        let mut edit = with_a_text();
        edit.texts[0].font = Font::BebasNeue;
        edit.texts[0].colour = Colour([255, 214, 10]);
        edit.texts[0].motion_in = Motion::Pop;

        let stored = serde_json::to_string(&edit).unwrap();
        let read: Edit = serde_json::from_str(&stored).unwrap();

        assert_eq!(read, edit);
        assert!(stored.contains(r#""font":"BebasNeue""#));
    }

    #[test]
    fn an_edit_stored_before_there_were_texts_still_reads() {
        let stored = r#"{"source":"video.mp4","parts":[{"start":0.0,"end":2.5}]}"#;

        let read: Edit = serde_json::from_str(stored).unwrap();

        assert!(read.texts.is_empty());
    }

    #[test]
    fn a_text_stored_with_only_its_words_and_times_gets_the_usual_look() {
        let stored = r#"{"source":"video.mp4","parts":[{"start":0.0,"end":9.0}],
            "texts":[{"words":"GG","start":1.0,"end":2.0}]}"#;

        let read: Edit = serde_json::from_str(stored).unwrap();

        let expected = Text {
            words: "GG".to_string(),
            start: 1.0,
            end: 2.0,
            ..Text::default()
        };
        assert_eq!(read.texts, [expected]);
    }

    // ---- Speed, reverse and hold (#64) ----

    #[test]
    fn a_text_on_footage_played_faster_shows_for_its_time_in_the_edit() {
        let mut edit = twenty_seconds();
        edit.set_speed(&[], 2.0);
        let place = edit.add_text(2.0);

        // Five seconds of the edit are ten of the footage.
        let text = &edit.texts[place];
        assert!(near(text.start, 4.0) && near(text.end, 14.0));
        let (start, end) = edit.text_span(place).unwrap();
        assert!(near(start, 2.0) && near(end, 7.0), "{start} to {end}");

        assert!(edit.trim_text(place, Edge::End, 9.0));
        assert!(near(edit.text_span(place).unwrap().1, 9.0));
        assert!(near(edit.texts[place].end, 18.0));
    }

    #[test]
    fn a_text_added_on_a_part_played_backwards_shows_for_its_time() {
        let mut edit = twenty_seconds();
        assert!(edit.reverse(&[0], f64::INFINITY));
        let place = edit.add_text(2.0);

        let (start, end) = edit.text_span(place).expect("on show");
        assert!(near(start, 2.0) && near(end, 7.0), "{start} to {end}");
        assert!(edit.move_text(place, 4.0));
        let (start, end) = edit.text_span(place).expect("on show");
        assert!(near(start, 4.0) && near(end, 9.0), "{start} to {end}");
    }

    #[test]
    fn a_text_shows_only_on_the_video_it_was_added_on() {
        let mut edit = twenty_seconds();
        assert!(edit.join(Path::new("other.mp4"), Duration::from_secs(10)));

        // Added over the joined video at 2 s of its footage.
        let joined = edit.add_text(22.0);
        edit.texts[joined].words = "GG".to_string();
        assert_eq!(edit.texts[joined].video, 1);
        let (start, end) = edit.text_span(joined).expect("on show");
        assert!(near(start, 22.0) && near(end, 27.0), "{start} to {end}");
        assert_eq!(edit.texts_at(23.0).len(), 1);
        // The main video's same seconds show nothing.
        assert!(edit.texts_at(3.0).is_empty());

        // One on the main video stops where the main video does.
        let main = edit.add_text(17.0);
        edit.texts[main].words = "EZ".to_string();
        let (start, end) = edit.text_span(main).expect("on show");
        assert!(near(start, 17.0) && near(end, 20.0), "{start} to {end}");
        assert_eq!(edit.texts_at(21.0).len(), 0);
    }
}
