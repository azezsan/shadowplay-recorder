//! The data a site's posting flow is written in.
//!
//! A site is one `Vec<Step>`, built for one post (the file and the caption
//! are put into the steps). A changed page is then a data fix.

use std::path::PathBuf;
use std::time::Duration;

/// How often the driver looks at the page.
pub const POLL: Duration = Duration::from_millis(250);

/// How long a step may take. Constants, not settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// A small step: an element appearing, a click landing.
    Small,
    /// A page loading.
    PageLoad,
    /// The site taking the file.
    Upload,
    /// Something the user does, such as pressing the final button.
    User,

    // Added by TikTok (#54).
    /// A prompt the site may or may not put in the way. It is there at
    /// once or not at all, so a step that dismisses one is optional and
    /// short.
    Prompt,
}

impl Wait {
    pub const fn timeout(self) -> Duration {
        match self {
            Wait::Small => Duration::from_secs(20),
            Wait::PageLoad => Duration::from_secs(60),
            Wait::Upload => Duration::from_secs(15 * 60),
            Wait::User => Duration::from_secs(30 * 60),
            Wait::Prompt => Duration::from_secs(5),
        }
    }
}

/// An element on the page: the first visible one that matches `css` and, if
/// `text` is set, whose own text contains it (ignoring case).
///
/// `css` may be a selector list (`a, b`), which is how a fallback is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub css: String,
    pub text: Option<String>,
}

impl Target {
    pub fn css(css: &str) -> Self {
        Self {
            css: css.to_string(),
            text: None,
        }
    }

    pub fn with_text(mut self, text: &str) -> Self {
        self.text = Some(text.to_string());
        self
    }
}

/// A sign that the post went through. Any one is enough.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sign {
    /// The page's address contains this.
    AddressContains(String),
    /// The page shows this text (ignoring case).
    Text(String),
    /// This element is visible. If it is a link, its address is the post's.
    Element(Target),
}

/// What a step does. Every action is retried on each poll until it works or
/// the step's time is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Go to an address.
    GoTo(String),
    /// Wait until an element is visible.
    WaitFor(Target),
    /// Attach a file to a file input, which may be hidden. Refused unless the
    /// page is on the site's own host.
    Attach { input: Target, file: PathBuf },
    /// Click a field and type into it as keyboard input, replacing what it
    /// holds.
    Type { into: Target, text: String },
    /// Click an element with a real mouse event.
    Click(Target),
    /// Wait for a sign that the post went through.
    WaitForSuccess(Vec<Sign>),
    /// Leave the field that has the keyboard, as a user does who clicks
    /// somewhere else. Instagram keeps a caption only then (#55).
    LeaveField,

    // The temporary link (#58).
    /// Wait until the page shows none of these texts (ignoring case), such
    /// as a site's own "Uploading...".
    WaitUntilGone(Vec<String>),
}

/// One step of a site's flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Names the step in the window and in logs. Never put a caption, an
    /// address or a path in it.
    pub name: &'static str,
    pub action: Action,
    pub wait: Wait,
    /// An optional step that runs out of time is skipped. A required one
    /// hands the post over to the user.
    pub optional: bool,
    /// The site window is on screen while this step waits, for a step the
    /// user does.
    pub shown: bool,
    /// Buttons of prompts the site may put over the page while this step
    /// waits. Any that shows is pressed on the next look, and costs no
    /// wait when it does not.
    pub dismissing: Vec<Target>,
}

impl Step {
    fn new(name: &'static str, action: Action, wait: Wait) -> Self {
        Self {
            name,
            action,
            wait,
            optional: false,
            shown: false,
            dismissing: Vec::new(),
        }
    }

    pub fn go_to(name: &'static str, address: &str) -> Self {
        Self::new(name, Action::GoTo(address.to_string()), Wait::PageLoad)
    }

    pub fn wait_for(name: &'static str, element: Target) -> Self {
        Self::new(name, Action::WaitFor(element), Wait::Small)
    }

    pub fn attach(name: &'static str, input: Target, file: impl Into<PathBuf>) -> Self {
        Self::new(
            name,
            Action::Attach {
                input,
                file: file.into(),
            },
            Wait::Small,
        )
    }

    pub fn type_text(name: &'static str, into: Target, text: &str) -> Self {
        Self::new(
            name,
            Action::Type {
                into,
                text: text.to_string(),
            },
            Wait::Small,
        )
    }

    pub fn click(name: &'static str, element: Target) -> Self {
        Self::new(name, Action::Click(element), Wait::Small)
    }

    pub fn wait_for_success(name: &'static str, signs: Vec<Sign>) -> Self {
        Self::new(name, Action::WaitForSuccess(signs), Wait::Small)
    }

    pub fn leave_field(name: &'static str) -> Self {
        Self::new(name, Action::LeaveField, Wait::Small)
    }

    // The temporary link (#58).
    pub fn wait_until_gone(name: &'static str, texts: &[&str]) -> Self {
        let texts = texts.iter().map(|text| text.to_string()).collect();
        Self::new(name, Action::WaitUntilGone(texts), Wait::Small)
    }

    /// Gives the step a different time limit from its action's usual one.
    pub fn within(mut self, wait: Wait) -> Self {
        self.wait = wait;
        self
    }

    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    /// Puts the site window on screen while this step waits.
    pub fn shown(mut self) -> Self {
        self.shown = true;
        self
    }

    /// Presses any of `prompts` that shows while this step waits.
    pub fn dismissing(mut self, prompts: impl IntoIterator<Item = Target>) -> Self {
        self.dismissing.extend(prompts);
        self
    }
}
