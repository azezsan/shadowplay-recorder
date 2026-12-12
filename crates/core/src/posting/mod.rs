//! Posting a video to a site: the rules that need no window, no video and
//! no browser. The step lists and the driver are `site_browser`'s; the
//! sites are listed in `site_browser::sites`.
//!
//! - `caption`: the caption a post starts with, a hashtag from the game's
//!   name and the user's saved hashtags.
//! - `copy`: the part of a video a site takes, the plan for the copy made
//!   for it, where that copy is kept and when it is deleted.
//! - `accounts`: what the accounts page says of a site's sign-in, and
//!   signing out.
//! - `stage`: how far a post is, in the words the status line shows and in
//!   the words a log may hold.
//! - `everywhere`: a post to X, TikTok and Instagram together: the part
//!   they all take, the files to make and each site's row (#57).
//! - [`Remembered`]: the saved hashtags and which sites were signed in to,
//!   in a small file of its own in the app's data folder.
//!
//! Nothing here ever holds a password or a session: a sign-in lives only
//! in the site's profile folder, as the browser's own cookies.

pub mod accounts;
pub mod caption;
pub mod copy;
pub mod stage;
// #57.
pub mod everywhere;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::edit::vertical::Vertical;

/// What posting remembers between runs. It names sites and holds
/// hashtags: never an account's name, a link or anything of a sign-in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    /// The user's own hashtags, as they were in the last caption posted.
    pub hashtags: String,
    /// By site name: what was last known of the site's sign-in.
    pub accounts: BTreeMap<String, accounts::Kept>,

    // ---- Vertical 9:16 (#67) ----
    /// By site name: how a video is made vertical for the site, or `None`
    /// for its own shape. A site not here has the default
    /// ([`Remembered::vertical`]). Left out of the file while it is the
    /// default.
    #[serde(skip_serializing_if = "is_the_default_vertical")]
    pub vertical: BTreeMap<String, Option<Vertical>>,
}

impl Default for Remembered {
    fn default() -> Self {
        Self {
            hashtags: caption::DEFAULT_HASHTAGS.to_string(),
            accounts: BTreeMap::new(),
            vertical: default_vertical(),
        }
    }
}

// ---- Vertical 9:16 (#67) ----

/// The sites a new install posts to in 9:16, with the blurred
/// background: the ones that show videos upright.
pub const VERTICAL_BY_DEFAULT: [&str; 2] = ["tiktok", "instagram"];

fn default_vertical() -> BTreeMap<String, Option<Vertical>> {
    VERTICAL_BY_DEFAULT
        .iter()
        .map(|site| (site.to_string(), Some(Vertical::Blurred)))
        .collect()
}

fn is_the_default_vertical(vertical: &BTreeMap<String, Option<Vertical>>) -> bool {
    *vertical == default_vertical()
}

impl Remembered {
    /// How a video is made vertical for the site called `site`, or `None`
    /// to post it in its own shape.
    pub fn vertical(&self, site: &str) -> Option<Vertical> {
        self.vertical.get(site).copied().flatten()
    }

    /// Remembers how a video is made vertical for the site called `site`.
    pub fn set_vertical(&mut self, site: &str, vertical: Option<Vertical>) {
        self.vertical.insert(site.to_string(), vertical);
    }
}

impl Remembered {
    /// What was saved in `file`, or the defaults if nothing usable is
    /// there.
    pub fn load(file: &Path) -> Self {
        fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the file whole, so a crash cannot leave half of it.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let part = file.with_extension("part");
        fs::write(&part, serde_json::to_string_pretty(self)?)?;
        fs::rename(part, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_install_starts_with_the_gaming_hashtag_and_no_accounts() {
        let folder = tempfile::tempdir().unwrap();
        let remembered = Remembered::load(&folder.path().join("posting.json"));
        assert_eq!(remembered.hashtags, "#gaming");
        assert!(remembered.accounts.is_empty());
    }

    #[test]
    fn what_is_remembered_comes_back_and_names_only_sites_and_hashtags() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("data").join("posting.json");
        let mut remembered = Remembered {
            hashtags: "#clips #fps".into(),
            ..Remembered::default()
        };
        remembered
            .accounts
            .insert("x".into(), accounts::Kept::Connected);

        remembered.save(&file).unwrap();

        assert_eq!(Remembered::load(&file), remembered);
        let text = fs::read_to_string(&file).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({ "hashtags": "#clips #fps", "accounts": { "x": "Connected" } })
        );
    }

    #[test]
    fn a_new_install_posts_upright_to_tiktok_and_instagram_with_the_blurred_background() {
        let folder = tempfile::tempdir().unwrap();
        let remembered = Remembered::load(&folder.path().join("posting.json"));

        assert_eq!(remembered.vertical("tiktok"), Some(Vertical::Blurred));
        assert_eq!(remembered.vertical("instagram"), Some(Vertical::Blurred));
        assert_eq!(remembered.vertical("x"), None);
        assert_eq!(remembered.vertical("youtube"), None);
    }

    #[test]
    fn the_vertical_form_is_remembered_per_site() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("posting.json");
        let mut remembered = Remembered::default();
        remembered.set_vertical("tiktok", None);
        remembered.set_vertical("x", Some(Vertical::Crop { position: 0.3 }));

        remembered.save(&file).unwrap();
        let read = Remembered::load(&file);

        assert_eq!(read.vertical("tiktok"), None, "turned off stays off");
        assert_eq!(read.vertical("x"), Some(Vertical::Crop { position: 0.3 }));
        assert_eq!(read.vertical("instagram"), Some(Vertical::Blurred));
        assert_eq!(read, remembered);
    }

    #[test]
    fn a_file_from_before_the_vertical_form_gets_its_defaults() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("posting.json");
        fs::write(&file, r##"{ "hashtags": "#fps", "accounts": {} }"##).unwrap();

        let read = Remembered::load(&file);

        assert_eq!(read.hashtags, "#fps");
        assert_eq!(read.vertical("tiktok"), Some(Vertical::Blurred));
    }

    #[test]
    fn a_broken_file_gives_the_defaults() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("posting.json");
        fs::write(&file, "{ not json").unwrap();
        assert_eq!(Remembered::load(&file), Remembered::default());
    }
}
