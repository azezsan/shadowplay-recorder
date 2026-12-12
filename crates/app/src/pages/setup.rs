//! The setup page: the setup checklist, live. It shows every check the core
//! reports, in the core's words, and knows none of them by name, so a
//! recorder can add a check without this page changing. Under the checks is
//! the test recording.

use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Subscription, Window, div};
use recorder_core::setup::Check;

use crate::pages::test_recording::TestRecordingPage;

/// The checks as last reported, `None` until the first report arrives.
pub type Checklist = Option<Vec<Check>>;

/// The page's name on its tab.
pub const PAGE: &str = "Setup";
/// The element id of the line that sums the checklist up.
pub const SUMMARY: &str = "setup-summary";

const CHECKING: &str = "Checking the setup…";
const ALL_READY: &str = "Ready to record";
const READY: &str = "Ready";
const NEEDS_ATTENTION: &str = "Needs attention";

/// The element id of a check's title. `check` is its [`Check::id`].
pub fn title_id(check: &str) -> SharedString {
    format!("setup-{check}-title").into()
}

/// The element id of a check's state in words.
pub fn state_id(check: &str) -> SharedString {
    format!("setup-{check}-state").into()
}

/// The element id of what to do about a check. Absent when it is ready.
pub fn help_id(check: &str) -> SharedString {
    format!("setup-{check}-help").into()
}

/// The element id of a check's step `number`, counted from 1.
pub fn step_id(check: &str, number: usize) -> SharedString {
    format!("setup-{check}-step-{number}").into()
}

fn summary(checklist: &Checklist) -> String {
    let Some(checks) = checklist else {
        return CHECKING.into();
    };
    match checks.iter().filter(|check| !check.ready).count() {
        0 => ALL_READY.into(),
        1 => format!("1 of {} needs attention", checks.len()),
        missing => format!("{missing} of {} need attention", checks.len()),
    }
}

pub struct SetupPage {
    checklist: Entity<Checklist>,
    test_recording: Entity<TestRecordingPage>,
    _checklist_changed: Subscription,
}

impl SetupPage {
    pub fn new(checklist: Entity<Checklist>, cx: &mut Context<Self>) -> Self {
        let _checklist_changed = cx.observe(&checklist, |_, _, cx| cx.notify());
        Self {
            checklist,
            test_recording: cx.new(|_| TestRecordingPage::new()),
            _checklist_changed,
        }
    }
}

impl Render for SetupPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let checklist = self.checklist.read(cx);
        let rows: Vec<_> = checklist
            .iter()
            .flatten()
            .map(|check| row(check, cx))
            .collect();
        v_flex()
            .id("setup-page")
            .size_full()
            .overflow_y_scroll()
            .gap_4()
            .p_6()
            .child(Label::new(summary(checklist)).id(SUMMARY).text_xl())
            .children(rows)
            .child(self.test_recording.clone())
    }
}

/// One check: its state as an icon and in words, what it found, and what to
/// do about it while it is not ready.
fn row(check: &Check, cx: &Context<SetupPage>) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let (icon, colour, state) = if check.ready {
        (IconName::CircleCheck, theme.success, READY)
    } else {
        (IconName::CircleAlert, theme.warning, NEEDS_ATTENTION)
    };
    let steps = check.steps.iter().enumerate().map(|(at, step)| {
        let number = at + 1;
        Label::new(format!("{number}. {step}"))
            .id(step_id(check.id, number))
            .text_sm()
            .text_color(muted)
    });
    h_flex()
        .items_start()
        .gap_3()
        .child(Icon::new(icon).mt_1().text_color(colour))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(Label::new(check.title.clone()).id(title_id(check.id)))
                .child(
                    Label::new(state)
                        .id(state_id(check.id))
                        .text_sm()
                        .text_color(colour),
                )
                .children(check.help.clone().map(|help| {
                    Label::new(help)
                        .id(help_id(check.id))
                        .text_sm()
                        .text_color(muted)
                }))
                .child(div().pl_2().child(v_flex().children(steps))),
        )
}
