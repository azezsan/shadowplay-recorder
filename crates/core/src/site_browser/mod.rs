//! Posting to a site by driving the site's own page (ADR 0006).
//!
//! A site is a host and a list of steps. The driver runs the steps against a
//! [`Page`](page::Page), which is the site window's page seen through the
//! DevTools protocol. Nothing here opens a window: the app opens the site
//! window and hands the driver a [`Cdp`](cdp::Cdp) to talk through.
//!
//! - `steps`: the step data a site is written in, and the timeouts.
//! - `signs`: how a sign-in page and a captcha are recognised.
//! - `driver`: runs a step list, polling the page.
//! - `page`: what the driver needs from a page.
//! - `cdp`: that, done with DevTools protocol calls.
//! - `sites`: the sites the app posts to, each with its step list.
//! - `session`: whether a profile holds a site's sign-in, and emptying its
//!   cache.
//!
//! `docs/apis/webview2.md` records what is relied on from WebView2.

pub mod cdp;
pub mod driver;
pub mod page;
pub mod signs;
pub mod steps;

// The sites themselves, and a profile's sign-in and cache (#53).
pub mod session;
pub mod sites;

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod upload_flow;

use std::path::{Path, PathBuf};

/// The folder under the app's data folder that holds every site's profile.
pub const PROFILES_FOLDER: &str = "sites";

/// A site the app posts to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// A short name in lower case, such as `x`. It names the site's profile
    /// folder and is the only thing about a post that may be logged.
    pub name: String,
    /// The site's own host, such as `x.com`. Its subdomains count as the site.
    pub host: String,
}

impl Site {
    pub fn new(name: &str, host: &str) -> Self {
        Self {
            name: name.to_string(),
            host: host.to_ascii_lowercase(),
        }
    }

    /// The site's browser profile: its sign-in and cache, apart from every
    /// other site's. Signing out of a site deletes this folder.
    pub fn profile_folder(&self, data_folder: &Path) -> PathBuf {
        data_folder.join(PROFILES_FOLDER).join(&self.name)
    }

    /// True if a file may be attached to the page at `address`: only on the
    /// site's own host over https.
    ///
    /// A site whose host is `127.0.0.1` with a port is a test page, and is
    /// matched exactly over plain http. No real site has such a host.
    pub fn allows_attach(&self, address: &str) -> bool {
        let Some((scheme, rest)) = address.split_once("://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        // `user@host` would let a page dress another host up as the site's.
        if authority.contains('@') {
            return false;
        }
        let authority = authority.to_ascii_lowercase();
        if self.host.starts_with("127.0.0.1:") {
            return scheme == "http" && authority == self.host;
        }
        let host = authority.split(':').next().unwrap_or_default();
        scheme == "https"
            && (host == self.host
                || host
                    .strip_suffix(&self.host)
                    .is_some_and(|sub| sub.ends_with('.')))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_site_has_a_profile_folder_of_its_own() {
        let data = Path::new("data");
        let x = Site::new("x", "x.com").profile_folder(data);
        let tiktok = Site::new("tiktok", "tiktok.com").profile_folder(data);
        assert_eq!(x, Path::new("data").join("sites").join("x"));
        assert_ne!(x, tiktok);
    }

    #[test]
    fn a_file_attaches_only_on_the_sites_own_https_host() {
        let site = Site::new("x", "x.com");
        assert!(site.allows_attach("https://x.com/compose/post"));
        assert!(site.allows_attach("https://upload.x.com/"));
        assert!(site.allows_attach("https://X.com:443/a?b#c"));

        assert!(!site.allows_attach("http://x.com/compose/post"));
        assert!(!site.allows_attach("https://notx.com/"));
        assert!(!site.allows_attach("https://x.com.evil.example/"));
        assert!(!site.allows_attach("https://evil.example/x.com"));
        assert!(!site.allows_attach("https://x.com@evil.example/"));
        assert!(!site.allows_attach("https://evil.example/?next=https://x.com/"));
        assert!(!site.allows_attach("about:blank"));
        assert!(!site.allows_attach("http://127.0.0.1:8080/"));
    }

    #[test]
    fn a_test_page_on_loopback_is_matched_exactly() {
        let site = Site::new("test", "127.0.0.1:8080");
        assert!(site.allows_attach("http://127.0.0.1:8080/upload"));
        assert!(!site.allows_attach("http://127.0.0.1:8081/upload"));
        assert!(!site.allows_attach("http://127.0.0.1:80800/upload"));
        assert!(!site.allows_attach("https://127.0.0.1:8080/upload"));
    }
}
