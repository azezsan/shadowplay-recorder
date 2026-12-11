//! The sites the app posts to, one module each, and what the app needs to
//! know of a site to offer it: its name, where its sign-in is, the cookie
//! that means signed in, what it takes, and its step list.
//!
//! Adding a site is a module here with a [`Listed`] constant and a line at
//! the end of [`ALL`]. The share panel's tile, the accounts page's row and
//! the copy made for it all come from that entry. Each module keeps a page
//! that mimics the site's upload flow and a test that runs its step list
//! against it in a real browser, as `x` does.

pub mod x;

// TikTok (#54).
pub mod tiktok;

// Instagram (#55).
pub mod instagram;
// #56.
pub mod youtube;

// #58: not a site an account posts to, so it is not in `ALL`.
pub mod streamable;

use std::path::Path;
use std::time::Duration;

use super::Site;
use super::steps::Step;

/// What one post puts into a site's step list.
#[derive(Debug, Clone, Copy)]
pub struct Post<'a> {
    /// The copy made for the site.
    pub file: &'a Path,
    pub caption: &'a str,
}

/// What a site takes. Constants, read from the sharing reference of spec
/// #21 and each site's own help pages; `docs/apis/` has a page per site.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// The longest video.
    pub longest: Duration,
    /// The largest file, in bytes.
    pub largest: u64,
    /// The most pixels on the picture's shorter side.
    pub short_side: u32,
    /// The most frames a second.
    pub frames_per_second: f64,
}

/// A site as the app lists it.
#[derive(Debug, Clone, Copy)]
pub struct Listed {
    /// A short name in lower case. It names the profile folder and is the
    /// only name a log holds.
    pub name: &'static str,
    /// The site as the window names it.
    pub label: &'static str,
    pub host: &'static str,
    /// Where the accounts page's Sign in goes.
    pub sign_in: &'static str,
    /// The cookie the site sets once signed in. Only whether it is there is
    /// ever read: never its value.
    pub session_cookie: &'static str,
    /// Where the user's own browser is sent to post by hand.
    pub by_hand: &'static str,
    pub limits: Limits,
    /// The step list for one post.
    pub steps: fn(&Post) -> Vec<Step>,
    /// The steps that wait for the site's own confirmation after a
    /// hand-over, while the user finishes the post.
    pub confirm: fn() -> Vec<Step>,
}

impl Listed {
    pub fn site(&self) -> Site {
        Site::new(self.name, self.host)
    }

    /// An address on the site that the session cookie is read for.
    pub fn address(&self) -> String {
        format!("https://{}/", self.host)
    }

    /// Whether a post to the site leaves nothing for the user to do: no
    /// step of its list puts the window in front of them (#54).
    pub fn posts_by_itself(&self) -> bool {
        let post = Post {
            file: Path::new(""),
            caption: "",
        };
        (self.steps)(&post).iter().all(|step| !step.shown)
    }
}

/// Every site, in the order the share panel and the accounts page show
/// them. A new site is a line at the end.
pub const ALL: &[&Listed] = &[
    &x::X,
    // TikTok (#54).
    &tiktok::TIKTOK,
    // Instagram (#55).
    &instagram::INSTAGRAM,
    // #56.
    &youtube::YOUTUBE,
];

/// The site with this name.
pub fn named(name: &str) -> Option<&'static Listed> {
    ALL.iter().copied().find(|site| site.name == name)
}

// #56: what the window says of a site whose last step is not a press of
// Post. `Listed` has no field for it while other sites are being added
// beside this one; these two look the site up by its name instead.

/// What the user does in `listed`'s window at its last step, as the status
/// line says it.
pub fn last_step(listed: &Listed) -> &'static str {
    if listed.name == youtube::YOUTUBE.name {
        youtube::LAST_STEP
    } else {
        "Press Post there."
    }
}

/// What the share panel says under its main button with `listed` chosen.
pub fn note(listed: &Listed) -> String {
    if listed.name == youtube::YOUTUBE.name {
        youtube::NOTE.to_string()
    } else {
        format!(
            "The video is put in {}'s own page. You press Post there.",
            listed.label
        )
    }
}

/// `text` as it goes into an address's query: everything but letters,
/// digits and `-._~` as `%XX` of its UTF-8 bytes.
pub fn in_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_site_has_a_name_of_its_own_and_is_found_by_it() {
        let names: HashSet<_> = ALL.iter().map(|site| site.name).collect();
        assert_eq!(names.len(), ALL.len());
        for site in ALL {
            assert_eq!(named(site.name).unwrap().label, site.label);
            assert_eq!(site.name, site.name.to_lowercase());
        }
        assert!(named("nowhere").is_none());
    }

    #[test]
    fn a_sites_own_pages_are_on_its_host_over_https() {
        for listed in ALL {
            let site = listed.site();
            assert!(site.allows_attach(listed.sign_in), "{}", listed.name);
            assert!(site.allows_attach(listed.by_hand), "{}", listed.name);
            assert!(site.allows_attach(&listed.address()), "{}", listed.name);
        }
    }

    #[test]
    fn a_site_posts_by_itself_unless_a_step_is_the_users() {
        assert!(!x::X.posts_by_itself(), "the user presses Post on X");
        assert!(tiktok::TIKTOK.posts_by_itself());
        assert!(instagram::INSTAGRAM.posts_by_itself());
    }

    #[test]
    fn text_in_a_query_keeps_only_what_an_address_takes_as_it_is() {
        assert_eq!(in_query("gg wp"), "gg%20wp");
        assert_eq!(in_query("#EldenRing #gaming"), "%23EldenRing%20%23gaming");
        assert_eq!(in_query("a&b=c?d/e"), "a%26b%3Dc%3Fd%2Fe");
        assert_eq!(in_query("é\n"), "%C3%A9%0A");
        assert_eq!(in_query("A-z_0.9~"), "A-z_0.9~");
    }

    // #56.
    #[test]
    fn each_site_says_what_the_user_does_at_its_last_step() {
        assert_eq!(last_step(&x::X), "Press Post there.");
        assert_eq!(
            last_step(&youtube::YOUTUBE),
            "Choose the audience and the visibility and press Publish there."
        );
        assert_eq!(
            note(&x::X),
            "The video is put in X's own page. You press Post there."
        );
        assert!(note(&youtube::YOUTUBE).ends_with("press Publish there."));
    }
}
