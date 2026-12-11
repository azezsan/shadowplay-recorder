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
}
