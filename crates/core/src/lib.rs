//! Everything the app does that is not the desktop shell: detecting
//! matches, driving a recorder (`recorder` is the interface, `built_in` the
//! new app's recorder over `recorder_process`, its child process, and
//! `shadowplay` today's app's), naming recordings and keeping the folder
//! small, posting to a site by driving its page (`site_browser`), and listing
//! the recordings folder as the library (`library`), the player's rules
//! (`playback`), and the rules for sharing a video (`share`). Each module's doc comment explains its part.
//!
//! Only `platform` touches the operating system directly. The rest builds and
//! is tested on any OS, with `engine` taking its OS access through `Host`.

pub mod activity;
pub mod built_in;
pub mod cloud;
pub mod controller;
pub mod detector;
pub mod encoders;
pub mod engine;
pub mod game;
pub mod hotkeys;
pub mod instant_replay;
pub mod library;
pub mod lighter;
pub mod marks;
pub mod mp4;
pub mod notices;
pub mod overlay;
pub mod overlay_setup;
pub mod platform;
pub mod playback;
pub mod quality;
pub mod recognise;
pub mod recorder;
pub mod recorder_process;
pub mod recording_name;
pub mod report;
pub mod retention;
pub mod session;
pub mod settings;
pub mod setup;
pub mod shadowplay;
pub mod share;
pub mod single_instance;
pub mod site_browser;
pub mod sound;
pub mod start_with_windows;
pub mod steam;
pub mod tail;
#[cfg(test)]
mod test_log;
pub mod test_recording;
pub mod tray;
pub mod update;

// The editor's data (#60 and the editor tickets).
pub mod edit;
// Look back (#89): the rules of the look-back window.
pub mod look_back;

// The player's extras and the picture viewer (#41).
pub mod pictures;
pub mod seek_bar;
pub mod sound_choice;

// Posting to sites (#53 and the tickets that add a site).
pub mod posting;

// Instant replay on disk (#82).
pub mod replay_disk;
pub mod replay_ring;
