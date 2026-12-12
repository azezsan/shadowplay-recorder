//! The hover preview's rules: which card plays, when it starts and what
//! stops it.
//!
//! A card plays a muted, looping hover preview once the pointer has been
//! at rest on it for [`REST`]. One card previews at a time. A scroll, the
//! pointer leaving the card, or a press stops it, and so does anything
//! that needs the file closed. A screenshot never previews, and neither
//! does a file that is online-only: playing it would download it.
//!
//! [`HoverPreview`] holds no clock. The page tells it where the pointer
//! is and gets a [`Rest`] to bring back once [`REST`] has passed; a rest
//! the pointer has moved on from since then starts nothing.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Item;

/// How long the pointer is at rest on a card before its hover preview
/// starts.
pub const REST: Duration = Duration::from_millis(600);

/// The widest a hover preview's pictures are decoded, in pixels. A card
/// narrower than this is decoded at the card's width.
pub const HOVER_PREVIEW_WIDTH: u32 = 1280;

/// Whether an item's card may play a hover preview: a video on this PC
/// that pictures can be read from. A screenshot has nothing to play, and
/// playing an online-only file would make its provider download it.
pub fn plays_a_hover_preview(item: &Item) -> bool {
    let no_picture = item.facts.is_some_and(|facts| facts.picture.is_none());
    item.kind.is_video() && !item.is_online_only() && !no_picture
}

/// The pointer's rest on a card, to hand back to [`HoverPreview::rested`]
/// after [`REST`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rest(u64);

/// What the pointer's place means for the hover preview.
#[derive(Debug, Default)]
pub struct HoverPreview {
    /// The card the pointer is at rest on, with the number of its rest.
    resting: Option<(PathBuf, u64)>,
    playing: Option<PathBuf>,
    rests: u64,
}

impl HoverPreview {
    /// The pointer moved on the card of `file`, or came to it. `plays` is
    /// whether the file is one that may preview: a video that is on this
    /// PC. Returns the rest to wait out, or `None` when there is nothing
    /// to wait for: the card already previews or never will.
    pub fn pointer_on(&mut self, file: &Path, plays: bool) -> Option<Rest> {
        if self.playing.as_deref() == Some(file) {
            return None;
        }
        // The pointer is on another card: one card previews at a time.
        self.playing = None;
        self.resting = None;
        if !plays {
            return None;
        }
        self.rests += 1;
        self.resting = Some((file.to_path_buf(), self.rests));
        Some(Rest(self.rests))
    }

    /// [`REST`] has passed since `rest` was handed out. Returns the file
    /// whose hover preview starts now, if the pointer has been at rest on
    /// its card all that time.
    pub fn rested(&mut self, rest: Rest) -> Option<&Path> {
        let (_, number) = self.resting.as_ref()?;
        if *number != rest.0 {
            return None;
        }
        self.playing = self.resting.take().map(|(file, _)| file);
        self.playing.as_deref()
    }

    /// The pointer left the card of `file`.
    pub fn pointer_left(&mut self, file: &Path) {
        let is = |other: Option<&Path>| other == Some(file);
        if is(self.playing.as_deref()) || is(self.resting.as_ref().map(|(f, _)| f.as_path())) {
            self.stop();
        }
    }

    /// The page scrolled, a button was pressed, or the file is needed
    /// closed. Nothing previews until the pointer moves again.
    pub fn stop(&mut self) {
        self.playing = None;
        self.resting = None;
    }

    /// The file whose hover preview plays.
    pub fn playing(&self) -> Option<&Path> {
        self.playing.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::cloud::Presence;
    use crate::library::{Facts, Kind};

    fn video() -> Item {
        Item {
            path: "a.mp4".into(),
            kind: Kind::Recording,
            group: None,
            title: String::new(),
            modified: SystemTime::UNIX_EPOCH,
            size: 1,
            facts: None,
            made_by_the_app: true,
            kept: false,
            match_id: None,
            presence: Presence::Here,
        }
    }

    #[test]
    fn only_a_video_on_this_pc_with_pictures_to_read_plays_a_hover_preview() {
        assert!(plays_a_hover_preview(&video()), "not yet read");
        let read = Facts {
            length: Some(Duration::from_secs(10)),
            picture: Some((1920, 1080)),
        };
        assert!(plays_a_hover_preview(&Item {
            facts: Some(read),
            ..video()
        }));
        for kind in [Kind::Clip, Kind::Export] {
            assert!(plays_a_hover_preview(&Item { kind, ..video() }));
        }

        let screenshot = Item {
            kind: Kind::Screenshot,
            ..video()
        };
        let online_only = Item {
            presence: Presence::OnlineOnly,
            ..video()
        };
        let no_picture = Item {
            facts: Some(Facts {
                length: Some(Duration::from_secs(10)),
                picture: None,
            }),
            ..video()
        };
        for item in [screenshot, online_only, no_picture] {
            assert!(!plays_a_hover_preview(&item), "{item:?}");
        }
    }

    fn a() -> &'static Path {
        Path::new("a.mp4")
    }

    fn b() -> &'static Path {
        Path::new("b.mp4")
    }

    #[test]
    fn a_card_previews_once_the_pointer_has_rested_on_it() {
        let mut hover = HoverPreview::default();

        let rest = hover.pointer_on(a(), true).expect("a rest to wait out");

        assert_eq!(hover.playing(), None, "before the rest has passed");
        assert_eq!(hover.rested(rest), Some(a()));
        assert_eq!(hover.playing(), Some(a()));
    }

    #[test]
    fn a_pointer_that_moves_on_the_card_starts_its_rest_again() {
        let mut hover = HoverPreview::default();
        let first = hover.pointer_on(a(), true).unwrap();
        let second = hover.pointer_on(a(), true).unwrap();

        assert_eq!(hover.rested(first), None, "the pointer moved since");
        assert_eq!(hover.rested(second), Some(a()));
    }

    #[test]
    fn a_pointer_that_moves_on_a_previewing_card_changes_nothing() {
        let mut hover = HoverPreview::default();
        let rest = hover.pointer_on(a(), true).unwrap();
        hover.rested(rest);

        assert_eq!(hover.pointer_on(a(), true), None);
        assert_eq!(hover.playing(), Some(a()));
    }

    #[test]
    fn leaving_the_card_stops_its_preview_and_its_rest() {
        let mut hover = HoverPreview::default();
        let rest = hover.pointer_on(a(), true).unwrap();
        hover.pointer_left(a());
        assert_eq!(hover.rested(rest), None, "left before the rest passed");

        let rest = hover.pointer_on(a(), true).unwrap();
        hover.rested(rest);
        hover.pointer_left(a());
        assert_eq!(hover.playing(), None);
    }

    #[test]
    fn leaving_another_card_stops_nothing() {
        let mut hover = HoverPreview::default();
        let rest = hover.pointer_on(a(), true).unwrap();
        hover.rested(rest);

        // The leave of the card the pointer came from arrives late.
        hover.pointer_left(b());

        assert_eq!(hover.playing(), Some(a()));
    }

    #[test]
    fn a_stop_ends_the_preview_until_the_pointer_moves_again() {
        let mut hover = HoverPreview::default();
        let rest = hover.pointer_on(a(), true).unwrap();
        hover.rested(rest);

        hover.stop();

        assert_eq!(hover.playing(), None);
        assert_eq!(hover.rested(rest), None);
        let rest = hover.pointer_on(a(), true).expect("a new rest");
        assert_eq!(hover.rested(rest), Some(a()));
    }

    #[test]
    fn a_stop_during_the_rest_starts_nothing() {
        let mut hover = HoverPreview::default();
        let rest = hover.pointer_on(a(), true).unwrap();

        hover.stop();

        assert_eq!(hover.rested(rest), None);
    }

    #[test]
    fn one_card_previews_at_a_time() {
        let mut hover = HoverPreview::default();
        let rest = hover.pointer_on(a(), true).unwrap();
        hover.rested(rest);

        let rest = hover.pointer_on(b(), true).unwrap();

        assert_eq!(hover.playing(), None, "the first stops at once");
        assert_eq!(hover.rested(rest), Some(b()));
        assert_eq!(hover.playing(), Some(b()));
    }

    #[test]
    fn a_file_that_does_not_play_never_previews() {
        let mut hover = HoverPreview::default();
        let rest = hover.pointer_on(a(), true).unwrap();
        hover.rested(rest);

        // A screenshot, or a file that is online-only.
        assert_eq!(hover.pointer_on(b(), false), None);

        assert_eq!(hover.playing(), None, "the pointer is on another card");
        assert_eq!(hover.rested(rest), None);
    }
}
