//! A site's page as posting holds it, and where such a page comes from.
//!
//! [`Browser`] is the one seam between posting and the site windows. The
//! real one opens a site window (`site_window`) and drives its page through
//! DevTools. A test puts a page of its own behind it, so that no test ever
//! opens a webview or reaches a site.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{App, Global};
use recorder_core::site_browser::Site;
use recorder_core::site_browser::cdp::CdpPage;
use recorder_core::site_browser::page::Page;
use recorder_core::site_browser::session;
use recorder_site_window::{Placement, Remote};

use crate::site_window;

/// The hold on one site's window and page. [`place`](Hold::place) and
/// [`closed`](Hold::closed) may be called on the main thread. Everything
/// else asks the page and waits for its answer, which the main thread
/// gives: call those from another thread only.
pub trait Hold: Send + Sync {
    /// The page, for a driver on its own thread.
    fn page(&self) -> Box<dyn Page + Send>;
    /// Moves the window, without giving it focus.
    fn place(&self, placement: Placement);
    /// True once the window is gone.
    fn closed(&self) -> bool;
    /// Whether the site's profile holds a cookie called `name` for
    /// `address`. Never its value.
    fn has_cookie(&self, address: &str, name: &str) -> Result<bool, String>;
    /// Empties the profile's cache, keeping its sign-in.
    fn clear_cache(&self) -> Result<(), String>;
}

impl Hold for Remote {
    fn page(&self) -> Box<dyn Page + Send> {
        Box::new(CdpPage::new(self.clone()))
    }

    fn place(&self, placement: Placement) {
        Remote::place(self, placement);
    }

    fn closed(&self) -> bool {
        self.is_closed()
    }

    fn has_cookie(&self, address: &str, name: &str) -> Result<bool, String> {
        session::has_cookie(&mut self.clone(), address, name)
    }

    fn clear_cache(&self) -> Result<(), String> {
        session::clear_cache(&mut self.clone())
    }
}

/// Where sites' pages come from.
pub trait Browser {
    /// Opens `site`'s window, or reuses the one it has, at `placement`. If
    /// `address` is given the page goes there.
    fn open(
        &self,
        site: &Site,
        address: Option<&str>,
        placement: Placement,
        cx: &mut App,
    ) -> Arc<dyn Hold>;

    /// Closes `site`'s window, if it has one.
    fn close(&self, site: &Site, cx: &mut App);

    /// The folder that holds `site`'s sign-in and cache, if there can be
    /// one.
    fn profile_folder(&self, site: &Site, cx: &App) -> Option<PathBuf>;
}

/// The site windows of the app.
struct SiteWindows;

impl Browser for SiteWindows {
    fn open(
        &self,
        site: &Site,
        address: Option<&str>,
        placement: Placement,
        cx: &mut App,
    ) -> Arc<dyn Hold> {
        Arc::new(site_window::open(site, address, placement, cx))
    }

    fn close(&self, site: &Site, cx: &mut App) {
        site_window::close(site, cx);
    }

    fn profile_folder(&self, site: &Site, cx: &App) -> Option<PathBuf> {
        site_window::profile_folder(site, cx)
    }
}

/// The browser posting uses, when it is not the app's site windows: a
/// test's own.
#[derive(Clone)]
pub struct InUse(pub Rc<dyn Browser>);

impl Global for InUse {}

pub fn in_use(cx: &App) -> Rc<dyn Browser> {
    match cx.try_global::<InUse>() {
        Some(in_use) => in_use.0.clone(),
        None => Rc::new(SiteWindows),
    }
}
