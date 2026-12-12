//! A page driven with DevTools protocol calls.
//!
//! WebView2 takes these calls directly (`CallDevToolsProtocolMethod`), so no
//! debug port is opened and nothing is injected for the site to find. The
//! tests send the same calls to a headless Chromium over a WebSocket.
//! `docs/apis/webview2.md` lists the methods relied on.
//!
//! Input goes through the browser's input pipeline, not through script:
//! the sites' editors ignore text set by script, and a click made by script
//! is not a trusted event.

use std::path::Path;

use serde_json::{Value, json};

use super::page::{Found, Look, Page, PageError};
use super::steps::Target;

/// The language every site is asked for, so that labels are predictable.
pub const LANGUAGE: &str = "en-US";

/// Something that takes DevTools protocol calls for one page.
pub trait Cdp {
    /// Calls `method` and returns its result object. The error text is
    /// logged, so it must not hold an address or a path.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
}

/// The page behind a [`Cdp`].
pub struct CdpPage<C> {
    cdp: C,
    prepared: bool,
}

impl<C: Cdp> CdpPage<C> {
    pub fn new(cdp: C) -> Self {
        Self {
            cdp,
            prepared: false,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, PageError> {
        self.cdp
            .call(method, params)
            .map_err(|error| PageError(format!("{method}: {error}")))
    }

    /// Runs a script and returns its value. `what` names it in errors, since
    /// the script itself may hold a caption.
    fn evaluate(&mut self, what: &str, expression: String) -> Result<Value, PageError> {
        let result = self.call(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )?;
        if result.get("exceptionDetails").is_some() {
            return Err(PageError(format!("{what}: the page's script failed")));
        }
        Ok(result["result"]["value"].clone())
    }

    /// Asks every later request and script for [`LANGUAGE`]. The window's
    /// own language is the user's, which would change every label.
    fn prepare(&mut self) -> Result<(), PageError> {
        if self.prepared {
            return Ok(());
        }
        let user_agent = self.evaluate("user agent", "navigator.userAgent".into())?;
        self.call(
            "Emulation.setUserAgentOverride",
            json!({ "userAgent": user_agent, "acceptLanguage": LANGUAGE }),
        )?;
        self.prepared = true;
        Ok(())
    }

    fn key(&mut self, kind: &str, key: Value) -> Result<(), PageError> {
        let mut params = key;
        params["type"] = json!(kind);
        self.call("Input.dispatchKeyEvent", params).map(drop)
    }
}

impl<C: Cdp> Page for CdpPage<C> {
    fn go_to(&mut self, address: &str) -> Result<(), PageError> {
        self.prepare()?;
        let result = self.call("Page.navigate", json!({ "url": address }))?;
        match result.get("errorText").and_then(Value::as_str) {
            Some(error) => Err(PageError(format!("Page.navigate: {error}"))),
            None => Ok(()),
        }
    }

    fn look(&mut self) -> Result<Look, PageError> {
        let value = self.evaluate("look", look_script())?;
        Ok(Look {
            address: value["address"].as_str().unwrap_or_default().to_string(),
            password_field: value["password"].as_bool().unwrap_or(false),
            captcha_height: value["captcha"].as_f64().unwrap_or(0.0),
        })
    }

    fn find(&mut self, target: &Target) -> Result<Option<Found>, PageError> {
        let value = self.evaluate("find", find_script(target))?;
        if value.is_null() {
            return Ok(None);
        }
        Ok(Some(Found {
            x: value["x"].as_f64().unwrap_or(0.0),
            y: value["y"].as_f64().unwrap_or(0.0),
            link: value["link"].as_str().map(str::to_string),
        }))
    }

    fn has_text(&mut self, text: &str) -> Result<bool, PageError> {
        let expression = format!(
            "(document.body ? document.body.innerText : '').toLowerCase().includes({})",
            literal(&text.to_lowercase())
        );
        Ok(self
            .evaluate("text", expression)?
            .as_bool()
            .unwrap_or(false))
    }

    fn attach(&mut self, input: &Target, file: &Path) -> Result<bool, PageError> {
        let Some(file) = file.to_str() else {
            return Err(PageError("the file's path is not text".into()));
        };
        let expression = format!("document.querySelector({})", literal(&input.css));
        // The element itself, not its value: the file is set on the object.
        let result = self.call("Runtime.evaluate", json!({ "expression": expression }))?;
        let Some(object) = result["result"]["objectId"].as_str().map(str::to_string) else {
            return Ok(false);
        };
        let attached = self.call(
            "DOM.setFileInputFiles",
            json!({ "files": [file], "objectId": object }),
        );
        let _ = self.call("Runtime.releaseObject", json!({ "objectId": object }));
        // The protocol's error may quote the path.
        attached
            .map(|_| true)
            .map_err(|_| PageError("DOM.setFileInputFiles: the page did not take the file".into()))
    }

    fn click(&mut self, x: f64, y: f64) -> Result<(), PageError> {
        let mouse = |kind: &str, buttons: u8| {
            json!({
                "type": kind, "x": x, "y": y,
                "button": if kind == "mouseMoved" { "none" } else { "left" },
                "buttons": buttons, "clickCount": if kind == "mouseMoved" { 0 } else { 1 },
            })
        };
        self.call("Input.dispatchMouseEvent", mouse("mouseMoved", 0))?;
        self.call("Input.dispatchMouseEvent", mouse("mousePressed", 1))?;
        self.call("Input.dispatchMouseEvent", mouse("mouseReleased", 0))?;
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), PageError> {
        // Select what the field holds, so the first key replaces it. Ctrl+A
        // does that on Windows; the editing command does it where Ctrl+A
        // means something else.
        let select_all = json!({
            "key": "a", "code": "KeyA", "windowsVirtualKeyCode": 65,
            "modifiers": CONTROL, "commands": ["selectAll"],
        });
        self.key("rawKeyDown", select_all.clone())?;
        self.key("keyUp", select_all)?;
        if text.is_empty() {
            let delete =
                json!({ "key": "Backspace", "code": "Backspace", "windowsVirtualKeyCode": 8 });
            self.key("rawKeyDown", delete.clone())?;
            return self.key("keyUp", delete);
        }
        for character in text.chars() {
            let key = match character {
                '\n' => {
                    json!({ "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": "\r" })
                }
                _ => json!({ "key": character.to_string(), "text": character.to_string() }),
            };
            self.key("keyDown", key.clone())?;
            self.key("keyUp", key)?;
        }
        Ok(())
    }

    fn leave_field(&mut self) -> Result<(), PageError> {
        // The browser itself sends the field its blur, as it does when a
        // user clicks elsewhere; there is no place on a site's page that
        // is safe to click for it.
        self.evaluate(
            "leave field",
            "(() => { if (document.activeElement) document.activeElement.blur(); })()".into(),
        )
        .map(drop)
    }
}

/// The Control key, in the protocol's modifier bits.
const CONTROL: u8 = 2;

/// A string as a JavaScript literal.
fn literal(text: &str) -> String {
    Value::String(text.to_string()).to_string()
}

/// True in script if element `e` can be seen.
const VISIBLE: &str = "const visible = (e) => { \
    const r = e.getBoundingClientRect(); \
    const s = getComputedStyle(e); \
    return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none'; };";

/// Frames whose address or title says captcha. The names are the reference's
/// starting point: reCAPTCHA, hCaptcha, Arkose (X) and the sites' own.
const CAPTCHA_FRAMES: &str = "iframe[src*=\"captcha\" i], iframe[title*=\"captcha\" i], \
    iframe[id*=\"captcha\" i], iframe[src*=\"arkoselabs\" i], iframe[src*=\"challenge\" i]";

fn look_script() -> String {
    format!(
        "(() => {{ {VISIBLE} \
            let captcha = 0; \
            for (const f of document.querySelectorAll({frames})) {{ \
                if (visible(f)) captcha = Math.max(captcha, f.getBoundingClientRect().height); }} \
            const password = [...document.querySelectorAll('input[type=password]')].some(visible); \
            return {{ address: location.href, password, captcha }}; }})()",
        frames = literal(CAPTCHA_FRAMES),
    )
}

fn find_script(target: &Target) -> String {
    let text = match &target.text {
        Some(text) => literal(&text.to_lowercase()),
        None => "null".to_string(),
    };
    format!(
        "(() => {{ {VISIBLE} \
            const text = {text}; \
            for (const e of document.querySelectorAll({css})) {{ \
                if (!visible(e)) continue; \
                if (text !== null && !(e.innerText || e.value || e.getAttribute('aria-label') || '').toLowerCase().includes(text)) continue; \
                e.scrollIntoView({{ block: 'center', inline: 'center' }}); \
                const r = e.getBoundingClientRect(); \
                const a = e.closest('a[href]'); \
                return {{ x: r.left + r.width / 2, y: r.top + r.height / 2, link: a ? a.href : null }}; }} \
            return null; }})()",
        css = literal(&target.css),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records the calls and answers each with an empty result.
    #[derive(Default)]
    struct Recorder {
        calls: Vec<(String, Value)>,
    }

    impl Cdp for &mut Recorder {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.push((method.to_string(), params));
            Ok(json!({ "result": { "value": "Agent/1.0" } }))
        }
    }

    #[test]
    fn a_click_is_a_real_mouse_press_and_release_at_the_point() {
        let mut recorder = Recorder::default();
        CdpPage::new(&mut recorder).click(12.0, 34.5).unwrap();

        let kinds: Vec<_> = recorder
            .calls
            .iter()
            .map(|(method, params)| (method.as_str(), params["type"].as_str().unwrap()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("Input.dispatchMouseEvent", "mouseMoved"),
                ("Input.dispatchMouseEvent", "mousePressed"),
                ("Input.dispatchMouseEvent", "mouseReleased"),
            ]
        );
        for (_, params) in &recorder.calls {
            assert_eq!(
                (params["x"].as_f64(), params["y"].as_f64()),
                (Some(12.0), Some(34.5))
            );
        }
    }

    #[test]
    fn text_is_typed_key_by_key_and_never_set_by_script() {
        let mut recorder = Recorder::default();
        CdpPage::new(&mut recorder).type_text("gg").unwrap();

        assert!(
            recorder
                .calls
                .iter()
                .all(|(method, _)| method == "Input.dispatchKeyEvent")
        );
        let typed: String = recorder
            .calls
            .iter()
            .filter(|(_, params)| params["type"] == "keyDown")
            .map(|(_, params)| params["text"].as_str().unwrap())
            .collect();
        assert_eq!(typed, "gg");
        assert_eq!(recorder.calls[0].1["commands"], json!(["selectAll"]));
    }

    #[test]
    fn leaving_a_field_takes_the_keyboard_from_it_without_a_key_or_a_click() {
        let mut recorder = Recorder::default();
        CdpPage::new(&mut recorder).leave_field().unwrap();

        assert_eq!(recorder.calls.len(), 1);
        let (method, params) = &recorder.calls[0];
        assert_eq!(method, "Runtime.evaluate");
        assert!(
            params["expression"]
                .as_str()
                .unwrap()
                .contains("document.activeElement.blur()")
        );
    }

    #[test]
    fn the_first_visit_asks_the_site_for_english() {
        let mut recorder = Recorder::default();
        let mut page = CdpPage::new(&mut recorder);
        page.go_to("https://site.example/").unwrap();
        page.go_to("https://site.example/next").unwrap();

        let methods: Vec<_> = recorder
            .calls
            .iter()
            .map(|(method, _)| method.as_str())
            .collect();
        assert_eq!(
            methods,
            [
                "Runtime.evaluate",
                "Emulation.setUserAgentOverride",
                "Page.navigate",
                "Page.navigate",
            ]
        );
        assert_eq!(
            recorder.calls[1].1,
            json!({ "userAgent": "Agent/1.0", "acceptLanguage": "en-US" })
        );
    }

    #[test]
    fn a_selector_or_text_cannot_break_out_of_the_script() {
        let target = Target::css("a[title=\"x\"]").with_text("it's \"done\"\n");
        let script = find_script(&target);
        assert!(script.contains(r#"querySelectorAll("a[title=\"x\"]")"#));
        assert!(script.contains(r#"const text = "it's \"done\"\n";"#));
    }
}
