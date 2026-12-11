//! The stand-in engine: it answers every command and records nothing. It is
//! what the recorder process runs on macOS, and anywhere when started with
//! `--stand-in`, so that everything around the recorder can be built and
//! tested without OBS.
//!
//! A screenshot is the one thing it makes a file for: a small made-up
//! picture, so that what happens to a screenshot afterwards can be seen
//! without OBS too.

use std::path::Path;

use recorder_core::recorder_process::protocol::{EngineKind, ReplayKeep, VideoSettings};

use crate::{Engine, Picture, Started};

#[derive(Default)]
pub struct StandIn {
    /// A clip was asked for and nobody was told yet that it is "whole".
    clip_asked: bool,
}

impl Engine for StandIn {
    fn kind(&self) -> EngineKind {
        EngineKind::StandIn
    }

    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn start(&mut self, _file: &Path, video: &VideoSettings) -> Result<Started, String> {
        Ok(Started {
            encoder: "none".into(),
            hardware: false,
            // The first way asked for is taken at its word.
            hdr: video.attempts.first().is_some_and(|attempt| attempt.hdr),
        })
    }

    fn stop(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn encoders(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn frames(&mut self) -> Option<u64> {
        Some(0)
    }

    fn pause(&mut self, _paused: bool) -> Result<(), String> {
        Ok(())
    }

    /// Colour bars, 320 × 180.
    fn picture(&mut self) -> Result<Picture, String> {
        const BARS: [[u8; 3]; 8] = [
            [255, 255, 255],
            [255, 255, 0],
            [0, 255, 255],
            [0, 255, 0],
            [255, 0, 255],
            [255, 0, 0],
            [0, 0, 255],
            [0, 0, 0],
        ];
        let (width, height) = (320, 180);
        let rgb = (0..width * height)
            .flat_map(|pixel| BARS[(pixel % width) * BARS.len() / width])
            .collect();
        Ok(Picture {
            width: width as u32,
            height: height as u32,
            rgb,
        })
    }

    // Instant replay (#81): kept in name only, and a clip is "whole" at
    // once with no file written.
    fn keep_replay(&mut self, _keep: &ReplayKeep) -> Result<(), String> {
        Ok(())
    }

    fn replay_frames(&mut self) -> Option<u64> {
        Some(0)
    }

    fn save_replay(&mut self, _file: &Path, _quick: bool) -> Result<(), String> {
        self.clip_asked = true;
        Ok(())
    }

    fn saved_replay(&mut self) -> Option<Result<(), String>> {
        std::mem::take(&mut self.clip_asked).then_some(Ok(()))
    }
}
