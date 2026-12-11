//! What the driver needs from a page. `cdp` is the real one; the driver's
//! tests use a fake.

use std::fmt;
use std::path::Path;

use super::steps::Target;

/// A page call that did not work. While a page loads this is normal, so the
/// driver tries again on its next poll.
///
/// The text is logged, so it never holds an address, a path or page text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageError(pub String);

impl fmt::Display for PageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PageError {}

/// What a page shows that the driver must know before it acts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub address: String,
    /// A password field is visible.
    pub password_field: bool,
    /// The height in pixels of the tallest visible captcha frame, or 0.
    pub captcha_height: f64,
}

/// A visible element.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    /// Its centre, in the page's own pixels from the top left of the view.
    pub x: f64,
    pub y: f64,
    /// Where it leads, if it is a link.
    pub link: Option<String>,
}

pub trait Page {
    fn go_to(&mut self, address: &str) -> Result<(), PageError>;

    fn look(&mut self) -> Result<Look, PageError>;

    /// The first visible element matching `target`, scrolled into view.
    fn find(&mut self, target: &Target) -> Result<Option<Found>, PageError>;

    /// True if the page shows `text`, ignoring case.
    fn has_text(&mut self, text: &str) -> Result<bool, PageError>;

    /// Attaches `file` to the file input matching `input`, visible or not.
    /// False if there is no such input.
    fn attach(&mut self, input: &Target, file: &Path) -> Result<bool, PageError>;

    /// A real mouse click at a point of the view.
    fn click(&mut self, x: f64, y: f64) -> Result<(), PageError>;

    /// Types `text` as keyboard input into whatever has focus, replacing
    /// what it holds.
    fn type_text(&mut self, text: &str) -> Result<(), PageError>;

    /// Takes the keyboard from whatever has it, so that the page sees its
    /// field left. Nothing happens when nothing has it.
    fn leave_field(&mut self) -> Result<(), PageError>;
}
