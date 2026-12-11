//! The share panel's Temporary link tile.
//!
//! The tile says where the video goes and who can watch it. Choosing it
//! sets the cut to what Streamable takes from a guest and turns the main
//! button into "Upload and copy link"; there is no caption. The upload is
//! `crate::posting`'s (`posting::link`): it goes on when the panel
//! closes, and the line across the bottom of the panel follows it.
//!
//! A part that already has a link that still works is not uploaded
//! again: the panel says how long the link has left, and the main button
//! copies it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Selectable, Sizable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Context, div};
use recorder_core::posting::copy;
use recorder_core::share::Cut;
use recorder_core::share::link::{self, Link};
use recorder_core::site_browser::sites::Listed;
use recorder_core::site_browser::sites::streamable::STREAMABLE;

use super::ShareView;
use crate::posting::link::{Order, PanelOpen, Then};
use crate::posting::{self, posting};

/// The Temporary link tile.
pub const TILE: &str = "share-link";
/// What the tile says of itself: where the video goes, who can watch.
pub const TILE_SAYS: &str = "share-link-says";
/// Under the main button: the same in full, or that the part has a link.
pub const NOTE: &str = "share-link-note";
/// What became of the main button's press when it copied a link.
pub const STATE: &str = "share-link-state";

/// The tile's own line.
pub const SAYS: &str = "Temporary link: uploads to Streamable. Anyone with the link can watch.";

/// What the panel holds for the link of the video that is open.
#[derive(Default)]
pub(super) struct Held {
    /// The part looked up last, and how many links had been made then.
    looked: Option<(Cut, u64)>,
    /// The link that part has, if it still works.
    live: Option<Link>,
    /// What was said after a press, and of which part.
    said: Option<(Cut, String)>,
}

/// Whether `listed` is where a temporary link is made.
pub(super) fn is_link(listed: &Listed) -> bool {
    listed.name == STREAMABLE.name
}

/// Tells posting whether the panel is open: a link is copied by itself
/// only while it is.
pub(super) fn panel_is_open(open: bool, cx: &mut gpui_kit::App) {
    cx.set_global(PanelOpen(open));
}

impl ShareView {
    /// The link the part on the strip already has, while the tile is
    /// chosen. The index is asked only when the part or the links
    /// changed.
    pub(super) fn live_link(&mut self, cx: &mut Context<Self>) -> Option<Link> {
        if !self.site.chosen().is_some_and(is_link) {
            return None;
        }
        let open = self.open.as_ref()?;
        let posting = posting(cx);
        let part = crate::posting::link::part(open.cut, cx);
        let now = (part, posting.read(cx).links_made());
        if self.site.link.looked != Some(now) {
            self.site.link.looked = Some(now);
            self.site.link.live = posting.read(cx).live_link(&open.video, part, cx);
        }
        // It may have run out while the panel was open.
        self.site
            .link
            .live
            .clone()
            .filter(|live| live.left(std::time::SystemTime::now()).is_some())
    }

    /// The main button's words with the tile chosen.
    pub(super) fn link_label(live: Option<&Link>) -> &'static str {
        match live {
            Some(_) => link::COPY,
            None => link::UPLOAD,
        }
    }

    /// The main button was pressed with the tile chosen: the part's live
    /// link is copied, or the part is uploaded for one.
    pub(super) fn link_pressed(&mut self, cx: &mut Context<Self>) {
        let live = self.live_link(cx);
        let Some(open) = &self.open else {
            return;
        };
        if let Some(live) = live {
            let left = live.left(std::time::SystemTime::now()).unwrap_or_default();
            cx.write_to_clipboard(ClipboardItem::new_string(live.address));
            let said = format!("Link copied. It works for {} more.", link::left_text(left));
            self.site.link.said = Some((open.cut, said));
            cx.notify();
            return;
        }
        let Some(source) = open.source else {
            return;
        };
        let limits = posting::limits(&STREAMABLE, cx);
        let order = Order {
            video: open.video.clone(),
            source,
            plan: copy::plan(&source, self.site.plays_everywhere(), open.cut, &limits),
            then: Then::Copy,
        };
        self.site.link.said = None;
        posting(cx).update(cx, |posting, cx| posting.start_link(order, cx));
        cx.notify();
    }

    /// The tile, which sits after the sites' tiles.
    pub(super) fn link_tile(&self, cx: &Context<Self>) -> AnyElement {
        let is_chosen = self.site.chosen().is_some_and(is_link);
        div()
            .id(TILE)
            .role(gpui_kit::Role::RadioButton)
            .aria_label(link::TILE)
            .aria_selected(is_chosen)
            .test_support()
            .child(
                Button::new("share-link-button")
                    .small()
                    .label(link::TILE)
                    .selected(is_chosen)
                    .on_click(cx.listener(|this, _, _, cx| this.choose_site(&STREAMABLE, cx))),
            )
            .into_any_element()
    }

    /// What the tile says of itself, under the tiles: where the video
    /// goes and who can watch it.
    pub(super) fn link_says(&self, cx: &Context<Self>) -> AnyElement {
        Label::new(SAYS)
            .id(TILE_SAYS)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .into_any_element()
    }

    /// Under the main button with the tile chosen: what an upload means,
    /// or that the part already has a link, and what a press copied.
    pub(super) fn link_note(&self, live: Option<&Link>, cx: &Context<Self>) -> AnyElement {
        let note = match live.and_then(|live| live.left(std::time::SystemTime::now())) {
            Some(left) => link::offer_text(left),
            None => link::NOTE.to_string(),
        };
        let cut = self.open.as_ref().map(|open| open.cut);
        let said = self
            .site
            .link
            .said
            .as_ref()
            .filter(|(of, _)| Some(*of) == cut)
            .map(|(_, said)| {
                Label::new(said.clone())
                    .id(STATE)
                    .text_sm()
                    .text_color(cx.theme().success)
            });
        v_flex()
            .gap_1()
            .child(
                Label::new(note)
                    .id(NOTE)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
            .children(said)
            .into_any_element()
    }
}
