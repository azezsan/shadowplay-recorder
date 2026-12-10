//! The stand-in engine: it answers every command and records nothing. It is
//! what the recorder process runs on macOS, and anywhere when started with
//! `--stand-in`, so that everything around the recorder can be built and
//! tested without OBS.

use std::path::Path;

use recorder_core::recorder_process::protocol::{EngineKind, VideoSettings};

use crate::{Engine, Started};

pub struct StandIn;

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
}
