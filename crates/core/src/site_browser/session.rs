//! What is asked of a site's browser profile apart from a post: whether
//! the site's sign-in is there, and emptying the cache.
//!
//! The sign-in lives only in the profile folder, as the browser's own
//! cookies. The app reads one thing about it, whether the site's session
//! cookie exists, and never a cookie's value.

use serde_json::json;

use super::cdp::Cdp;

/// True if the page's browser holds a cookie called `name` for `address`.
/// The error text is logged, so it holds neither.
pub fn has_cookie(cdp: &mut dyn Cdp, address: &str, name: &str) -> Result<bool, String> {
    let reply = cdp.call("Network.getCookies", json!({ "urls": [address] }))?;
    let cookies = reply["cookies"]
        .as_array()
        .ok_or("the cookies could not be read")?;
    // Only the names are looked at. The values go no further than here.
    Ok(cookies.iter().any(|cookie| cookie["name"] == name))
}

/// Empties the browser's cache. Sign-ins are cookies and stay.
pub fn clear_cache(cdp: &mut dyn Cdp) -> Result<(), String> {
    cdp.call("Network.clearBrowserCache", json!({})).map(drop)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::*;
    use crate::site_browser::testing::{HeadlessBrowser, Reply, Server};

    struct Answers(Value);

    impl Cdp for Answers {
        fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn a_reply_without_cookies_is_an_error_not_a_signed_out_account() {
        let mut cdp = Answers(json!({}));
        assert!(has_cookie(&mut cdp, "https://x.com/", "auth_token").is_err());
    }

    #[test]
    fn the_cookie_is_matched_by_its_whole_name() {
        let mut cdp = Answers(json!({ "cookies": [{ "name": "auth_token_2", "value": "s" }] }));
        assert_eq!(
            has_cookie(&mut cdp, "https://x.com/", "auth_token"),
            Ok(false)
        );
    }

    #[test]
    fn a_sign_in_is_seen_in_a_real_browser_and_survives_the_cache_being_emptied() {
        let server = Server::start(|request| match request.path.as_str() {
            "/" => Reply::html("<p>signed out</p>"),
            "/signed-in" => Reply::html(
                "<script>document.cookie = 'auth_token=secret; path=/'</script><p>in</p>",
            ),
            _ => Reply::not_found(),
        });
        let browser = HeadlessBrowser::launch();
        let mut cdp = browser.page();
        let site = server.address("/");
        let go = |cdp: &mut dyn Cdp, path: &str| {
            cdp.call("Page.navigate", json!({ "url": server.address(path) }))
                .unwrap();
        };

        go(&mut cdp, "/");
        assert_eq!(has_cookie(&mut cdp, &site, "auth_token"), Ok(false));

        go(&mut cdp, "/signed-in");
        let started = Instant::now();
        while has_cookie(&mut cdp, &site, "auth_token") != Ok(true) {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "never signed in"
            );
            std::thread::sleep(Duration::from_millis(50));
        }

        clear_cache(&mut cdp).unwrap();
        assert_eq!(has_cookie(&mut cdp, &site, "auth_token"), Ok(true));
        assert_eq!(has_cookie(&mut cdp, &site, "other"), Ok(false));
    }
}
