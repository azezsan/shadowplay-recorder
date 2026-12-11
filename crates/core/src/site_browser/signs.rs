//! How a sign-in page and a captcha are recognised. The signs come from the
//! sharing reference of spec #21 and are a starting point: the sites change.

use super::page::Look;

/// A visible captcha frame shorter than this is a badge, not a challenge.
pub const CAPTCHA_MIN_HEIGHT: f64 = 70.0;

/// Google refuses to sign in here, and every Google sign-in goes through it.
const GOOGLE_ACCOUNTS_HOST: &str = "accounts.google.com";

/// Words in an address's path that mean a sign-in page.
const SIGN_IN_PATH_WORDS: [&str; 4] = ["login", "signin", "sign-in", "sign_in"];

/// True if the page asks the user to sign in: it shows a password field, its
/// address looks like a login page, or it is on Google's accounts host.
pub fn is_sign_in(look: &Look) -> bool {
    if look.password_field {
        return true;
    }
    let address = look.address.to_ascii_lowercase();
    let Some((_, rest)) = address.split_once("://") else {
        return false;
    };
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let host = authority.split(':').next().unwrap_or_default();
    // Only the path: a `?next=/login` on a signed-in page is not a sign-in.
    let path = path.split(['?', '#']).next().unwrap_or_default();
    host == GOOGLE_ACCOUNTS_HOST || SIGN_IN_PATH_WORDS.iter().any(|word| path.contains(word))
}

/// True if the page shows a captcha the user must solve.
pub fn is_captcha(look: &Look) -> bool {
    look.captcha_height >= CAPTCHA_MIN_HEIGHT
}

// #56: Google's refusal to sign in inside an app's own browser.

/// A word in the path of the page Google shows instead of its sign-in when
/// it will not sign in here (`/v3/signin/rejected`, and
/// `deniedsigninrejected` before it).
const REFUSED_PATH_WORD: &str = "rejected";

/// What that page says, under "Couldn't sign you in".
pub const REFUSED_TEXT: &str = "This browser or app may not be secure";

/// True if the page is on Google's accounts host, where its refusal shows.
pub fn is_googles_sign_in(look: &Look) -> bool {
    host_and_path(&look.address).is_some_and(|(host, _)| host == GOOGLE_ACCOUNTS_HOST)
}

/// True if the page's address is that of Google's refusal to sign in here.
/// No waiting gets past it: the user's own browser is the way.
pub fn is_refused(look: &Look) -> bool {
    host_and_path(&look.address).is_some_and(|(host, path)| {
        host == GOOGLE_ACCOUNTS_HOST && path.contains(REFUSED_PATH_WORD)
    })
}

/// An address's host and its path, in lower case, without port, query or
/// fragment.
fn host_and_path(address: &str) -> Option<(String, String)> {
    let address = address.to_ascii_lowercase();
    let (_, rest) = address.split_once("://")?;
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let host = authority.split(':').next().unwrap_or_default();
    let path = path.split(['?', '#']).next().unwrap_or_default();
    Some((host.to_string(), path.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> Look {
        Look {
            address: address.to_string(),
            ..Look::default()
        }
    }

    #[test]
    fn a_password_field_means_a_sign_in_page() {
        let look = Look {
            password_field: true,
            ..at("https://www.instagram.com/")
        };
        assert!(is_sign_in(&look));
    }

    #[test]
    fn a_login_style_address_means_a_sign_in_page() {
        assert!(is_sign_in(&at("https://x.com/i/flow/login")));
        assert!(is_sign_in(&at("https://www.tiktok.com/login/qrcode")));
        assert!(is_sign_in(&at("https://www.instagram.com/accounts/login/")));
        assert!(is_sign_in(&at("https://example.com/SignIn?x=1")));
    }

    #[test]
    fn googles_accounts_host_means_a_sign_in_page() {
        assert!(is_sign_in(&at(
            "https://accounts.google.com/v3/signin/identifier"
        )));
        assert!(is_sign_in(&at("https://accounts.google.com/")));
    }

    #[test]
    fn an_ordinary_page_is_not_a_sign_in_page() {
        assert!(!is_sign_in(&at("https://x.com/intent/tweet?text=hello")));
        assert!(!is_sign_in(&at("https://x.com/home?next=/login")));
        assert!(!is_sign_in(&at("https://login.example.com/home")));
        assert!(!is_sign_in(&at("about:blank")));
    }

    #[test]
    fn a_captcha_is_a_visible_frame_at_least_70_pixels_tall() {
        let frame = |height| Look {
            captcha_height: height,
            ..at("https://x.com/")
        };
        assert!(!is_captcha(&frame(0.0)));
        assert!(!is_captcha(&frame(69.0)));
        assert!(is_captcha(&frame(70.0)));
        assert!(is_captcha(&frame(480.0)));
    }

    // #56.
    #[test]
    fn googles_refusal_to_sign_in_here_is_known_by_its_address() {
        assert!(is_refused(&at(
            "https://accounts.google.com/v3/signin/rejected?app_domain=x&rhlk=js"
        )));
        assert!(is_refused(&at(
            "https://accounts.google.com/signin/v2/deniedsigninrejected"
        )));
        // Its sign-in itself is not a refusal, and nor is another host's page.
        assert!(!is_refused(&at(
            "https://accounts.google.com/v3/signin/identifier?continue=rejected"
        )));
        assert!(!is_refused(&at("https://studio.youtube.com/rejected")));
        assert!(!is_refused(&at("about:blank")));
    }

    #[test]
    fn googles_sign_in_is_known_by_its_host() {
        assert!(is_googles_sign_in(&at(
            "https://accounts.google.com/v3/signin/challenge/pwd"
        )));
        assert!(!is_googles_sign_in(&at("https://x.com/i/flow/login")));
        assert!(!is_googles_sign_in(&at(
            "https://x.com/?next=accounts.google.com"
        )));
    }
}
