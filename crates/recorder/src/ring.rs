//! Instant replay kept in a ring file (#82): what the recorder process
//! does around `recorder_core::replay_ring`, the same for OBS's engine and
//! for the stand-in.
//!
//! A [`RingKeeper`] makes the ring's key, has it wrapped for the Windows
//! account and kept beside the ring, makes the ring file at its whole
//! size, and feeds it on a thread of low priority. The key is never
//! logged and never leaves this process as it is.
//!
//! Dropping a keeper removes the ring and its key, unless
//! [`RingKeeper::leave`] was called: a process that ends without being
//! told to stop keeping leaves both, so that the app can recover a clip
//! at its next start.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use recorder_core::platform;
use recorder_core::recorder_process::protocol::RingAsk;
use recorder_core::replay_ring::{Feed, Key, KeyGuard, Packet, Plan, Stream, Writer, key_file};

/// How long sealing what waits may take before a save.
const SEALED_WITHIN: Duration = Duration::from_secs(10);

/// The time in milliseconds since 1970.
fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// A ring file being kept.
pub struct RingKeeper {
    /// `None` only while dropping.
    feed: Option<Feed>,
    file: PathBuf,
    /// The files stay when this is dropped.
    left: AtomicBool,
}

impl RingKeeper {
    /// Makes the ring `ask` names for `seconds` of `streams` and starts
    /// feeding it. An error is a sentence without its full stop; nothing
    /// is left on disk then.
    pub fn start(
        ask: &RingAsk,
        seconds: u32,
        streams: &[Stream],
        guard: &dyn KeyGuard,
    ) -> Result<Self, String> {
        if ask.file.exists() {
            return Err("the ring file exists already".into());
        }
        let key = Key::fresh_for(&ask.file, guard)
            .map_err(|e| format!("the ring's key could not be protected: {e}"))?;
        let plan = Plan::of_size(u64::from(ask.megabytes) * 1024 * 1024, seconds);
        let made = Writer::create(&ask.file, &key, plan, streams, wall_ms() / 1000)
            .map_err(|e| format!("the ring file could not be made: {e}"))
            .and_then(|writer| {
                Feed::start(writer, wall_ms, platform::lower_thread_priority)
                    .map_err(|e| format!("the ring's writer could not start: {e}"))
            });
        match made {
            Ok(feed) => Ok(Self {
                feed: Some(feed),
                file: ask.file.clone(),
                left: AtomicBool::new(false),
            }),
            Err(why) => {
                remove(&ask.file);
                Err(why)
            }
        }
    }

    fn feed(&self) -> &Feed {
        self.feed
            .as_ref()
            .expect("the feed lives as long as the keeper")
    }

    /// Hands a packet over. Never waits for the disk.
    pub fn push(&self, packet: Packet) {
        self.feed().push(packet);
    }

    /// How many pictures were taken so far.
    pub fn pictures(&self) -> u64 {
        self.feed().pictures()
    }

    /// Why the ring takes nothing any more, if it failed.
    pub fn failure(&self) -> Option<String> {
        self.feed().failure()
    }

    /// Has everything taken so far sealed into the file.
    pub fn seal(&self) -> Result<(), String> {
        self.feed().seal(SEALED_WITHIN)
    }

    /// Leaves the ring and its key on disk when this is dropped.
    pub fn leave(&self) {
        self.left.store(true, Ordering::Relaxed);
    }
}

impl Drop for RingKeeper {
    fn drop(&mut self) {
        // The writer's thread ends first, so the file is closed.
        self.feed = None;
        if !self.left.load(Ordering::Relaxed) {
            remove(&self.file);
        }
    }
}

/// Removes a ring and its key.
fn remove(ring: &std::path::Path) {
    for file in [ring.to_path_buf(), key_file(ring)] {
        if let Err(e) = std::fs::remove_file(&file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("could not remove a ring's file: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use recorder_core::replay_ring::Ring;
    use recorder_core::replay_ring::testing::{FakeGuard, packets, streams};

    use super::*;

    fn ask(folder: &std::path::Path) -> RingAsk {
        RingAsk {
            file: folder.join("replay-1.ring"),
            megabytes: 8,
        }
    }

    #[test]
    fn a_kept_ring_holds_what_it_was_given_and_goes_when_dropped() {
        let folder = tempfile::tempdir().unwrap();
        let ask = ask(folder.path());
        let guard = FakeGuard::default();
        let keeper = RingKeeper::start(&ask, 300, &streams(), &guard).unwrap();
        let written = packets(0, 2, 500);

        for packet in &written {
            keeper.push(packet.clone());
        }
        keeper.seal().unwrap();

        assert_eq!(
            std::fs::metadata(&ask.file).unwrap().len(),
            4096 + 8 * 1024 * 1024
        );
        let key = Key::of(&ask.file, &guard).unwrap();
        let (_, read) = Ring::open(&ask.file, &key).unwrap().last(300).unwrap();
        assert_eq!(read.collect::<Vec<_>>(), written);
        assert_eq!(keeper.pictures(), 20);

        drop(keeper);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_ring_that_is_left_stays_with_its_key() {
        let folder = tempfile::tempdir().unwrap();
        let ask = ask(folder.path());
        let keeper = RingKeeper::start(&ask, 300, &streams(), &FakeGuard::default()).unwrap();

        keeper.leave();
        drop(keeper);

        assert!(ask.file.exists() && key_file(&ask.file).exists());
    }

    #[test]
    fn a_key_that_cannot_be_protected_means_no_ring_and_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let guard = FakeGuard { refuses: true };

        let failed = RingKeeper::start(&ask(folder.path()), 300, &streams(), &guard)
            .err()
            .unwrap();

        assert_eq!(
            failed,
            "the ring's key could not be protected: this guard refuses"
        );
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_key_file_does_not_hold_the_key_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let ask = ask(folder.path());
        let guard = FakeGuard::default();
        let keeper = RingKeeper::start(&ask, 300, &streams(), &guard).unwrap();
        keeper.leave();
        drop(keeper);

        let wrapped = std::fs::read(key_file(&ask.file)).unwrap();

        assert!(guard.unprotect(&wrapped).unwrap() != wrapped);
    }
}
