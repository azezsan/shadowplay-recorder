//! The temporary link: a part of a video uploaded to Streamable as a
//! guest, and its link copied for pasting where the file is too big.
//!
//! The upload is a post like any other: the copy is made by the share
//! panel's job, Streamable's step list is run by the core's driver in a
//! site window, and the status line follows it. What differs is here:
//!
//! - there is no account, no caption and nothing remembered of a sign-in;
//! - the upload ends well only with a link that is a video's address on
//!   Streamable (`recorder_core::share::link::address`);
//! - the link is remembered with its expiry in the library's index, by
//!   video and part, and [`Posting::live_link`] gives it back while it
//!   works;
//! - the link goes on the clipboard when the upload finishes with the
//!   share panel open. With the panel closed it is not copied, and the
//!   status line offers to.
//!
//! The link is never logged.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui_kit::{App, ClipboardItem, Context, Global};
use recorder_core::posting::stage::{NotPosted, Stage};
use recorder_core::share::link::{self, Link};
use recorder_core::share::{Cut, Plan, Source};
use recorder_core::site_browser::sites::streamable::STREAMABLE;

use super::{Post, Posting};

/// Whether the share panel is open, as the panel last said.
#[derive(Clone, Copy, Default)]
pub struct PanelOpen(pub bool);

impl Global for PanelOpen {}

/// What becomes of the link once it is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    /// It goes on the clipboard, if the share panel is still open.
    Copy,
    /// Whoever asked shows it: the card that sends to a phone.
    Show,
}

/// What is asked for: a link to one part of one video.
pub struct Order {
    pub video: PathBuf,
    pub source: Source,
    /// From `recorder_core::posting::copy::plan`, with Streamable's
    /// limits.
    pub plan: Plan,
    pub then: Then,
}

/// The part of `cut` a link is made of: no longer than a guest may
/// upload, ending where the cut does. A link is kept and looked up by
/// this part.
pub fn part(cut: Cut, cx: &mut App) -> Cut {
    cut.last(super::limits(&STREAMABLE, cx).longest)
}

/// What a post holds when it is an upload for a link.
pub(super) struct Upload {
    video: PathBuf,
    cut: Cut,
    then: Then,
    /// The finished link is on the clipboard.
    copied: bool,
}

impl Upload {
    pub(super) fn text(&self, stage: &Stage, held_back: bool) -> String {
        link::text(stage, self.copied, held_back)
    }
}

/// The stage of an upload for a link: it is over well only when what the
/// page showed is a video's address on Streamable.
pub(super) fn checked(stage: Stage) -> Stage {
    match stage {
        Stage::Posted { link } => match link.as_deref().and_then(link::address) {
            Some(address) => Stage::Posted {
                link: Some(address),
            },
            None => Stage::NotPosted(NotPosted::NotConfirmed),
        },
        other => other,
    }
}

impl Posting {
    /// Starts the upload for a link. Does nothing while a post is running.
    pub fn start_link(&mut self, order: Order, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Order {
            video,
            source,
            plan,
            then,
        } = order;
        let upload = Upload {
            video: video.clone(),
            cut: plan.cut,
            then,
            copied: false,
        };
        self.begin(
            &STREAMABLE,
            video,
            source,
            plan,
            String::new(),
            None,
            Some(upload),
            cx,
        );
    }

    /// The link `cut` of `video` has, while it works and the video is
    /// the file it was made from.
    pub fn live_link(&self, video: &Path, cut: Cut, cx: &App) -> Option<Link> {
        let files = crate::app::library_files(cx)?;
        files.index(|index| index.link(video, cut, SystemTime::now()))
    }

    /// Counts the links made in this run. Whoever shows a part's live
    /// link looks again when it changes.
    pub fn links_made(&self) -> u64 {
        self.links_made
    }

    /// How far the upload for a link to `cut` of `video` is, if the post
    /// there is, running or over, is that upload.
    pub fn link_stage(&self, video: &Path, cut: Cut) -> Option<&Stage> {
        let post = self.posts.first()?;
        let upload = post.link.as_ref()?;
        (upload.video == video && upload.cut == cut).then_some(&post.stage)
    }

    /// The upload ended with `address`: it is remembered until it
    /// expires and, if that was asked for and the share panel is open,
    /// copied.
    pub(super) fn link_made(&mut self, post: &mut Post, address: String, cx: &mut Context<Self>) {
        let Some(upload) = &mut post.link else {
            return;
        };
        let now = SystemTime::now();
        let made = Link::made(address, now);
        if let Some(files) = crate::app::library_files(cx) {
            files.index(|index| index.keep_link(&upload.video, upload.cut, &made, now));
        }
        self.links_made += 1;
        let panel_open = cx.try_global::<PanelOpen>().is_some_and(|open| open.0);
        if upload.then == Then::Copy && panel_open {
            cx.write_to_clipboard(ClipboardItem::new_string(made.address));
            upload.copied = true;
        }
    }

    /// The finished link was put on the clipboard by hand.
    pub(super) fn link_was_copied(&mut self, cx: &mut Context<Self>) {
        if let Some(upload) = self.posts.first_mut().and_then(|post| post.link.as_mut()) {
            upload.copied = true;
            cx.notify();
        }
    }
}
