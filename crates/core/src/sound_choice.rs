//! The player's sound menu: which of a video's sound tracks is heard.
//!
//! A recording made by the app carries the full mix as its first track and
//! then one track per sound row (`crate::sound::SoundSettings::track_names`).
//! So "All sounds" is the first track, and every other entry is one of the
//! tracks after it, by the name the file gives it. A file with one track,
//! or none, has no menu.

/// The menu's first entry: everything that was recorded.
pub const ALL_SOUNDS: &str = "All sounds";

/// One entry of the sound menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundChoice {
    /// What the menu calls it.
    pub name: String,
    /// The sound track it plays, counting the file's tracks from zero.
    pub track: usize,
}

/// The sound menu of a file whose tracks have these titles, in the file's
/// order. Empty for a file without separate tracks: the menu is not shown.
pub fn sound_menu(titles: &[Option<String>]) -> Vec<SoundChoice> {
    if titles.len() < 2 {
        return Vec::new();
    }
    titles
        .iter()
        .enumerate()
        .map(|(track, title)| SoundChoice {
            name: match title.as_deref().map(str::trim) {
                _ if track == 0 => ALL_SOUNDS.to_string(),
                Some(title) if !title.is_empty() => title.to_string(),
                _ => format!("Track {}", track + 1),
            },
            track,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(titles: &[Option<&str>]) -> Vec<(String, usize)> {
        let titles: Vec<Option<String>> = titles.iter().map(|t| t.map(str::to_string)).collect();
        sound_menu(&titles)
            .into_iter()
            .map(|choice| (choice.name, choice.track))
            .collect()
    }

    #[test]
    fn a_file_with_one_track_or_none_has_no_menu() {
        assert_eq!(names(&[]), []);
        assert_eq!(names(&[Some("Full mix")]), []);
    }

    #[test]
    fn several_tracks_are_all_sounds_and_then_each_named_track() {
        assert_eq!(
            names(&[Some("Full mix"), Some("Microphone"), Some("Game")]),
            [
                ("All sounds".to_string(), 0),
                ("Microphone".to_string(), 1),
                ("Game".to_string(), 2),
            ]
        );
    }

    #[test]
    fn a_track_without_a_name_goes_by_its_number() {
        assert_eq!(
            names(&[None, None, Some("  ")]),
            [
                ("All sounds".to_string(), 0),
                ("Track 2".to_string(), 1),
                ("Track 3".to_string(), 2),
            ]
        );
    }
}
