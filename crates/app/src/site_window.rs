//! Site windows: a window per site, apart from the main window, holding the
//! site's own page (`recorder-site-window`).
//!
//! A site window opens without taking focus, on screen or kept off it, and
//! there is at most one per site. Each site's sign-in lives in its own
//! profile folder under the app's data folder, so it survives restarts.
//!
//! [`open`] returns a [`Remote`]: the hold a driver on another thread has on
//! the page and on the window's place. The window does not close when the
//! remote is dropped: after a post it may be left up for the user.

use std::collections::HashMap;
use std::path::PathBuf;

use async_channel::{Receiver, Sender};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AsyncApp, Bounds, Context, Global, TitlebarOptions, WeakEntity, Window, WindowBounds,
    WindowOptions, px, size,
};
use recorder_core::site_browser::Site;
use recorder_site_window::{Placement, Remote, Request, SiteView, place, remote};

use crate::window::TITLE;

/// Shown in place of the page when it could not be opened.
pub const NO_PAGE: &str = "This page could not be opened here.";

/// Starts a site window on an address, for trying a page by hand:
/// `pnpm app:dev -- --site-window https://example.com`.
pub const SITE_WINDOW_FLAG: &str = "--site-window";

struct SiteWindows {
    data_folder: PathBuf,
    /// By site name. A window that was closed leaves a closed channel.
    open: HashMap<String, Sender<Job>>,
}

impl Global for SiteWindows {}

/// Something to do in a site window, in order.
enum Job {
    Load(String),
    Place(Placement),
    /// Answer a driver's requests until it lets go.
    Serve(Receiver<Request>),
    /// Close the window: the sign-in is done, or the site is signed out of.
    Close,
}

/// Sets where the sites' profile folders go. Call once, before [`open`].
pub fn init(data_folder: PathBuf, cx: &mut App) {
    cx.set_global(SiteWindows {
        data_folder,
        open: HashMap::new(),
    });
}

/// Opens `site`'s window, or reuses the one it has, and puts it at
/// `placement` without giving it focus. If `address` is given the page goes
/// there.
pub fn open(site: &Site, address: Option<&str>, placement: Placement, cx: &mut App) -> Remote {
    let (remote, requests) = remote();
    let existing = cx.global::<SiteWindows>().open.get(&site.name);
    let jobs = match existing.filter(|jobs| !jobs.is_closed()) {
        Some(jobs) => jobs.clone(),
        None => {
            let (jobs, todo) = async_channel::unbounded();
            let windows = cx.global_mut::<SiteWindows>();
            windows.open.insert(site.name.clone(), jobs.clone());
            let profile_folder = site.profile_folder(&windows.data_folder);
            let name = site.name.clone();
            cx.spawn(async move |cx| run_window(name, profile_folder, todo, cx).await)
                .detach();
            jobs
        }
    };
    let address = address.map(|address| Job::Load(address.to_string()));
    for job in address
        .into_iter()
        .chain([Job::Place(placement), Job::Serve(requests)])
    {
        // Only fails for a window that is closing, whose driver then sees
        // its calls fail.
        let _ = jobs.try_send(job);
    }
    remote
}

/// Closes `site`'s window if it has one. Its profile folder is let go of a
/// moment later, when the browser's own processes have ended.
pub fn close(site: &Site, cx: &mut App) {
    if !cx.has_global::<SiteWindows>() {
        return;
    }
    if let Some(jobs) = cx.global_mut::<SiteWindows>().open.remove(&site.name) {
        let _ = jobs.try_send(Job::Close);
    }
}

/// The folder `site`'s sign-in and cache are kept in. `None` on a PC with
/// no data folder, where no site window can open.
pub fn profile_folder(site: &Site, cx: &App) -> Option<PathBuf> {
    let windows = cx.try_global::<SiteWindows>()?;
    Some(site.profile_folder(&windows.data_folder))
}

/// Opens the window and does its jobs for as long as it is open.
async fn run_window(name: String, profile_folder: PathBuf, todo: Receiver<Job>, cx: &mut AsyncApp) {
    let options = cx.update(|cx| WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1100.), px(800.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            ..TitlebarOptions::default()
        }),
        // Opened unseen and unfocused; the first job gives it its place.
        show: false,
        focus: false,
        ..WindowOptions::default()
    });
    let closes = todo.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|_| SitePage::new(&profile_folder, closes, window))
        })
    });
    let (window, page) = match opening.await {
        Ok((window, page)) => (window, page.downgrade()),
        Err(error) => {
            log::error!("{name}: could not open the site window: {error}");
            return;
        }
    };
    while let Ok(job) = todo.recv().await {
        let done = cx.update(|cx| {
            window.update(cx, |_, window, cx| match job {
                Job::Load(address) => {
                    let _ = page.update(cx, |page, _| page.load(&address));
                }
                Job::Place(placement) => show_at(placement, window),
                Job::Serve(requests) => {
                    // The page closes the channel when its window goes,
                    // which is how the driver learns of it.
                    let _ = page.update(cx, |page, _| page.served.push(requests.clone()));
                    let page = page.clone();
                    window
                        .spawn(cx, async move |cx| serve(requests, page, cx).await)
                        .detach();
                }
                Job::Close => window.remove_window(),
            })
        });
        if done.is_err() {
            break;
        }
    }
}

/// Passes a driver's requests to the page and the window until the driver
/// lets go or the window closes.
async fn serve(
    requests: Receiver<Request>,
    page: WeakEntity<SitePage>,
    cx: &mut gpui_kit::AsyncWindowContext,
) {
    while let Ok(request) = requests.recv().await {
        let passed = cx.update(|window, cx| match request {
            Request::Place(placement) => show_at(placement, window),
            Request::Call {
                method,
                params,
                reply,
            } => {
                let _ = page.update(cx, |page, _| page.call(&method, &params, reply));
            }
        });
        if passed.is_err() {
            break;
        }
    }
}

fn show_at(placement: Placement, window: &mut Window) {
    // Only Windows can place a window without giving it focus. Elsewhere a
    // window kept off screen stays unseen, and a shown one comes forward.
    if !place(window, placement) && placement == Placement::OnScreen {
        window.activate_window();
    }
}

/// What a site window holds: the site's page, or a line saying it could not
/// be opened.
struct SitePage {
    view: Option<SiteView>,
    /// The window's jobs, closed with the window so that [`open`] knows to
    /// open a new one.
    jobs: Receiver<Job>,
    /// The drivers' requests, closed with the window so that each driver
    /// knows its window is gone.
    served: Vec<Receiver<Request>>,
}

impl Drop for SitePage {
    fn drop(&mut self) {
        self.jobs.close();
        for requests in &self.served {
            requests.close();
        }
    }
}

impl SitePage {
    fn new(profile_folder: &std::path::Path, jobs: Receiver<Job>, window: &mut Window) -> Self {
        let view = SiteView::open(window, profile_folder, viewport(window))
            .inspect_err(|error| log::error!("could not open a site's page: {error}"))
            .ok();
        Self {
            view,
            jobs,
            served: Vec::new(),
        }
    }

    fn load(&self, address: &str) {
        if let Some(view) = &self.view {
            view.load(address);
        }
    }

    /// Without a page the reply is dropped, and the driver's call fails.
    fn call(
        &self,
        method: &str,
        params: &str,
        reply: std::sync::mpsc::Sender<Result<String, String>>,
    ) {
        if let Some(view) = &self.view {
            let done = Box::new(move |result| {
                let _ = reply.send(result);
            });
            view.call_devtools(method, params, done);
        }
    }
}

fn viewport(window: &Window) -> (f64, f64) {
    let size = window.viewport_size();
    (size.width.into(), size.height.into())
}

impl Render for SitePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .bg(cx.theme().background);
        match &self.view {
            // The page is a child window drawn over this one; it only has
            // to follow the window's size.
            Some(view) => {
                let (width, height) = viewport(window);
                view.resize(width, height);
                frame
            }
            None => frame.child(Label::new(NO_PAGE).id(NO_PAGE_ID)),
        }
    }
}

pub const NO_PAGE_ID: &str = "site-window-no-page";

/// The site and address asked for with [`SITE_WINDOW_FLAG`], if any. The
/// site is named after the address's host, so each host tried gets a
/// profile of its own.
pub fn asked_for<I: IntoIterator<Item = S>, S: AsRef<str>>(args: I) -> Option<(Site, String)> {
    let mut args = args.into_iter();
    args.by_ref().find(|arg| arg.as_ref() == SITE_WINDOW_FLAG)?;
    let address = args.next()?.as_ref().to_string();
    let host = address
        .split_once("://")?
        .1
        .split(['/', '?', '#'])
        .next()
        .filter(|host| !host.is_empty())?
        .to_string();
    let name: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Some((Site::new(&format!("try-{name}"), &host), address))
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;

    fn start(cx: &mut TestAppContext) -> tempfile::TempDir {
        let data = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(data.path().to_path_buf(), cx);
        });
        data
    }

    fn open_site(name: &str, placement: Placement, cx: &mut TestAppContext) -> Remote {
        let site = Site::new(name, &format!("{name}.example"));
        let remote = cx.update(|cx| open(&site, Some("https://site.example/"), placement, cx));
        cx.run_until_parked();
        remote
    }

    #[gpui_kit::test]
    fn a_site_opens_in_a_window_of_its_own(cx: &mut TestAppContext) {
        let _data = start(cx);
        // The main window, as the app has it.
        cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| gpui_kit::Empty)
            })
            .detach();
        });
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);

        open_site("x", Placement::OffScreen, cx);

        assert_eq!(cx.windows().len(), 2);
    }

    #[gpui_kit::test]
    fn each_site_gets_a_data_folder_of_its_own(cx: &mut TestAppContext) {
        let data = start(cx);

        open_site("x", Placement::OffScreen, cx);
        open_site("tiktok", Placement::OffScreen, cx);

        assert_eq!(cx.windows().len(), 2);
        assert!(data.path().join("sites").join("x").is_dir());
        assert!(data.path().join("sites").join("tiktok").is_dir());
    }

    #[gpui_kit::test]
    fn opening_a_site_again_reuses_its_window(cx: &mut TestAppContext) {
        let _data = start(cx);
        let site = Site::new("x", "x.com");

        // Twice before the window has opened, and once after.
        cx.update(|cx| {
            open(&site, None, Placement::OffScreen, cx);
            open(&site, None, Placement::OffScreen, cx);
        });
        cx.run_until_parked();
        open_site("x", Placement::OnScreen, cx);

        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn a_closed_site_window_opens_again_when_asked(cx: &mut TestAppContext) {
        let _data = start(cx);
        open_site("x", Placement::OnScreen, cx);
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());

        open_site("x", Placement::OnScreen, cx);

        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn a_site_window_is_closed_from_code_and_its_driver_hears_of_it(cx: &mut TestAppContext) {
        let data = start(cx);
        let remote = open_site("x", Placement::OnScreen, cx);
        let site = Site::new("x", "x.example");
        assert!(!remote.is_closed());

        cx.update(|cx| close(&site, cx));
        cx.run_until_parked();

        assert!(cx.windows().is_empty());
        assert!(remote.is_closed());
        assert_eq!(
            cx.update(|cx| profile_folder(&site, cx)),
            Some(data.path().join("sites").join("x"))
        );
        // Asked for again, it opens anew.
        open_site("x", Placement::OnScreen, cx);
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui_kit::test]
    fn a_page_that_cannot_open_says_so(cx: &mut TestAppContext) {
        let _data = start(cx);

        // The test platform has no real window to put a webview in.
        open_site("x", Placement::OnScreen, cx);

        let window = cx.windows()[0];
        let shown = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find(NO_PAGE_ID).value().map(str::to_string)
            })
            .unwrap();
        assert_eq!(shown.as_deref(), Some(NO_PAGE));
    }

    #[test]
    fn the_flag_names_a_page_to_try() {
        let (site, address) = asked_for(["app", SITE_WINDOW_FLAG, "https://x.com/home"]).unwrap();
        assert_eq!(address, "https://x.com/home");
        assert_eq!(site, Site::new("try-x-com", "x.com"));

        assert!(asked_for(["app"]).is_none());
        assert!(asked_for(["app", SITE_WINDOW_FLAG]).is_none());
        assert!(asked_for(["app", SITE_WINDOW_FLAG, "x.com"]).is_none());
    }
}
