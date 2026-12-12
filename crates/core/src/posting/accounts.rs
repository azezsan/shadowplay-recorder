//! What the accounts page says of a site's sign-in, and signing out.
//!
//! The sign-in itself is the site's cookies in its profile folder. What
//! the app keeps beside it is one word per site ([`Kept`]): that the
//! session cookie was seen, or that the site has since asked to sign in
//! again. Signing out deletes the profile folder, and with it everything
//! the site left on this PC.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// What is remembered of a site's sign-in between runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kept {
    /// The site's session cookie was seen.
    Connected,
    /// The site asked to sign in during a post, after it was connected.
    NeedsSignIn,
}

/// A site's sign-in as the accounts page shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Account {
    Connected,
    NotConnected,
    /// The sign-in window is up and the app is looking for the session.
    Checking,
    NeedsSignIn,
}

impl Account {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::NotConnected => "Not connected",
            Self::Checking => "Checking…",
            Self::NeedsSignIn => "Needs signing in again",
        }
    }

    /// Whether the row offers Sign out. Otherwise it offers Sign in.
    pub fn signs_out(self) -> bool {
        self == Self::Connected
    }
}

/// A site's sign-in, from what is remembered of it and whether its profile
/// folder is there. Without the folder there is no sign-in, whatever is
/// remembered.
pub fn account(kept: Option<Kept>, profile_exists: bool, checking: bool) -> Account {
    if checking {
        return Account::Checking;
    }
    match kept {
        Some(Kept::Connected) if profile_exists => Account::Connected,
        Some(Kept::NeedsSignIn) if profile_exists => Account::NeedsSignIn,
        _ => Account::NotConnected,
    }
}

/// How often and how long deleting a profile folder is tried: the browser
/// lets go of its files a moment after its window closes.
pub const DELETE_TRIES: u32 = 20;
pub const DELETE_EVERY: Duration = Duration::from_millis(500);

/// Signs out of a site by deleting its profile folder: its cookies, its
/// cache and everything else it stored. A folder that is not there is
/// already signed out.
pub fn sign_out(profile_folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(profile_folder) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_is_connected_only_with_its_profile_folder() {
        assert_eq!(account(None, false, false), Account::NotConnected);
        // Opening the site's window makes the folder; that is no sign-in.
        assert_eq!(account(None, true, false), Account::NotConnected);
        assert_eq!(
            account(Some(Kept::Connected), true, false),
            Account::Connected
        );
        // The folder was deleted by hand.
        assert_eq!(
            account(Some(Kept::Connected), false, false),
            Account::NotConnected
        );
        assert_eq!(
            account(Some(Kept::NeedsSignIn), true, false),
            Account::NeedsSignIn
        );
        assert_eq!(
            account(Some(Kept::Connected), true, true),
            Account::Checking
        );
    }

    #[test]
    fn the_states_read_as_the_accounts_page_says_them() {
        let labels = [
            Account::Connected,
            Account::NotConnected,
            Account::Checking,
            Account::NeedsSignIn,
        ]
        .map(Account::label);
        assert_eq!(
            labels,
            [
                "Connected",
                "Not connected",
                "Checking…",
                "Needs signing in again"
            ]
        );
        assert!(Account::Connected.signs_out());
        assert!(!Account::NeedsSignIn.signs_out());
        assert!(!Account::NotConnected.signs_out());
    }

    #[test]
    fn signing_out_deletes_the_whole_profile_folder() {
        let data = tempfile::tempdir().unwrap();
        let profile = data.path().join("sites").join("x");
        fs::create_dir_all(profile.join("EBWebView").join("Default")).unwrap();
        fs::write(
            profile.join("EBWebView").join("Default").join("Cookies"),
            "c",
        )
        .unwrap();
        let other = data.path().join("sites").join("tiktok");
        fs::create_dir_all(&other).unwrap();

        sign_out(&profile).unwrap();

        assert!(!profile.exists());
        assert!(other.exists(), "another site's sign-in is left alone");
        // Signed out already.
        sign_out(&profile).unwrap();
    }
}
