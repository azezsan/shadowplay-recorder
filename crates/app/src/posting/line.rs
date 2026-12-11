//! The status line: one line that follows the post there is, with what
//! can be done about it. A post everywhere (#57) has one line over a row
//! for each site, each row with the one action that fits it. The main window draws one under its pages, and
//! the share panel draws one of its own, so a post is followed whether
//! the panel is open or not.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, ElementId, Entity, MouseButton, MouseDownEvent, Subscription, Window, div,
};
use recorder_core::posting::stage::{NotPosted, Stage};

use super::{Posting, Rows, posting};
use crate::share::drag::{Press, follow_mouse};

/// The prefix of the element ids of the main window's line.
pub const MAIN: &str = "post";
/// The prefix of the ids of the line in the share panel.
pub const IN_PANEL: &str = "share-post";

// What a line shows, after its prefix.
pub const TEXT: &str = "text";
pub const CANCEL: &str = "cancel";
/// Brings the site's window up when it is kept away for a game.
pub const SHOW: &str = "show";
/// Shows the file being posted in its folder, to drag in.
pub const SHOW_FILE: &str = "file";
/// The handle that drags the file being posted out of the app.
pub const DRAG: &str = "drag";
pub const IN_MY_BROWSER: &str = "browser";
pub const OPEN: &str = "open";
pub const COPY_LINK: &str = "copy-link";
/// Takes a post that is over off the line.
pub const CLOSE: &str = "close";

// #57: what a site's row of a post everywhere shows.
/// How far the site is, in a word or two.
pub const ROW_STATE: &str = "state";
/// What the user is needed for, or why the video was not posted.
pub const ROW_DETAIL: &str = "detail";
/// The one thing to do about the row: Open, Show, Finish or Try again.
pub const ROW_ACTION: &str = "action";

/// The element id of `part` of the row of the site called `name`, in the
/// line with this prefix.
pub fn row_id(prefix: &str, name: &str, part: &str) -> ElementId {
    ElementId::Name(format!("{prefix}-row-{name}-{part}").into())
}

/// The element id of `part` of the line with this prefix.
pub fn id(prefix: &str, part: &str) -> ElementId {
    ElementId::Name(format!("{prefix}-{part}").into())
}

pub struct PostLine {
    prefix: &'static str,
    posting: Entity<Posting>,
    _posting_changed: Subscription,
    /// The press on the handle that drags the file out of the app.
    drag_out: Press<()>,
}

impl PostLine {
    pub fn new(prefix: &'static str, cx: &mut Context<Self>) -> Self {
        let posting = posting(cx);
        Self {
            prefix,
            _posting_changed: cx.observe(&posting, |_, _, cx| cx.notify()),
            posting,
            drag_out: Press::default(),
        }
    }

    /// The handle of a post handed over: dragging it drags the file being
    /// posted out of the app, to drop on the site's window.
    fn drag_handle(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .id(id(self.prefix, DRAG))
            .test_support()
            .relative()
            .gap_1()
            .px_2()
            .py_1()
            .items_center()
            .rounded_md()
            .border_1()
            .border_dashed()
            .border_color(cx.theme().border)
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.drag_out.down((), event.position);
                }),
            )
            .child(Icon::new(IconName::GripVertical).small())
            .child(Label::new("Drag the video").text_sm())
            .child(follow_mouse(
                cx.entity(),
                |this, event, cx| {
                    if this.drag_out.moved(event).is_some() {
                        this.posting.update(cx, |posting, cx| posting.drag_file(cx));
                    }
                },
                |this, _| this.drag_out.up(),
            ))
    }

    fn button(
        &self,
        part: &'static str,
        label: &'static str,
        act: impl Fn(&mut Posting, &mut Context<Posting>) + 'static,
    ) -> Button {
        let posting = self.posting.clone();
        Button::new(id(self.prefix, part))
            .small()
            .label(label)
            .on_click(move |_, _, cx: &mut App| posting.update(cx, |posting, cx| act(posting, cx)))
    }
}

impl PostLine {
    /// #57: a post everywhere: one line over a row for each site.
    fn rows(&self, rows: Rows, cx: &Context<Self>) -> gpui_kit::AnyElement {
        let colour = |stage: &Stage| match stage {
            Stage::Posted { .. } => cx.theme().success,
            Stage::NotPosted(_) => cx.theme().danger,
            _ if stage.needs_you() => cx.theme().warning,
            Stage::Waiting | Stage::Cancelled => cx.theme().muted_foreground,
            _ => cx.theme().foreground,
        };
        let site_rows = rows.rows.into_iter().map(|row| {
            let action = row.action.map(|action| {
                let (posting, name) = (self.posting.clone(), row.name);
                Button::new(row_id(self.prefix, row.name, ROW_ACTION))
                    .small()
                    .label(action.label())
                    .on_click(move |_, _, cx: &mut App| {
                        posting.update(cx, |posting, cx| posting.act(name, cx));
                    })
            });
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .child(Label::new(row.label).w_24().flex_shrink_0().text_sm())
                .child(
                    Label::new(row.state)
                        .id(row_id(self.prefix, row.name, ROW_STATE))
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(colour(&row.stage)),
                )
                .child(
                    div().flex_1().min_w_0().children(row.detail.map(|detail| {
                        Label::new(detail)
                            .id(row_id(self.prefix, row.name, ROW_DETAIL))
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                    })),
                )
                .children(action)
        });
        v_flex()
            .w_full()
            .flex_shrink_0()
            .gap_1()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        Label::new(rows.text)
                            .id(id(self.prefix, TEXT))
                            .flex_1()
                            .min_w_0()
                            .text_sm(),
                    )
                    .child(if rows.over {
                        self.button(CLOSE, "Close", Posting::dismiss)
                    } else {
                        self.button(CANCEL, "Cancel", Posting::cancel)
                    }),
            )
            .children(site_rows)
            .into_any_element()
    }
}

impl Render for PostLine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(rows) = self.posting.read(cx).rows(cx) {
            return self.rows(rows, cx);
        }
        let Some(line) = self.posting.read(cx).line(cx) else {
            return div().into_any_element();
        };
        let stage = &line.stage;
        let colour = match stage {
            Stage::Posted { .. } => cx.theme().success,
            // #56: the post went on in the user's own browser.
            Stage::NotPosted(NotPosted::SignInRefused) => cx.theme().warning,
            Stage::NotPosted(_) => cx.theme().danger,
            _ if stage.needs_you() => cx.theme().warning,
            _ => cx.theme().foreground,
        };
        let has_link = matches!(stage, Stage::Posted { link: Some(_) });
        // The file is at hand after a hand-over, and when the user's own
        // browser took the post over (#56).
        let handed_over = matches!(
            stage,
            Stage::HandedOver { .. } | Stage::NotPosted(NotPosted::SignInRefused)
        );
        h_flex()
            .w_full()
            .flex_shrink_0()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_2()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                Label::new(line.text)
                    .id(id(self.prefix, TEXT))
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(colour),
            )
            .when(line.held_back, |row| {
                row.child(self.button(SHOW, "Show", Posting::show))
            })
            .when(handed_over, |row| {
                row.child(self.drag_handle(cx))
                    .child(self.button(SHOW_FILE, "Show in folder", |posting, cx| {
                        posting.show_file(cx);
                    }))
                    .child(
                        self.button(IN_MY_BROWSER, "Open in my browser", |posting, cx| {
                            posting.in_my_browser(cx);
                        }),
                    )
            })
            .when(has_link, |row| {
                row.child(
                    self.button(OPEN, "Open", |posting, cx| posting.open_link(cx))
                        .primary(),
                )
                .child(self.button(COPY_LINK, line.copy_label, |posting, cx| {
                    posting.copy_link(cx);
                }))
            })
            .child(if stage.over() {
                self.button(CLOSE, "Close", Posting::dismiss)
            } else {
                self.button(CANCEL, "Cancel", Posting::cancel)
            })
            .into_any_element()
    }
}
