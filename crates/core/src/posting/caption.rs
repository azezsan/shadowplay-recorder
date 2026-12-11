//! The caption a post starts with: a hashtag made from the game's name,
//! then the user's saved hashtags. After a post the hashtags the user had
//! in the caption, other than the game's, are what is saved.

use std::path::Path;

use crate::share;

/// The saved hashtags of a new install.
pub const DEFAULT_HASHTAGS: &str = "#gaming";

/// The hashtag for a game: its name's letters and digits run together,
/// each word starting with a capital, as in `#EldenRing`. `None` for a
/// name with no letter in it, which no site takes as a hashtag.
pub fn hashtag(game: &str) -> Option<String> {
    let mut tag = String::from("#");
    let mut starts_word = true;
    for c in game.chars() {
        if c.is_alphanumeric() {
            if starts_word {
                tag.extend(c.to_uppercase());
            } else {
                tag.push(c);
            }
            starts_word = false;
        } else if c != '\'' && c != '’' {
            // An apostrophe is inside a word: `Baldur's` is one.
            starts_word = true;
        }
    }
    tag.chars().any(char::is_alphabetic).then_some(tag)
}

/// The caption the box is filled with for a video of `game`.
pub fn filled(game: Option<&str>, saved: &str) -> String {
    let games = game.and_then(hashtag);
    let mut tags: Vec<String> = Vec::new();
    for tag in games.into_iter().chain(hashtags(saved)) {
        if !tags.iter().any(|have| have.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
    }
    tags.join(" ")
}

/// The hashtags to save after `caption` was posted for a video of `game`:
/// every hashtag in it but the game's own, in order, each once.
pub fn own_hashtags(caption: &str, game: Option<&str>) -> String {
    filled(None, caption)
        .split(' ')
        .filter(|tag| {
            let games = game.and_then(hashtag);
            !games.is_some_and(|games| games.eq_ignore_ascii_case(tag))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The hashtags in a text: each `#` followed by letters, digits or `_`.
fn hashtags(text: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('#') {
        let after = &rest[at + 1..];
        let end = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        if end > 0 {
            tags.push(format!("#{}", &after[..end]));
        }
        rest = &after[end..];
    }
    tags
}

/// The game a video is of: the name of its game's folder, which is the
/// first folder under the recordings folder. `None` for a video elsewhere
/// and for a copy in the Shared folder.
pub fn game_of(video: &Path, recordings_folder: Option<&Path>) -> Option<String> {
    let inside = video.strip_prefix(recordings_folder?).ok()?;
    let mut parts = inside.components();
    let folder = parts.next()?.as_os_str().to_str()?;
    // The video itself, right in the recordings folder, has no game.
    parts.next()?;
    (folder != share::FOLDER).then(|| folder.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_games_name_becomes_one_hashtag() {
        assert_eq!(hashtag("Elden Ring").as_deref(), Some("#EldenRing"));
        assert_eq!(hashtag("Deadlock").as_deref(), Some("#Deadlock"));
        assert_eq!(hashtag("the finals").as_deref(), Some("#TheFinals"));
        assert_eq!(
            hashtag("Counter-Strike 2").as_deref(),
            Some("#CounterStrike2")
        );
        assert_eq!(
            hashtag("Baldur's Gate 3").as_deref(),
            Some("#BaldursGate3")
        );
        assert_eq!(hashtag("ELDEN RING").as_deref(), Some("#ELDENRING"));
        assert_eq!(hashtag("Pokémon: Z-A").as_deref(), Some("#PokémonZA"));
    }

    #[test]
    fn a_name_without_a_letter_gives_no_hashtag() {
        assert_eq!(hashtag("2048"), None);
        assert_eq!(hashtag("  "), None);
        assert_eq!(hashtag(""), None);
    }

    #[test]
    fn the_caption_is_the_games_hashtag_then_the_saved_ones() {
        assert_eq!(
            filled(Some("Elden Ring"), "#gaming"),
            "#EldenRing #gaming"
        );
        assert_eq!(
            filled(Some("Deadlock"), "#clips  #fps"),
            "#Deadlock #clips #fps"
        );
        assert_eq!(filled(None, "#gaming"), "#gaming");
        assert_eq!(filled(Some("Deadlock"), ""), "#Deadlock");
        assert_eq!(filled(None, ""), "");
    }

    #[test]
    fn a_saved_hashtag_that_is_the_games_is_not_said_twice() {
        assert_eq!(
            filled(Some("Deadlock"), "#deadlock #gaming"),
            "#Deadlock #gaming"
        );
    }

    #[test]
    fn the_hashtags_saved_after_a_post_are_the_users_own() {
        let caption = "what a round #Deadlock #clips, #fps! #clips";
        assert_eq!(own_hashtags(caption, Some("Deadlock")), "#clips #fps");
        assert_eq!(own_hashtags("no tags here", Some("Deadlock")), "");
        assert_eq!(own_hashtags("#a #b", None), "#a #b");
        assert_eq!(own_hashtags("# alone", None), "");
    }

    #[test]
    fn a_videos_game_is_its_folder_under_the_recordings_folder() {
        let root = Path::new("videos");
        let in_game = root.join("Elden Ring").join("a.mp4");
        assert_eq!(
            game_of(&in_game, Some(root)).as_deref(),
            Some("Elden Ring")
        );
        let deeper = root.join("Deadlock").join("old").join("a.mp4");
        assert_eq!(game_of(&deeper, Some(root)).as_deref(), Some("Deadlock"));

        assert_eq!(game_of(&root.join("a.mp4"), Some(root)), None);
        assert_eq!(game_of(&root.join("Shared").join("a.mp4"), Some(root)), None);
        assert_eq!(game_of(Path::new("elsewhere/Game/a.mp4"), Some(root)), None);
        assert_eq!(game_of(&in_game, None), None);
    }
}
