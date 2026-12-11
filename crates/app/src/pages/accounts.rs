//! The accounts page: a row for each site a video can be posted to, with
//! whether the user is signed in there and a button to sign in or out.
//!
//! Signing in opens the site's own sign-in page in its site window; the
//! app never sees what is typed there, and the window closes itself once
//! the site's session is there. Signing out deletes the site's profile
//! folder, and with it everything the site kept on this PC.
//!
//! The rows come from the core's list of sites
//! (`recorder_core::site_browser::sites::ALL`), and all the work is
//! `crate::posting`'s.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, Subscription, Window, div};
use recorder_core::posting::accounts::Account;
use recorder_core::site_browser::sites;

use crate::posting::{Posting, posting};

/// The page's name in the sidebar.
pub const PAGE: &str = "Accounts";

// Element ids.
pub const SIGN_OUT_OF_ALL: &str = "accounts-sign-out-of-all";
/// Why the last sign-out or sign-in did not work.
pub const ERROR: &str = "accounts-error";

pub const HELP: &str = "You sign in on each site's own page, in a window of this app. The app \
                        never sees your password. Signing out deletes everything the site kept \
                        on this PC.";

/// The state of the site with this name: `Connected`, `Not connected`.
pub fn state_id(site: &str) -> ElementId {
    ElementId::Name(format!("account-state-{site}").into())
}

/// The Sign in or Sign out button of the site with this name.
pub fn button_id(site: &str) -> ElementId {
    ElementId::Name(format!("account-button-{site}").into())
}

pub struct AccountsPage {
    posting: Entity<Posting>,
    _posting_changed: Subscription,
}

impl AccountsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let posting = posting(cx);
        Self {
            _posting_changed: cx.observe(&posting, |_, _, cx| cx.notify()),
            posting,
        }
    }
}

impl Render for AccountsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let posting = self.posting.read(cx);
        let rows: Vec<_> = sites::ALL
            .iter()
            .copied()
            .map(|listed| {
                let account = posting.account(listed, cx);
                let free = posting.account_is_free(listed);
                (listed, account, free)
            })
            .collect();
        let error = posting.error().map(str::to_string);
        let any_signed_in = rows
            .iter()
            .any(|(_, account, _)| *account != Account::NotConnected);

        let rows = rows.into_iter().map(|(listed, account, free)| {
            let colour = match account {
                Account::Connected => cx.theme().success,
                Account::NeedsSignIn => cx.theme().warning,
                Account::NotConnected | Account::Checking => muted,
            };
            let posting = self.posting.clone();
            let button = Button::new(button_id(listed.name)).small();
            let button = if account.signs_out() {
                button.label("Sign out").on_click(move |_, _, cx| {
                    posting.update(cx, |posting, cx| posting.sign_out(listed, cx));
                })
            } else {
                button.primary().label("Sign in").on_click(move |_, _, cx| {
                    posting.update(cx, |posting, cx| posting.sign_in(listed, cx));
                })
            };
            h_flex()
                .gap_3()
                .p_3()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().w_24().font_medium().child(listed.label))
                .child(
                    Label::new(account.label())
                        .id(state_id(listed.name))
                        .flex_1()
                        .text_sm()
                        .text_color(colour),
                )
                .child(button.disabled(!free || account == Account::Checking))
        });

        let sign_out_of_all = {
            let posting = self.posting.clone();
            Button::new(SIGN_OUT_OF_ALL)
                .small()
                .label("Sign out of all accounts")
                .disabled(!any_signed_in)
                .on_click(move |_, _, cx| {
                    posting.update(cx, |posting, cx| posting.sign_out_of_all(cx));
                })
        };

        div().id("accounts").size_full().overflow_y_scroll().child(
            v_flex()
                .gap_4()
                .p_6()
                .child(div().text_sm().text_color(muted).child(HELP))
                .child(v_flex().gap_2().children(rows))
                .child(h_flex().child(sign_out_of_all))
                .children(error.map(|error| {
                    Label::new(error)
                        .id(ERROR)
                        .text_sm()
                        .text_color(cx.theme().danger)
                })),
        )
    }
}
