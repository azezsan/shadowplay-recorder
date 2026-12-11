//! Feeding a ring from the encoder without holding the encoder up: the
//! packets wait in memory and a thread of its own writes them.
//!
//! What waits is counted. Once more than [`BACKLOG_LIMIT`] waits, or a
//! write fails, the feed has failed for good: it takes nothing more and
//! says why, and instant replay goes on in memory.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{Packet, Writer};

/// How many bytes of packets may wait to be written.
pub const BACKLOG_LIMIT: u64 = 512 * 1024 * 1024;

/// Where a feed's packets go: a ring's writer, or a test's stand-in.
pub trait Sink: Send + 'static {
    fn push(&mut self, packet: &Packet, now: u64) -> io::Result<()>;
    fn seal(&mut self, now: u64) -> io::Result<()>;
}

impl Sink for Writer {
    fn push(&mut self, packet: &Packet, now: u64) -> io::Result<()> {
        Writer::push(self, packet, now)
    }

    fn seal(&mut self, now: u64) -> io::Result<()> {
        Writer::seal(self, now)
    }
}

enum Message {
    Packet(Packet),
    /// Seal what was pushed so far, then answer.
    Seal(Sender<()>),
}

#[derive(Default)]
struct Shared {
    /// Bytes of packets waiting to be written.
    waiting: AtomicU64,
    /// Packets of the first stream, the picture's, taken so far.
    pictures: AtomicU64,
    failed: Mutex<Option<String>>,
}

impl Shared {
    fn fail(&self, why: String) {
        let mut failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
        failed.get_or_insert(why);
    }

    fn failure(&self) -> Option<String> {
        self.failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// A ring being fed on a thread of its own.
pub struct Feed {
    sender: Option<Sender<Message>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    limit: u64,
}

impl Feed {
    /// Starts the thread that writes into `sink`. `clock` gives the time
    /// in milliseconds since 1970, and `settle` runs first on the thread:
    /// the place to lower its priority.
    pub fn start(
        sink: impl Sink,
        clock: impl Fn() -> u64 + Send + 'static,
        settle: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        Self::with_limit(sink, clock, settle, BACKLOG_LIMIT)
    }

    fn with_limit(
        mut sink: impl Sink,
        clock: impl Fn() -> u64 + Send + 'static,
        settle: impl FnOnce() + Send + 'static,
        limit: u64,
    ) -> io::Result<Self> {
        let (sender, receiver): (_, Receiver<Message>) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let on_thread = shared.clone();
        let thread = std::thread::Builder::new()
            .name("replay-ring".into())
            .spawn(move || {
                settle();
                for message in receiver {
                    let done = match message {
                        Message::Packet(packet) => {
                            let done = sink.push(&packet, clock());
                            on_thread
                                .waiting
                                .fetch_sub(packet.data.len() as u64, Ordering::Relaxed);
                            done
                        }
                        Message::Seal(answer) => sink.seal(clock()).map(|()| {
                            let _ = answer.send(());
                        }),
                    };
                    if let Err(e) = done {
                        on_thread.fail(format!("the ring file could not be written: {e}"));
                        return;
                    }
                }
            })?;
        Ok(Self {
            sender: Some(sender),
            shared,
            thread: Some(thread),
            limit,
        })
    }

    /// Hands `packet` to the writer. Does nothing once the feed failed.
    pub fn push(&self, packet: Packet) {
        if self.shared.failure().is_some() {
            return;
        }
        let length = packet.data.len() as u64;
        let waiting = self.shared.waiting.fetch_add(length, Ordering::Relaxed) + length;
        if waiting > self.limit {
            self.shared.fail(format!(
                "writing the ring file fell {} MB behind",
                self.limit / (1024 * 1024)
            ));
            return;
        }
        if packet.stream == 0 {
            self.shared.pictures.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(sender) = &self.sender {
            let _ = sender.send(Message::Packet(packet));
        }
    }

    /// Why the feed takes nothing any more, if it failed.
    pub fn failure(&self) -> Option<String> {
        self.shared.failure()
    }

    /// How many pictures the feed took so far.
    pub fn pictures(&self) -> u64 {
        self.shared.pictures.load(Ordering::Relaxed)
    }

    /// Has everything pushed so far sealed into the ring, and waits for
    /// that at most `within`.
    pub fn seal(&self, within: Duration) -> Result<(), String> {
        if let Some(why) = self.failure() {
            return Err(why);
        }
        let (answer, sealed) = mpsc::channel();
        self.sender
            .as_ref()
            .and_then(|sender| sender.send(Message::Seal(answer)).ok())
            .ok_or("the ring's writer has stopped")?;
        sealed.recv_timeout(within).map_err(|_| {
            self.failure()
                .unwrap_or_else(|| "the ring file was not written in time".into())
        })
    }
}

impl Drop for Feed {
    /// Ends the thread once it wrote what waits.
    fn drop(&mut self) {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{packets, streams};
    use super::super::{Key, Plan, Ring};
    use super::*;

    const SOON: Duration = Duration::from_secs(10);

    #[test]
    fn what_is_fed_is_in_the_ring_once_sealed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("replay.ring");
        let key = Key::fresh();
        let plan = Plan {
            block: 1024,
            slots: 64,
            seconds: 300,
        };
        let writer = Writer::create(&path, &key, plan, &streams(), 0).unwrap();
        let feed = Feed::start(writer, || 1_800_000_000_000, || {}).unwrap();
        let written = packets(0, 3, 200);

        for packet in &written {
            feed.push(packet.clone());
        }
        feed.seal(SOON).unwrap();

        let (_, read) = Ring::open(&path, &key).unwrap().last(300).unwrap();
        assert_eq!(read.collect::<Vec<_>>(), written);
        assert_eq!(feed.pictures(), 30);
        assert_eq!(feed.failure(), None);
    }

    /// A sink that waits for a word before each packet, or fails.
    struct Slow {
        go: Receiver<()>,
        fails: bool,
    }

    impl Sink for Slow {
        fn push(&mut self, _packet: &Packet, _now: u64) -> io::Result<()> {
            let _ = self.go.recv();
            match self.fails {
                true => Err(io::Error::other("the disk is gone")),
                false => Ok(()),
            }
        }

        fn seal(&mut self, _now: u64) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_feed_that_falls_too_far_behind_fails_and_says_so() {
        let (go, wait) = mpsc::channel();
        let sink = Slow {
            go: wait,
            fails: false,
        };
        // Two megabytes may wait.
        let feed = Feed::with_limit(sink, || 0, || {}, 2 * 1024 * 1024).unwrap();
        let large = packets(0, 1, 1024 * 1024);

        feed.push(large[0].clone());
        feed.push(large[2].clone());
        assert_eq!(feed.failure(), None);
        feed.push(large[4].clone());

        assert_eq!(
            feed.failure().as_deref(),
            Some("writing the ring file fell 2 MB behind")
        );
        assert!(feed.seal(SOON).is_err());
        drop(go);
    }

    #[test]
    fn a_write_that_fails_ends_the_feed_with_its_reason() {
        let (go, wait) = mpsc::channel();
        let sink = Slow {
            go: wait,
            fails: true,
        };
        let feed = Feed::start(sink, || 0, || {}).unwrap();

        feed.push(packets(0, 1, 10)[0].clone());
        go.send(()).unwrap();

        let failed = feed.seal(SOON).unwrap_err();
        assert_eq!(
            failed,
            "the ring file could not be written: the disk is gone"
        );
        assert_eq!(feed.failure(), Some(failed));
    }
}
