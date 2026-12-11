//! The stand-in engine: it answers every command and records nothing. It is
//! what the recorder process runs on macOS, and anywhere when started with
//! `--stand-in`, so that everything around the recorder can be built and
//! tested without OBS.

use std::path::Path;

use recorder_core::recorder_process::protocol::{EngineKind, ReplayKeep, VideoSettings};

use crate::{Engine, Started};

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

    fn start(&mut self, _file: &Path, _video: &VideoSettings) -> Result<Started, String> {
        Ok(Started {
            encoder: "none".into(),
            hardware: false,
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
