//! Drafts in the editor (#62): the edit is saved by itself and offered
//! again, and Back asks before work is left.
//!
//! - The edit is saved as the video's draft a second after the last
//!   change, and when the editor lets go of the video. The store and its
//!   rules are the core's (`recorder_core::edit::drafts`).
//! - "Work" is an edit that differs from the whole video and from what was
//!   last exported. An edit that is no work has no draft: saving it
//!   removes the one it had.
//! - A video opened with a draft shows the whole video under a question.
//!   Continue puts the draft in as one change, so one undo gives the whole
//!   video back. Start over deletes the draft.
//! - Back with work asks before leaving. Leaving keeps the draft.
//!
//! While a question is shown nothing else is done to the edit: see
//! [`EditorView::asked_a_question`].

use std::time::SystemTime;

use gpui_kit::Task;

use super::*;

/// Element ids of what a question shows.
pub const QUESTION: &str = "editor-question";
pub const QUESTION_TITLE: &str = "editor-question-title";
pub const CONTINUE: &str = "editor-continue";
pub const START_OVER: &str = "editor-start-over";
pub const LEAVE: &str = "editor-leave";
pub const KEEP_EDITING: &str = "editor-keep-editing";

/// How long after the last change the draft is saved.
pub const SAVE_AFTER: Duration = Duration::from_secs(1);

/// What the editor keeps for drafts about the video that is open.
pub(super) struct Drafting {
    /// The whole video: the edit it opened with.
    untouched: Edit,
    /// The edit an export is being made of.
    exporting: Option<Edit>,
    /// The edit last exported.
    exported: Option<Edit>,
    question: Option<Question>,
    /// Waits out the second after a change. A newer change replaces it,
    /// which stops the wait of the one before.
    saving: Option<Task<()>>,
}

/// What the editor is asking.
enum Question {
    /// Whether to go on with the draft the video has.
    // Boxed: an edit is large, and the other answer holds nothing (#70).
    Continue(Box<Edit>),
    /// Whether to leave with work that was not exported.
    Leave,
}

/// What a button of a question answers.
#[derive(Clone, Copy)]
enum Answer {
    Continue,
    StartOver,
    Leave,
    KeepEditing,
}

impl Drafting {
    /// For a video that opens as `untouched`, with the draft it has.
    pub(super) fn of(untouched: &Edit, draft: Option<Edit>) -> Self {
        Self {
            untouched: untouched.clone(),
            exporting: None,
            exported: None,
            // A draft that is the whole video is nothing to continue.
            question: draft
                .filter(|draft| draft != untouched)
                .map(|draft| Question::Continue(Box::new(draft))),
            saving: None,
        }
    }
}

impl Open {
    /// Whether the edit is something that would be lost: not the whole
    /// video, and not what the last export holds.
    fn is_work(&self) -> bool {
        // A text with no words yet is no work (#65).
        let edit = &self.worded();
        let exported = self.drafting.exported.as_ref();
        *edit != self.drafting.untouched && Some(edit) != exported
    }

    /// Makes the video's draft what the edit is now.
    pub(super) fn keep_draft(&self, files: &LibraryFiles) {
        // A draft not answered for is still the one to ask about.
        if matches!(self.drafting.question, Some(Question::Continue(_))) || self.error.is_some() {
            return;
        }
        if !self.is_work() {
            return files.drafts.delete(&self.video);
        }
        if let Err(e) = files.drafts.save(self.history.edit(), SystemTime::now()) {
            log::warn!("the draft could not be saved: {e}");
        }
    }

    /// An export of the edit as it is now begins.
    pub(super) fn export_begins(&mut self) {
        self.drafting.exporting = Some(self.history.edit().clone());
    }

    /// The export that began was written: what it holds is no draft any
    /// more. An edit changed since is still one.
    pub(super) fn export_made(&mut self, files: &LibraryFiles) {
        self.drafting.exported = self.drafting.exporting.take();
        self.keep_draft(files);
    }
}

impl EditorView {
    /// The edit changed: its draft is saved once [`SAVE_AFTER`] has passed
    /// with no other change.
    pub(super) fn save_soon(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let saving = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            _ = this.update(cx, |this, _| {
                if let Some(open) = &this.open {
                    open.keep_draft(&this.files);
                }
            });
        });
        open.drafting.saving = Some(saving);
    }

    /// Back was pressed: leaves, or asks first when there is work.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open.drafting.question.is_none() && open.is_work() {
            open.drafting.question = Some(Question::Leave);
            return cx.notify();
        }
        self.close(cx);
    }

    /// Whether a question is shown, which keeps `request` from being
    /// carried out. Stepping back takes the question about leaving away,
    /// as Keep editing does.
    pub(super) fn asked_a_question(&mut self, request: Request, cx: &mut Context<Self>) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        match (&open.drafting.question, request) {
            (None, _) => return false,
            (Some(Question::Leave), Request::StepBack) => self.answer(Answer::KeepEditing, cx),
            _ => {}
        }
        true
    }

    fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        cx.notify();
        let Some(open) = &mut self.open else {
            return;
        };
        match (open.drafting.question.take(), answer) {
            (Some(Question::Continue(draft)), Answer::Continue) => {
                self.change(|history| history.change(|edit| *edit = *draft), cx);
            }
            (Some(Question::Continue(_)), Answer::StartOver) => {
                self.files.drafts.delete(&open.video);
            }
            (Some(Question::Leave), Answer::Leave) => self.close(cx),
            _ => {}
        }
    }

    /// The question being asked, over everything else in the editor.
    pub(super) fn question(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let question = self.open.as_ref()?.drafting.question.as_ref()?;
        let (title, text, yes, no) = match question {
            Question::Continue(_) => (
                "Continue your last edit?",
                "This video has a draft: the edit you left it with.",
                (CONTINUE, "Continue", Answer::Continue),
                (START_OVER, "Start over", Answer::StartOver),
            ),
            Question::Leave => (
                "Leave without exporting?",
                "Your edit is kept as a draft and offered when you edit this video again.",
                (KEEP_EDITING, "Keep editing", Answer::KeepEditing),
                (LEAVE, "Leave", Answer::Leave),
            ),
        };
        let button = |(id, label, answer): (&'static str, &'static str, Answer)| {
            Button::new(id)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.answer(answer, cx)))
        };
        let theme = cx.theme();
        Some(
            div()
                .id(QUESTION)
                .test_support()
                .absolute()
                .inset_0()
                // Nothing under the question is clicked.
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.6))
                .child(
                    v_flex()
                        .gap_3()
                        .p_4()
                        .max_w(px(420.))
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .child(Label::new(title).id(QUESTION_TITLE))
                        .child(
                            Label::new(text)
                                .text_sm()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(button(no).ghost())
                                .child(button(yes).primary()),
                        ),
                ),
        )
    }
}
