//! Vertical 9:16 for a post (#67): how each site's video is made
//! upright, remembered per site in `posting.json`, and what that changes
//! about the post: the copy is drawn at exactly 1080 by 1920, and on
//! YouTube it is a Short (at most three minutes, `#Shorts` in its title).
//!
//! A post reads the form remembered for its site when it begins, so the
//! share panel only has to change what is remembered.

use gpui_kit::{App, Context};
use recorder_core::edit::vertical::Vertical;
use recorder_core::posting::copy;
use recorder_core::share::{Plan, Source};
use recorder_core::site_browser::sites::{Limits, Listed, youtube};

use super::{Posting, limits, posting};

impl Posting {
    /// How a video is made upright for `listed`, or `None` for its own
    /// shape.
    pub fn vertical(&self, listed: &Listed) -> Option<Vertical> {
        self.remembered.vertical(listed.name)
    }

    /// Remembers how a video is made upright for `listed`.
    pub fn set_vertical(
        &mut self,
        listed: &Listed,
        vertical: Option<Vertical>,
        cx: &mut Context<Self>,
    ) {
        if self.remembered.vertical.get(listed.name) == Some(&vertical) {
            return;
        }
        self.remembered.set_vertical(listed.name, vertical);
        self.save();
        cx.notify();
    }

    /// What a post to `listed` begins with once its form is known: the
    /// form (none for a temporary link), and the plan and the caption as
    /// they are or as a 9:16 post has them.
    pub(super) fn made_vertical(
        &self,
        listed: &Listed,
        source: &Source,
        plan: Plan,
        caption: String,
        is_a_link: bool,
        cx: &mut App,
    ) -> (Option<Vertical>, Plan, String) {
        let vertical = self.vertical(listed).filter(|_| !is_a_link);
        let Some(vertical) = vertical else {
            return (None, plan, caption);
        };
        let limits = upright(listed, limits(listed, cx));
        let plan = copy::vertical_plan(source, plan.cut, &limits);
        let caption = if listed.name == youtube::YOUTUBE.name {
            youtube::shorts_caption(&caption)
        } else {
            caption
        };
        (Some(vertical), plan, caption)
    }
}

/// What `listed` takes of a 9:16 video: on YouTube, a Short's length.
fn upright(listed: &Listed, limits: Limits) -> Limits {
    if listed.name != youtube::YOUTUBE.name {
        return limits;
    }
    Limits {
        longest: limits.longest.min(youtube::SHORTS_LONGEST),
        ..limits
    }
}

/// What `listed` takes of a post as it would go now: its limits, and
/// a Short's length on YouTube when its video goes up in 9:16. Not for a
/// call inside an update of [`Posting`].
pub fn post_limits(listed: &Listed, cx: &mut App) -> Limits {
    let taken = limits(listed, cx);
    match posting(cx).read(cx).vertical(listed) {
        Some(_) => upright(listed, taken),
        None => taken,
    }
}
