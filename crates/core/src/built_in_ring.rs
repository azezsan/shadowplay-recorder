//! The built-in recorder's part in keeping instant replay on disk (#82).
//! The rules are `replay_disk`'s, the ring file is `replay_ring`'s; here
//! they meet the recorder process.
//!
//! - When the setting says disk, the recorder process is asked to keep
//!   instant replay in a ring file the app names: in the place
//!   `replay_disk::choose` picks, of `replay_disk::ring_size`. The process
//!   makes the file and its key.
//! - No place, a ring the process could not make, a write that failed and
//!   writing that fell too far behind all end the same way: the reason is
//!   logged, instant replay is asked for again in memory, and stays there
//!   until the app is started again or the setting is changed. The notice
//!   says so meanwhile.
//! - A save has the process seal what it holds into the ring; then a
//!   thread of the app's reads the last seconds out of the ring and the
//!   clip maker writes them into the clip.
//! - A ring is removed as soon as nothing uses it: when instant replay is
//!   stopped or started afresh, and when the app ends. A ring whose
//!   process or app died is left, found at the next look
//!   ([`BuiltInRecorder::leftover_replays`]) and either turned into a clip
//!   or removed, as the engine decides.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use super::{BuiltInRecorder, Pc, ProcessLink, Replay};
use crate::recorder::LeftoverReplay;
use crate::recorder_process::protocol::{Command, RingAsk};
use crate::replay_disk::{self, RingPc};
use crate::replay_ring::{self, ClipMaker, Key, KeyGuard, Ring};

/// What keeping instant replay on disk takes from outside the core.
pub struct Disk {
    /// Where a ring may live.
    pub pc: Box<dyn RingPc>,
    /// What unwraps a ring's key.
    pub guard: Arc<dyn KeyGuard>,
    /// What writes a ring's packets into a video.
    pub maker: Arc<dyn ClipMaker>,
}

/// A save waiting for the process to seal its ring.
struct Sealing {
    file: PathBuf,
    seconds: u32,
}

/// How a thread reading a ring into a video went.
type Reading = Receiver<Result<(), String>>;

/// A leftover ring being turned into a clip.
struct Recovering {
    ring: PathBuf,
    file: PathBuf,
    reading: Reading,
}

#[derive(Default)]
pub(super) struct OnDisk {
    disk: Option<Disk>,
    /// The setting says disk.
    wanted: bool,
    /// The ring the recorder process was last asked to keep in.
    ring: Option<PathBuf>,
    /// Why instant replay is in memory though the setting says disk.
    failed: Option<String>,
    sealing: Option<Sealing>,
    /// The clip being read out of the ring.
    reading: Option<Reading>,
    /// Rings whose process died, not looked at yet.
    left: Vec<PathBuf>,
    /// The folders were looked through for rings an earlier run left.
    looked: bool,
    recovering: Option<Recovering>,
}

/// Reads the last `seconds` of `ring` into `file` on a thread.
fn read_on_a_thread(disk: &Disk, ring: PathBuf, seconds: Option<u32>, file: PathBuf) -> Reading {
    let (done, reading) = mpsc::channel();
    let (guard, maker) = (disk.guard.clone(), disk.maker.clone());
    let spawned = std::thread::Builder::new()
        .name("replay-clip".into())
        .spawn({
            let done = done.clone();
            move || {
                crate::platform::lower_thread_priority();
                let made = replay_ring::clip(&ring, seconds, guard.as_ref(), maker.as_ref(), &file);
                let _ = done.send(made);
            }
        });
    if let Err(e) = spawned {
        let _ = done.send(Err(format!("no thread could be started: {e}")));
    }
    reading
}

/// How a reading went, once it is over.
fn finished(reading: &Reading) -> Option<Result<(), String>> {
    match reading.try_recv() {
        Ok(made) => Some(made),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("the thread reading the ring ended".into())),
    }
}

impl<L: ProcessLink, P: Pc> BuiltInRecorder<L, P> {
    /// Lets instant replay be kept on disk. Without this it is always in
    /// memory.
    pub fn keep_replay_on_disk(&mut self, disk: Disk) {
        self.on_disk.disk = Some(disk);
    }

    /// Whether instant replay is in memory though the setting says disk.
    pub(super) fn replay_fell_back(&self) -> bool {
        self.on_disk.wanted && self.on_disk.failed.is_some() && self.replay_wanted.is_some()
    }

    /// Takes the setting. A change starts instant replay afresh, and is a
    /// new try after a ring failed.
    pub(super) fn choose_kept_in(&mut self, kept_in: replay_disk::KeptIn) {
        let wanted = kept_in == replay_disk::KeptIn::Disk;
        if wanted == self.on_disk.wanted {
            return;
        }
        self.on_disk.wanted = wanted;
        self.on_disk.failed = None;
        if !matches!(self.replay, Replay::Idle { .. }) {
            if self.link.send(&Command::Replay { keep: None }).is_ok() {
                self.replay_stops_awaited += 1;
            }
            self.replay_ended(Duration::ZERO);
        }
        self.forget_ring();
    }

    /// Instant replay cannot be kept on disk in this run of the app.
    fn ring_trouble(&mut self, why: String) {
        log::warn!(
            "instant replay is kept in memory: {}",
            why.trim_end_matches('.')
        );
        self.on_disk.failed = Some(why);
    }

    /// The ring file to ask the recorder process for, to keep `seconds`
    /// at up to `kbps`. `None` keeps in memory.
    pub(super) fn ring_ask(&mut self, kbps: u32, seconds: u32) -> Option<RingAsk> {
        self.forget_ring();
        if !self.on_disk.wanted || self.on_disk.failed.is_some() {
            return None;
        }
        let disk = self.on_disk.disk.as_ref()?;
        let size = replay_disk::ring_size(kbps, seconds);
        let megabytes = u32::try_from(size.div_ceil(1024 * 1024)).unwrap_or(u32::MAX);
        let places = disk.pc.places(&self.folder);
        let Some(place) = replay_disk::choose(&places, size) else {
            self.ring_trouble(format!(
                "no disk outside the recordings folder and cloud folders has the {megabytes} MB \
                 its file takes and a gigabyte to spare"
            ));
            return None;
        };
        if let Err(e) = disk.pc.prepare(&place.folder) {
            self.ring_trouble(format!("the folder for its file could not be made: {e}"));
            return None;
        }
        let file = replay_disk::new_ring(&place.folder, self.pc.wall());
        log::info!(
            "instant replay is kept on disk, encrypted, in a file of {megabytes} MB{}",
            match place.ssd {
                Some(true) => " on an SSD",
                _ => "",
            }
        );
        self.on_disk.ring = Some(file.clone());
        Some(RingAsk { file, megabytes })
    }

    /// Whether instant replay is kept in a ring now.
    pub(super) fn in_a_ring(&self) -> bool {
        self.on_disk.ring.is_some()
    }

    /// Removes the ring in use, which nothing uses any more.
    pub(super) fn forget_ring(&mut self) {
        if let Some(ring) = self.on_disk.ring.take() {
            replay_disk::remove_ring(&ring);
        }
        self.on_disk.sealing = None;
    }

    /// The recorder process died with a ring: what the ring holds is
    /// looked at as an earlier run's would be.
    pub(super) fn ring_lost_its_process(&mut self) {
        if let Some(ring) = self.on_disk.ring.take() {
            self.on_disk.left.push(ring);
        }
        self.on_disk.sealing = None;
    }

    /// The process says its ring failed: instant replay is asked for again
    /// at once, in memory.
    pub(super) fn hear_ring_failed(&mut self, reason: String) {
        self.forget_ring();
        self.ring_trouble(reason);
        if self.clip.take().is_some() && self.on_disk.reading.is_none() {
            self.clip_done = Some(Err(
                "Instant replay's file failed before the clip was read from it.".into(),
            ));
        }
        if !matches!(self.replay, Replay::Idle { .. }) {
            self.replay_ended(self.now);
        }
    }

    /// The process sealed its ring: the clip is read out of it.
    pub(super) fn hear_ring_sealed(&mut self) {
        let (Some(sealing), Some(ring), Some(disk)) = (
            self.on_disk.sealing.take(),
            self.on_disk.ring.clone(),
            self.on_disk.disk.as_ref(),
        ) else {
            return;
        };
        let reading = read_on_a_thread(disk, ring, Some(sealing.seconds), sealing.file);
        self.on_disk.reading = Some(reading);
    }

    /// Begins a save out of the ring: the process is told to seal it.
    pub(super) fn save_from_ring(&mut self, file: &Path, quick: bool) -> Result<(), String> {
        let lengths = self.replay_wanted.ok_or("Instant replay is off.")?;
        let seconds = match quick {
            true => lengths.quick_seconds.ok_or("The quick clip is not kept.")?,
            false => lengths.seconds,
        };
        self.link
            .send(&Command::SealReplay)
            .map_err(|_| "The recorder process is not running.".to_string())?;
        self.on_disk.sealing = Some(Sealing {
            file: file.to_path_buf(),
            seconds,
        });
        Ok(())
    }

    /// Looks at the clip being read out of the ring, and settles it once
    /// it is over.
    pub(super) fn look_at_the_reading(&mut self) {
        let Some(made) = self.on_disk.reading.as_ref().and_then(finished) else {
            return;
        };
        self.on_disk.reading = None;
        let Some(clip) = self.clip.take() else {
            return;
        };
        self.clip_done = Some(match made {
            Ok(()) => Ok(clip.file),
            Err(why) => {
                let _ = std::fs::remove_file(&clip.file);
                Err(format!("The clip could not be written: {why}."))
            }
        });
        if matches!(self.clip_done, Some(Ok(_))) {
            self.clip_saved();
        }
    }

    /// The rings nothing uses that hold something: an earlier run's,
    /// found once, and those of recorder processes that died since. A
    /// ring that cannot be read is removed here.
    pub(super) fn leftover_rings(&mut self) -> Vec<LeftoverReplay> {
        let Some(disk) = &self.on_disk.disk else {
            return Vec::new();
        };
        let mut rings = std::mem::take(&mut self.on_disk.left);
        if !std::mem::replace(&mut self.on_disk.looked, true) {
            let folders = disk.pc.folders();
            replay_disk::remove_stray_keys(&folders);
            rings.extend(replay_disk::rings_in(&folders));
        }
        let in_use = |ring: &PathBuf| {
            self.on_disk.ring.as_ref() == Some(ring)
                || self
                    .on_disk
                    .recovering
                    .as_ref()
                    .is_some_and(|r| &r.ring == ring)
        };
        rings
            .into_iter()
            .filter(|ring| !in_use(ring))
            .filter_map(|ring| {
                let read = Key::of(&ring, disk.guard.as_ref())
                    .and_then(|key| Ring::open(&ring, &key))
                    .ok()
                    .and_then(|mut opened| {
                        Some(LeftoverReplay {
                            stopped_at: opened.stopped_at()? / 1000,
                            seconds: opened.header().seconds,
                            ring: ring.clone(),
                        })
                    });
                if read.is_none() {
                    log::info!("an instant replay file left from before holds nothing; removed");
                    replay_disk::remove_ring(&ring);
                }
                read
            })
            .collect()
    }

    /// Begins turning a leftover ring into the video `file`. One at a
    /// time: asked while another is read, the ring is left for the next
    /// start of the app.
    pub(super) fn recover_ring(&mut self, leftover: &LeftoverReplay, file: &Path) {
        let Some(disk) = &self.on_disk.disk else {
            return;
        };
        if self.on_disk.recovering.is_some() {
            return;
        }
        self.on_disk.recovering = Some(Recovering {
            ring: leftover.ring.clone(),
            file: file.to_path_buf(),
            reading: read_on_a_thread(disk, leftover.ring.clone(), None, file.to_path_buf()),
        });
    }

    /// How the recovery went, once it is over. The ring is removed either
    /// way: one that failed once fails again.
    pub(super) fn recovered_ring(&mut self) -> Option<Result<PathBuf, String>> {
        let made = finished(&self.on_disk.recovering.as_ref()?.reading)?;
        let recovering = self.on_disk.recovering.take()?;
        replay_disk::remove_ring(&recovering.ring);
        Some(match made {
            Ok(()) => Ok(recovering.file),
            Err(why) => {
                let _ = std::fs::remove_file(&recovering.file);
                Err(format!("{why}."))
            }
        })
    }
}

impl<L: ProcessLink, P: Pc> Drop for BuiltInRecorder<L, P> {
    /// The app is ending in good order: its ring is not needed again. One
    /// left by a crash is not removed, since nothing runs here then.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.forget_ring();
        }
    }
}
