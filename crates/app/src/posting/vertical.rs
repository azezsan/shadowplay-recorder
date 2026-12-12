//! Vertical 9:16 for a post (#67): how each site's video is made
//! upright, remembered per site in `posting.json`, and what that changes
//! about the post: the copy is drawn at exactly 1080 by 1920, and on
//! YouTube it is a Short (at most three minutes, `#Shorts` in its title).
//!
//! A post reads the form remembered for its site when it begins, so the
//! share panel only has to change what is remembered.

use gpui_kit::{App, Context};
use recorder_core::edit::vertical::Vertical;
use recorder_core::posting::{copy, everywhere};
use recorder_core::share::{Cut, Plan, Source};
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

impl Posting {
    /// The files "everywhere" posts to `sites`, whose `limits` these are,
    /// each with its name and its form: the sites in their own shape
    /// share files by picture as #57 has it, and the sites made upright
    /// share one 9:16 file per form, held to the least they take. Every
    /// file holds the same cut: what the strictest site takes.
    pub(super) fn everywhere_files(
        &self,
        sites: &[&'static Listed],
        source: &Source,
        plays_everywhere: bool,
        cut: Cut,
        limits: &[Limits],
    ) -> Vec<(everywhere::File, String, Option<Vertical>)> {
        let cut = cut.last(everywhere::longest(limits));
        let forms: Vec<Option<Vertical>> = sites.iter().map(|site| self.vertical(site)).collect();
        let mut files = Vec::new();

        let own: Vec<usize> = (0..sites.len()).filter(|at| forms[*at].is_none()).collect();
        if !own.is_empty() {
            let own_limits: Vec<Limits> = own.iter().map(|at| limits[*at]).collect();
            for mut file in everywhere::files(source, plays_everywhere, cut, &own_limits) {
                file.sites = file.sites.iter().map(|at| own[*at]).collect();
                let name = file.name(source);
                files.push((file, name, None));
            }
        }

        let mut upright: Vec<Vertical> = Vec::new();
        for form in forms.iter().flatten() {
            if !upright.contains(form) {
                upright.push(*form);
            }
        }
        for form in upright {
            let theirs: Vec<usize> = (0..sites.len())
                .filter(|at| forms[*at] == Some(form))
                .collect();
            let least = theirs
                .iter()
                .map(|at| upright_limits(sites[*at], limits[*at]))
                .reduce(|one, other| Limits {
                    longest: one.longest.min(other.longest),
                    largest: one.largest.min(other.largest),
                    short_side: one.short_side.min(other.short_side),
                    frames_per_second: one.frames_per_second.min(other.frames_per_second),
                })
                .expect("a form some site has");
            let file = everywhere::File {
                plan: copy::vertical_plan(source, cut, &least),
                largest: least.largest,
                sites: theirs,
            };
            let name = file.name(source);
            files.push((file, name, Some(form)));
        }
        files
    }
}

/// What `listed` takes of a 9:16 video: on YouTube, a Short's length.
fn upright_limits(listed: &Listed, limits: Limits) -> Limits {
    upright(listed, limits)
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
