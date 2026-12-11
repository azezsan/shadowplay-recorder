//! The stand-in engine: it answers every command and records nothing. It is
//! what the recorder process runs on macOS, and anywhere when started with
//! `--stand-in`, so that everything around the recorder can be built and
//! tested without OBS.
//!
//! A screenshot is the one thing it makes a file for: a small made-up
//! picture, so that what happens to a screenshot afterwards can be seen
//! without OBS too. And instant replay asked for on disk (#82) is kept in
//! a real ring file, fed with made-up packets, wherever the ring's key can
//! be protected: with the real guard that is on Windows only, so on macOS
//! the stand-in says the ring failed, as any PC without that protection
//! would.

use std::path::Path;

use recorder_core::recorder_process::protocol::{EngineKind, ReplayKeep, VideoSettings};
use recorder_core::replay_ring::{AccountGuard, KeyGuard, testing};

use crate::ring::RingKeeper;
use crate::{Engine, Picture, Started};

pub struct StandIn {
    /// A clip was asked for and nobody was told yet that it is "whole".
    clip_asked: bool,

    // Instant replay on disk (#82).
    /// What wraps a ring's key.
    guard: Box<dyn KeyGuard>,
    ring: Option<RingKeeper>,
    /// Why the ring asked for is not kept, until asked.
    ring_failure: Option<String>,
    /// How many seconds of made-up packets the ring was fed.
    fed: u32,
    /// The ring stays on disk when dropped.
    leaves_ring: bool,
}

impl Default for StandIn {
    fn default() -> Self {
        Self::guarded_by(AccountGuard)
    }
}

impl StandIn {
    /// A stand-in whose rings' keys are wrapped by `guard`.
    pub fn guarded_by(guard: impl KeyGuard + 'static) -> Self {
        Self {
            clip_asked: false,
            guard: Box::new(guard),
            ring: None,
            ring_failure: None,
            fed: 0,
            leaves_ring: false,
        }
    }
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
    fn keep_replay(&mut self, keep: &ReplayKeep) -> Result<(), String> {
        // On disk (#82): a real ring.
        if let Some(ask) = &keep.ring {
            let seconds = keep.full.seconds;
            match RingKeeper::start(ask, seconds, &testing::streams(), self.guard.as_ref()) {
                Ok(ring) => self.ring = Some(ring),
                Err(why) => self.ring_failure = Some(why),
            }
            self.fed = 0;
        }
        Ok(())
    }

    fn drop_replay(&mut self) {
        if let Some(mut ring) = self.ring.take()
            && self.leaves_ring
        {
            ring.leave();
        }
    }

    /// A second of made-up packets goes into the ring each time.
    fn replay_frames(&mut self) -> Option<u64> {
        let Some(ring) = &self.ring else {
            return Some(0);
        };
        for packet in testing::packets(self.fed, 1, 2000) {
            ring.push(packet);
        }
        self.fed += 1;
        Some(ring.pictures())
    }

    fn ring_failed(&mut self) -> Option<String> {
        self.ring_failure
            .take()
            .or_else(|| self.ring.as_ref().and_then(RingKeeper::failure))
    }

    fn seal_replay(&mut self) -> Result<(), String> {
        match &self.ring {
            Some(ring) => ring.seal(),
            None => Err("no ring file is kept".into()),
        }
    }

    fn leave_ring(&mut self) {
        self.leaves_ring = true;
    }

    fn save_replay(&mut self, _file: &Path, _quick: bool) -> Result<(), String> {
        self.clip_asked = true;
        Ok(())
    }

    fn saved_replay(&mut self) -> Option<Result<(), String>> {
        std::mem::take(&mut self.clip_asked).then_some(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use recorder_core::recorder_process::protocol::{self, Command, Event, Kept, RingAsk};
    use recorder_core::replay_ring::testing::{FakeGuard, packets, streams};
    use recorder_core::replay_ring::{Key, Ring, key_file};

    use super::*;
    use crate::{Commands, Next, serve};

    /// Commands handed over one at a time, then the end.
    struct Lines(std::vec::IntoIter<String>);

    impl Commands for Lines {
        fn next(&mut self, _within: Duration) -> Next {
            self.0.next().map_or(Next::Closed, Next::Line)
        }
    }

    fn served(engine: StandIn, commands: &[Command]) -> Vec<Event> {
        let lines: Vec<String> = commands.iter().map(protocol::encode).collect();
        let mut output = Vec::new();
        serve(|| Ok(engine), Lines(lines.into_iter()), &mut output);
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| protocol::decode(line).expect("every line is an event"))
            .collect()
    }

    fn keep_in(ring: &std::path::Path) -> Command {
        Command::Replay {
            keep: Some(ReplayKeep {
                full: Kept {
                    seconds: 300,
                    megabytes: 800,
                },
                quick: None,
                video: VideoSettings::default(),
                ring: Some(RingAsk {
                    file: ring.to_path_buf(),
                    megabytes: 8,
                }),
            }),
        }
    }

    #[test]
    fn instant_replay_on_disk_goes_into_a_ring_that_reads_back() {
        let folder = tempfile::tempdir().unwrap();
        let ring = folder.path().join("replay-1.ring");
        let guard = FakeGuard::default();

        // Two looks at the progress feed two seconds; the process then
        // ends without being told to stop keeping, as when the app crashed.
        let events = served(
            StandIn::guarded_by(guard),
            &[
                keep_in(&ring),
                Command::Progress,
                Command::Progress,
                Command::SealReplay,
            ],
        );

        assert!(events.contains(&Event::ReplayStarted), "{events:?}");
        assert!(events.contains(&Event::ReplaySealed), "{events:?}");
        assert!(events.contains(&Event::ReplayProgress { frames: Some(20) }));
        // The ring and its key are left, and hold what was fed.
        let key = Key::of(&ring, &guard).unwrap();
        let (read_streams, read) = Ring::open(&ring, &key).unwrap().last(300).unwrap();
        assert_eq!(read_streams, streams());
        assert_eq!(read.collect::<Vec<_>>(), packets(0, 2, 2000));
    }

    #[test]
    fn a_ring_is_removed_when_instant_replay_is_told_to_stop() {
        let folder = tempfile::tempdir().unwrap();
        let ring = folder.path().join("replay-1.ring");

        let events = served(
            StandIn::guarded_by(FakeGuard::default()),
            &[keep_in(&ring), Command::Replay { keep: None }],
        );

        assert!(events.contains(&Event::ReplayStarted));
        assert!(!ring.exists() && !key_file(&ring).exists());
    }

    #[test]
    fn without_a_guard_the_ring_fails_and_nothing_is_written() {
        let folder = tempfile::tempdir().unwrap();
        let ring = folder.path().join("replay-1.ring");

        let events = served(
            StandIn::guarded_by(FakeGuard { refuses: true }),
            &[keep_in(&ring)],
        );

        assert_eq!(
            events[1..],
            [Event::ReplayRingFailed {
                reason: "the ring's key could not be protected: this guard refuses".into()
            }]
        );
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }
}
