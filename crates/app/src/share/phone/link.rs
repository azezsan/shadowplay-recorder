//! The card's way out when the phone's page did not open (#58): a
//! temporary link to the video, shown as a QR code.
//!
//! It is offered for one video only, while the code waits for a phone,
//! after it expired, and when sending could not start. Taking it stops
//! the listener: the video is uploaded to Streamable as any temporary
//! link is (`crate::posting::link`), and the card shows the link's code
//! when the upload is done. A part that already has a live link shows
//! it at once. The link is not put on the clipboard; the status line
//! offers that.
//!
//! Closing the card does not stop the upload: the status line follows
//! it, as it does when the share panel closes.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, RenderImage};
use recorder_core::posting::copy;
use recorder_core::posting::stage::Stage as PostStage;
use recorder_core::share::link as rules;
use recorder_core::share::phone::{self, State};
use recorder_core::share::{Cut, Source};
use recorder_core::site_browser::sites::streamable::STREAMABLE;

use super::{Card, PhoneView, Stage, qr_picture};
use crate::posting::link::{Order, Then, part};
use crate::posting::{self, posting};

/// The button that makes a link instead.
pub const OFFER: &str = "phone-link";
/// The link's QR code.
pub const LINK_QR: &str = "phone-link-qr";
/// The link, to type by hand.
pub const LINK_ADDRESS: &str = "phone-link-address";

/// Said under the link's code.
pub const SCAN: &str = "Scan the code to open the video on your phone. The link works for 2 \
                        days, for anyone who has it.";
/// Said when another share has the uploader.
pub const BUSY: &str = "Another share is running. Try again when it is done.";

/// How far the link is.
pub(super) enum Shown {
    Uploading,
    Ready {
        address: String,
        qr: Option<Arc<RenderImage>>,
    },
    Failed(String),
}

fn ready(address: String) -> Shown {
    Shown::Ready {
        qr: phone::qr(&address).map(|code| qr_picture(&code)),
        address,
    }
}

impl PhoneView {
    /// Whether the card offers a link: one video, whose page has not
    /// opened on a phone.
    pub(super) fn offers_link(card: &Card) -> bool {
        let one_video = matches!(card.asked.as_slice(), [one] if phone::is_video(&one.file));
        let not_opened = match &card.stage {
            Stage::Serving { state, .. } => matches!(state, State::Code | State::Expired),
            Stage::Failed(_) => true,
            Stage::Preparing { .. } | Stage::Link { .. } => false,
        };
        one_video && not_opened
    }

    /// The offer was taken: the listener stops, and the video's part
    /// gets a link, the one it has or a new one.
    pub(super) fn link_instead(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.card.as_ref().filter(|card| Self::offers_link(card)) else {
            return;
        };
        let asked = card.asked.clone();
        let sending = asked[0].clone();
        self.shut(cx);
        self.begun += 1;
        let (cut, shown) = match crate::share::read_source(&sending.file) {
            Ok(source) => {
                let cut = part(sending.cut.unwrap_or(Cut::whole(source.length)), cx);
                (cut, self.link_to(sending.file.clone(), source, cut, cx))
            }
            Err(why) => (Cut::whole(Default::default()), Shown::Failed(why)),
        };
        self.card = Some(Card {
            asked,
            stage: Stage::Link {
                video: sending.file,
                cut,
                shown,
            },
        });
        self.wants_focus = true;
        cx.notify();
    }

    fn link_to(&self, video: PathBuf, source: Source, cut: Cut, cx: &mut Context<Self>) -> Shown {
        let posting = posting(cx);
        if let Some(live) = posting.read(cx).live_link(&video, cut, cx) {
            return ready(live.address);
        }
        if posting.read(cx).busy() {
            return Shown::Failed(BUSY.into());
        }
        let limits = posting::limits(&STREAMABLE, cx);
        let plays_everywhere = crate::share::site::plays_everywhere(&video);
        let order = Order {
            plan: copy::plan(&source, plays_everywhere, cut, &limits),
            video,
            source,
            then: Then::Show,
        };
        posting.update(cx, |posting, cx| posting.start_link(order, cx));
        Shown::Uploading
    }

    /// Posting changed: the upload the card waits for may be over.
    pub(super) fn look_at_the_link(&mut self, cx: &mut Context<Self>) {
        let Some(Card {
            stage: Stage::Link { video, cut, shown },
            ..
        }) = &mut self.card
        else {
            return;
        };
        if !matches!(shown, Shown::Uploading) {
            return;
        }
        let posting = posting(cx);
        *shown = match posting.read(cx).link_stage(video, *cut) {
            Some(PostStage::Posted { link: Some(link) }) => ready(link.clone()),
            Some(stage) if stage.over() => Shown::Failed(rules::text(stage, false, false)),
            Some(_) => Shown::Uploading,
            // The upload was taken off the status line, or replaced.
            None => match posting.read(cx).live_link(video, *cut, cx) {
                Some(live) => ready(live.address),
                None => Shown::Failed("No link was made.".into()),
            },
        };
        cx.notify();
    }

    /// What the card says of the link, and in which colour.
    pub(super) fn link_said(
        video: &std::path::Path,
        cut: Cut,
        shown: &Shown,
        cx: &mut Context<Self>,
    ) -> (String, gpui_kit::Hsla) {
        match shown {
            Shown::Uploading => {
                let posting = posting(cx);
                let posting = posting.read(cx);
                let line = posting
                    .link_stage(video, cut)
                    .and_then(|_| posting.line(cx))
                    .map(|line| line.text);
                (
                    line.unwrap_or_else(|| "Uploading to Streamable".into()),
                    cx.theme().foreground,
                )
            }
            Shown::Ready { .. } => (SCAN.into(), cx.theme().foreground),
            Shown::Failed(why) => (why.clone(), cx.theme().danger),
        }
    }

    /// The button that makes a link instead, with what that means.
    pub(super) fn link_offer(&self, card: &Card, cx: &Context<Self>) -> Option<AnyElement> {
        Self::offers_link(card).then(|| {
            v_flex()
                .gap_1()
                .child(
                    Button::new(OFFER)
                        .label(rules::FOR_PHONE)
                        .on_click(cx.listener(|this, _, _, cx| this.link_instead(cx))),
                )
                .child(
                    Label::new(rules::NOTE)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                )
                .test_support()
                .into_any_element()
        })
    }
}
