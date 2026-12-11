//! How the driver reaches a site window from its own thread.
//!
//! The page and the window belong to the main thread, and the driver blocks,
//! so it runs elsewhere. [`remote`] gives the driver's side, a [`Remote`],
//! and the main thread's side, a channel of [`Request`]s. The app receives
//! them on the main thread and passes each to the view or the window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use recorder_core::site_browser::cdp::Cdp;
use recorder_core::site_browser::driver::{Host, Shown};
use serde_json::Value;

use crate::Placement;

/// How long a DevTools call may take before the driver gives up on it and
/// tries again on its next poll.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Something the driver asks of the main thread.
pub enum Request {
    /// Call a DevTools method with `params` as JSON, and send the result's
    /// JSON to `reply`.
    Call {
        method: String,
        params: String,
        reply: mpsc::Sender<Result<String, String>>,
    },
    Place(Placement),
}

/// The driver's hold on a site window. Dropping every copy closes the
/// channel, which is how the main thread learns the post is over.
#[derive(Clone)]
pub struct Remote {
    requests: Sender<Request>,
}

/// Makes the two ends: the driver's and the main thread's.
pub fn remote() -> (Remote, Receiver<Request>) {
    let (requests, received) = async_channel::unbounded();
    (Remote { requests }, received)
}

impl Remote {
    pub fn place(&self, placement: Placement) {
        let _ = self.requests.send_blocking(Request::Place(placement));
    }

    /// True once the site window is gone: nothing answers its requests any
    /// more. A post in it is then over, as closing the window says.
    pub fn is_closed(&self) -> bool {
        self.requests.is_closed()
    }
}

impl Cdp for Remote {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let (reply, result) = mpsc::channel();
        self.requests
            .send_blocking(Request::Call {
                method: method.to_string(),
                params: params.to_string(),
                reply,
            })
            .map_err(|_| "the site window is closed".to_string())?;
        let json = result
            .recv_timeout(CALL_TIMEOUT)
            .map_err(|_| "the page did not answer".to_string())??;
        serde_json::from_str(&json).map_err(|_| "the page's answer is not JSON".to_string())
    }
}

/// The driver's host for a post in a site window: the real clock, a cancel
/// switch, and the window's place.
pub struct PostHost {
    remote: Remote,
    cancelled: Arc<AtomicBool>,
    started: Instant,
    on_step: Box<dyn FnMut(&'static str) + Send>,
}

impl PostHost {
    /// `cancelled` is set by the app to stop the post. `on_step` hears the
    /// name of each step as it starts.
    pub fn new(
        remote: Remote,
        cancelled: Arc<AtomicBool>,
        on_step: impl FnMut(&'static str) + Send + 'static,
    ) -> Self {
        Self {
            remote,
            cancelled,
            started: Instant::now(),
            on_step: Box::new(on_step),
        }
    }
}

impl Host for PostHost {
    fn now(&mut self) -> Duration {
        self.started.elapsed()
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn cancelled(&mut self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn show(&mut self, _why: Shown) {
        self.remote.place(Placement::OnScreen);
    }

    fn keep_off_screen(&mut self) {
        self.remote.place(Placement::OffScreen);
    }

    fn step(&mut self, name: &'static str) {
        (self.on_step)(name);
    }
}

#[cfg(test)]
mod tests {
    use recorder_core::site_browser::Site;
    use recorder_core::site_browser::cdp::CdpPage;
    use recorder_core::site_browser::driver::{Outcome, run};
    use recorder_core::site_browser::steps::{Step, Target, Wait};
    use serde_json::json;

    use super::*;

    /// Stands in for the main thread: answers every call the way a page with
    /// one button would, and keeps what was asked.
    fn main_thread(requests: Receiver<Request>) -> std::thread::JoinHandle<Vec<String>> {
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            while let Ok(request) = requests.recv_blocking() {
                match request {
                    Request::Place(placement) => seen.push(format!("{placement:?}")),
                    Request::Call {
                        method,
                        params,
                        reply,
                    } => {
                        let params: Value = serde_json::from_str(&params).unwrap();
                        let expression = params["expression"].as_str().unwrap_or_default();
                        let value = if expression.contains("location.href") {
                            json!({ "address": "https://site.example/", "password": false, "captcha": 0 })
                        } else if expression.contains("querySelectorAll(\"#post\")") {
                            json!({ "x": 5, "y": 6, "link": null })
                        } else {
                            json!("Agent/1.0")
                        };
                        seen.push(method);
                        let _ = reply.send(Ok(json!({ "result": { "value": value } }).to_string()));
                    }
                }
            }
            seen
        })
    }

    #[test]
    fn the_driver_reaches_the_page_and_the_window_from_its_own_thread() {
        let (remote, requests) = remote();
        let main_thread = main_thread(requests);
        let steps = [
            Step::go_to("open", "https://site.example/"),
            Step::click("post", Target::css("#post")).shown(),
        ];
        let mut stepped = Vec::new();
        let (step_names, heard) = mpsc::channel();

        let outcome = {
            let mut page = CdpPage::new(remote.clone());
            let mut host = PostHost::new(remote, Arc::default(), move |name| {
                let _ = step_names.send(name);
            });
            run(
                &Site::new("site", "site.example"),
                &steps,
                &mut page,
                &mut host,
            )
        };
        stepped.extend(heard.try_iter());

        assert_eq!(outcome, Outcome::Posted { link: None });
        assert_eq!(stepped, ["open", "post"]);
        // Every copy of the remote is gone, so the main thread's loop ends.
        let seen = main_thread.join().unwrap();
        assert_eq!(
            seen,
            [
                // The driver looks at the page before every try.
                "Runtime.evaluate",
                "Runtime.evaluate",
                "Emulation.setUserAgentOverride",
                "Page.navigate",
                "Runtime.evaluate",
                "OnScreen",
                "Runtime.evaluate",
                "Input.dispatchMouseEvent",
                "Input.dispatchMouseEvent",
                "Input.dispatchMouseEvent",
                "OffScreen",
            ]
        );
    }

    #[test]
    fn a_call_to_a_closed_window_fails_instead_of_hanging() {
        let (mut remote, requests) = remote();
        drop(requests);
        assert!(remote.call("Page.navigate", json!({})).is_err());
    }

    #[test]
    fn a_call_the_page_drops_fails_instead_of_hanging() {
        let (mut remote, requests) = remote();
        std::thread::spawn(move || {
            // The reply sender is dropped unanswered, as when WebView2
            // refuses a call.
            while requests.recv_blocking().is_ok() {}
        });
        assert!(remote.call("Page.navigate", json!({})).is_err());
    }

    #[test]
    fn a_remote_knows_when_its_window_is_gone() {
        let (remote, requests) = remote();
        assert!(!remote.is_closed());
        drop(requests);
        assert!(remote.is_closed());
    }

    #[test]
    fn cancelling_reaches_the_driver() {
        let (remote, requests) = remote();
        let main_thread = main_thread(requests);
        let cancelled = Arc::new(AtomicBool::new(true));
        let steps = [Step::wait_for("upload", Target::css("#never")).within(Wait::Upload)];

        let outcome = {
            let mut page = CdpPage::new(remote.clone());
            let mut host = PostHost::new(remote, cancelled, |_| {});
            run(
                &Site::new("site", "site.example"),
                &steps,
                &mut page,
                &mut host,
            )
        };

        assert_eq!(outcome, Outcome::Cancelled);
        main_thread.join().unwrap();
    }
}
