//! The pages of the window, one module each. A page is a GPUI view that
//! observes the app state it shows; `window::MainWindow` holds the pages.

pub mod activity;
pub mod capture;
pub mod games;
pub mod hotkeys;
pub mod library;
pub mod player;
pub mod settings;
pub mod setup;
pub mod status;
pub mod test_recording;
pub mod update;
// Instant replay (#81).
pub mod instant_replay;
