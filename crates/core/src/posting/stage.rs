//! How far a post is: what the status line says of it, and what a log may
//! hold of it.
//!
//! A log line names the site, the outcome and the step, and nothing else:
//! never the post's link, an account's name, a caption or a path.

use crate::site_browser::driver::{Outcome, Shown};

/// Why a post that ended was not posted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotPosted {
    /// The site asked for a sign-in and nobody signed in.
    NotSignedIn,
    /// After a hand-over the site never said the post was sent.
    NotConfirmed,
    /// The copy for the site could not be made. The reason is shown and
    /// never logged from here: it may name a file.
    NoCopy(String),
    /// #56: the sign-in was refused inside the app, and the post was
    /// handed to the user's own browser. What becomes of it there the app
    /// cannot know.
    SignInRefused,
}

/// How far a post to one site is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The copy for the site is being made.
    Preparing {
        percent: u32,
    },
    /// The step the driver is on.
    Step {
        name: &'static str,
    },
    /// The site's window is wanted on screen: the user is needed.
    Wants(Shown),
    /// A required step ran out of time. The user finishes the post in the
    /// site's window, and the site's own confirmation is still waited for.
    HandedOver {
        step: &'static str,
    },
    Posted {
        link: Option<String>,
    },
    NotPosted(NotPosted),
    Cancelled,

    // #57.
    /// The file for the site is not being made yet: another one is first.
    /// Only a post to several sites at once waits.
    Waiting,
}

impl Stage {
    /// The stage a driver's outcome leaves a post in.
    pub fn after(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Posted { link } => Self::Posted { link },
            Outcome::NeedsYou { step } => Self::HandedOver { step },
            Outcome::NotSignedIn => Self::NotPosted(NotPosted::NotSignedIn),
            Outcome::Cancelled => Self::Cancelled,
            Outcome::SignInRefused => Self::NotPosted(NotPosted::SignInRefused),
        }
    }

    /// The stage after the wait that follows a hand-over: only the site's
    /// own confirmation makes it a post.
    pub fn after_hand_over(outcome: Outcome) -> Self {
        match outcome {
            Outcome::NeedsYou { .. } => Self::NotPosted(NotPosted::NotConfirmed),
            other => Self::after(other),
        }
    }

    /// Whether the post has ended, one way or another.
    pub fn over(&self) -> bool {
        matches!(
            self,
            Self::Posted { .. } | Self::NotPosted(_) | Self::Cancelled
        )
    }

    /// Whether the user is needed in the site's window.
    pub fn needs_you(&self) -> bool {
        matches!(self, Self::Wants(_) | Self::HandedOver { .. })
    }

    /// The status line, for the site the window calls `site`. `held_back`
    /// says the site's window is wanted and is kept away because a game is
    /// running.
    pub fn text(&self, site: &str, held_back: bool) -> String {
        self.text_with(site, "Press Post there.", held_back)
    }

    /// As [`text`](Self::text), for a site whose last step is not a press
    /// of Post: `last_step` says what the user does in its window (#56).
    pub fn text_with(&self, site: &str, last_step: &str, held_back: bool) -> String {
        let text = match self {
            Self::Preparing { percent } => {
                return format!("Preparing the video for {site}: {percent}%");
            }
            Self::Step { name } => return format!("Posting to {site}: {name}"),
            Self::Posted { .. } => return format!("Posted to {site}."),
            Self::Cancelled => return format!("Posting to {site} was cancelled."),
            Self::Waiting => return format!("Waiting to prepare the video for {site}."),
            Self::NotPosted(why) => {
                return match why {
                    NotPosted::NotSignedIn => {
                        format!("Not posted to {site}: nobody signed in.")
                    }
                    NotPosted::NotConfirmed => {
                        format!("Not posted to {site}: {site} never said the post was sent.")
                    }
                    NotPosted::NoCopy(why) => format!("Not posted to {site}: {why}"),
                    NotPosted::SignInRefused => format!(
                        "Google does not let you sign in to {site} inside this app. {site} is \
                         open in your browser, and the video is on the clipboard and shown in \
                         its folder."
                    ),
                };
            }
            Self::Wants(Shown::SignIn) => format!("{site} asks you to sign in."),
            Self::Wants(Shown::Captcha) => format!("{site} asks you to solve a captcha."),
            Self::Wants(Shown::Step) => {
                format!("The video is in {site}'s window. {last_step}")
            }
            Self::Wants(Shown::HandOver) | Self::HandedOver { .. } => format!(
                "{site} needs you to finish the post in its window. The video is ready to \
                 drag in."
            ),
        };
        if held_back {
            format!("{text} {HELD_BACK}")
        } else {
            text
        }
    }

    /// What a log holds of this stage, for the site whose short name is
    /// `site`: the site, the outcome and the step. `None` for what is not
    /// worth a line.
    pub fn log(&self, site: &str) -> Option<String> {
        Some(match self {
            Self::Preparing { .. } | Self::Waiting => return None,
            Self::Step { name } => format!("{site}: step {name}"),
            Self::Wants(why) => format!(
                "{site}: waiting for the user, {}",
                match why {
                    Shown::SignIn => "a sign-in",
                    Shown::Captcha => "a captcha",
                    Shown::Step => "the final button",
                    Shown::HandOver => "a hand-over",
                }
            ),
            Self::HandedOver { step } => format!("{site}: handed over at step {step}"),
            Self::Posted { .. } => format!("{site}: posted"),
            Self::NotPosted(NotPosted::NotSignedIn) => format!("{site}: not posted, not signed in"),
            Self::NotPosted(NotPosted::NotConfirmed) => {
                format!("{site}: not posted, never confirmed after the hand-over")
            }
            Self::NotPosted(NotPosted::NoCopy(_)) => {
                format!("{site}: not posted, the copy could not be made")
            }
            Self::Cancelled => format!("{site}: cancelled"),
            Self::NotPosted(NotPosted::SignInRefused) => {
                format!("{site}: the sign-in was refused here, handed to the user's browser")
            }
        })
    }
}

/// Added to the status line while the site's window is kept away.
pub const HELD_BACK: &str = "Its window stays away while a game is running.";

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "https://x.com/somebody/status/1234567890";

    fn every_stage() -> Vec<Stage> {
        vec![
            Stage::Preparing { percent: 40 },
            Stage::Step { name: "upload" },
            Stage::Wants(Shown::SignIn),
            Stage::Wants(Shown::Captcha),
            Stage::Wants(Shown::Step),
            Stage::Wants(Shown::HandOver),
            Stage::HandedOver { step: "upload" },
            Stage::Posted {
                link: Some(LINK.into()),
            },
            Stage::NotPosted(NotPosted::NotSignedIn),
            Stage::NotPosted(NotPosted::NotConfirmed),
            Stage::NotPosted(NotPosted::NoCopy(
                "C:\\Users\\somebody\\Videos\\a.mp4 could not be read".into(),
            )),
            Stage::Cancelled,
        ]
    }

    #[test]
    fn a_log_line_holds_the_site_the_outcome_and_the_step_and_nothing_private() {
        let lines: Vec<String> = every_stage()
            .iter()
            .filter_map(|stage| stage.log("x"))
            .collect();
        assert_eq!(
            lines,
            [
                "x: step upload",
                "x: waiting for the user, a sign-in",
                "x: waiting for the user, a captcha",
                "x: waiting for the user, the final button",
                "x: waiting for the user, a hand-over",
                "x: handed over at step upload",
                "x: posted",
                "x: not posted, not signed in",
                "x: not posted, never confirmed after the hand-over",
                "x: not posted, the copy could not be made",
                "x: cancelled",
            ]
        );
        for line in lines {
            for private in ["http", "status", "somebody", "Users", ".mp4"] {
                assert!(!line.contains(private), "{line}");
            }
        }
    }

    #[test]
    fn the_status_line_follows_the_post() {
        let text = |stage: Stage| stage.text("X", false);
        assert_eq!(
            text(Stage::Preparing { percent: 40 }),
            "Preparing the video for X: 40%"
        );
        assert_eq!(
            text(Stage::Step {
                name: "attach the video"
            }),
            "Posting to X: attach the video"
        );
        assert_eq!(
            text(Stage::Wants(Shown::Step)),
            "The video is in X's window. Press Post there."
        );
        assert_eq!(text(Stage::Wants(Shown::SignIn)), "X asks you to sign in.");
        assert_eq!(
            text(Stage::Posted {
                link: Some(LINK.into())
            }),
            "Posted to X."
        );
        assert_eq!(
            text(Stage::NotPosted(NotPosted::NotConfirmed)),
            "Not posted to X: X never said the post was sent."
        );
        assert_eq!(text(Stage::Cancelled), "Posting to X was cancelled.");
    }

    #[test]
    fn the_status_line_says_when_the_window_is_kept_away_for_a_game() {
        assert_eq!(
            Stage::Wants(Shown::Captcha).text("X", true),
            "X asks you to solve a captcha. Its window stays away while a game is running."
        );
        // Only a stage that wants the window says so.
        assert_eq!(
            Stage::Step { name: "upload" }.text("X", true),
            "Posting to X: upload"
        );
    }

    #[test]
    fn a_post_is_over_once_it_is_posted_not_posted_or_cancelled() {
        let over: Vec<bool> = every_stage().iter().map(Stage::over).collect();
        assert_eq!(
            over,
            [
                false, false, false, false, false, false, false, true, true, true, true, true
            ]
        );
    }

    #[test]
    fn a_drivers_outcome_becomes_a_stage() {
        assert_eq!(
            Stage::after(Outcome::Posted { link: None }),
            Stage::Posted { link: None }
        );
        assert_eq!(
            Stage::after(Outcome::NeedsYou { step: "upload" }),
            Stage::HandedOver { step: "upload" }
        );
        assert_eq!(
            Stage::after(Outcome::NotSignedIn),
            Stage::NotPosted(NotPosted::NotSignedIn)
        );
        assert_eq!(Stage::after(Outcome::Cancelled), Stage::Cancelled);
    }

    #[test]
    fn after_a_hand_over_only_the_sites_confirmation_makes_a_post() {
        assert_eq!(
            Stage::after_hand_over(Outcome::NeedsYou { step: "press Post" }),
            Stage::NotPosted(NotPosted::NotConfirmed)
        );
        assert_eq!(
            Stage::after_hand_over(Outcome::Posted {
                link: Some(LINK.into())
            }),
            Stage::Posted {
                link: Some(LINK.into())
            }
        );
        assert_eq!(Stage::after_hand_over(Outcome::Cancelled), Stage::Cancelled);
    }

    // #56.
    #[test]
    fn a_refused_sign_in_ends_the_post_in_the_users_own_browser() {
        let stage = Stage::after(Outcome::SignInRefused);
        assert_eq!(stage, Stage::NotPosted(NotPosted::SignInRefused));
        assert!(stage.over());
        assert_eq!(
            stage.text("YouTube", false),
            "Google does not let you sign in to YouTube inside this app. YouTube is open in \
             your browser, and the video is on the clipboard and shown in its folder."
        );
        assert_eq!(
            stage.log("youtube").unwrap(),
            "youtube: the sign-in was refused here, handed to the user's browser"
        );
        assert_eq!(
            Stage::after_hand_over(Outcome::SignInRefused),
            Stage::NotPosted(NotPosted::SignInRefused)
        );
    }

    #[test]
    fn the_status_line_says_what_the_user_does_at_a_sites_last_step() {
        assert_eq!(
            Stage::Wants(Shown::Step).text_with("YouTube", "Press Publish there.", true),
            "The video is in YouTube's window. Press Publish there. Its window stays away \
             while a game is running."
        );
        // Every other stage says what it always says.
        assert_eq!(
            Stage::Cancelled.text_with("YouTube", "Press Publish there.", false),
            Stage::Cancelled.text("YouTube", false)
        );
    }
}
