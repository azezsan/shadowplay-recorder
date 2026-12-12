//! Instant replay on disk (#82), as far as the app goes: what the core's
//! recorder and engine are given so that instant replay can be kept in a
//! ring file, read back into a clip, and recovered after a crash.
//!
//! - [`MediaClips`] writes a ring's packets into an MP4 with the media
//!   area, without encoding again.
//! - [`allow`] hands the recorder the real PC's places for a ring, the
//!   Windows account's guard for its key, and [`MediaClips`].
//! - [`journal`] is where the engine notes the game in front.
//!
//! The ring's key never passes through here: the recorder process makes
//! it and the core unwraps it. Nothing of it is logged or saved.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use recorder_core::built_in::{BuiltInRecorder, Pc, ProcessLink, ReplayDisk};
use recorder_core::cloud;
use recorder_core::replay_disk::ThisPc;
use recorder_core::replay_ring::{AccountGuard, ClipMaker, Packet, Stream, StreamKind};
use recorder_media::packets::{self, Track, TrackKind};

/// The file the game in front is noted in, inside the app's local data
/// folder.
const JOURNAL: &str = "replay-journal.json";

/// Where the engine notes the game in front.
pub fn journal(data_folder: &Path) -> PathBuf {
    data_folder.join(JOURNAL)
}

/// Lets `recorder` keep instant replay on disk on this PC.
pub fn allow<L: ProcessLink, P: Pc>(
    recorder: &mut BuiltInRecorder<L, P>,
    data_folder: &Path,
    cloud: Arc<dyn cloud::Pc>,
) {
    recorder.keep_replay_on_disk(ReplayDisk {
        pc: Box::new(ThisPc {
            local_data: data_folder.to_path_buf(),
            cloud,
        }),
        guard: Arc::new(AccountGuard),
        maker: Arc::new(MediaClips),
    });
}

/// Writes a ring's packets into an MP4 with FFmpeg.
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaClips;

impl ClipMaker for MediaClips {
    fn make(
        &self,
        streams: &[Stream],
        packets: &mut dyn Iterator<Item = Packet>,
        file: &Path,
    ) -> Result<(), String> {
        let tracks: Vec<Track> = streams
            .iter()
            .map(|stream| Track {
                kind: match stream.kind {
                    StreamKind::Video {
                        width,
                        height,
                        fps_num,
                        fps_den,
                    } => TrackKind::Picture {
                        width,
                        height,
                        fps_num,
                        fps_den,
                    },
                    StreamKind::Sound {
                        sample_rate,
                        channels,
                    } => TrackKind::Sound {
                        sample_rate,
                        channels,
                    },
                },
                codec: stream.codec.clone(),
                extradata: stream.extradata.clone(),
            })
            .collect();
        let mut packets = packets.map(|packet| packets::Packet {
            track: usize::from(packet.stream),
            key: packet.key,
            pts: packet.pts,
            dts: packet.dts,
            data: packet.data,
        });
        packets::write(&tracks, &mut packets, file).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use recorder_core::replay_ring::testing::FakeGuard;
    use recorder_core::replay_ring::{self, Key, Plan, Writer};
    use recorder_media::testing::{TestCodec, TestVideo};

    use super::*;

    /// The packets of a made video as the recorder's encoders would give
    /// them, written into a ring in `folder` behind the fake guard.
    /// Returns the ring and how many packets went in.
    pub(crate) fn ring_of_a_video(folder: &Path, seconds: u32) -> (PathBuf, usize) {
        let video = TestVideo {
            seconds,
            sound_tracks: 2,
            ..TestVideo::new(TestCodec::H264)
        }
        .make();
        let (tracks, packets) = packets::read(video.path()).unwrap();
        let streams: Vec<Stream> = tracks
            .into_iter()
            .map(|track| Stream {
                kind: match track.kind {
                    TrackKind::Picture {
                        width,
                        height,
                        fps_num,
                        fps_den,
                    } => StreamKind::Video {
                        width,
                        height,
                        fps_num,
                        fps_den,
                    },
                    TrackKind::Sound {
                        sample_rate,
                        channels,
                    } => StreamKind::Sound {
                        sample_rate,
                        channels,
                    },
                },
                codec: track.codec,
                extradata: track.extradata,
            })
            .collect();
        let ring = folder.join("replay-1-0.ring");
        let key = Key::fresh_for(&ring, &FakeGuard::default()).unwrap();
        // Small blocks, so that the video spans many of them.
        let plan = Plan {
            block: 8 * 1024,
            slots: 512,
            seconds: 300,
        };
        let mut writer = Writer::create(&ring, &key, plan, &streams, 1_800_000_000).unwrap();
        for packet in &packets {
            let now = 1_800_000_000_000 + (packet.dts.max(0) / 1000) as u64;
            let packet = Packet {
                stream: packet.track as u8,
                key: packet.key,
                pts: packet.pts,
                dts: packet.dts,
                data: packet.data.clone(),
            };
            writer.push(&packet, now).unwrap();
        }
        writer
            .seal(1_800_000_000_000 + u64::from(seconds) * 1000)
            .unwrap();
        (ring, packets.len())
    }

    #[test]
    fn a_ring_of_real_packets_becomes_a_clip_that_plays() {
        let folder = tempfile::TempDir::new().unwrap();
        let (ring, _) = ring_of_a_video(folder.path(), 3);
        let clip = folder.path().join("clip.mp4");

        replay_ring::clip(&ring, None, &FakeGuard::default(), &MediaClips, &clip).unwrap();

        let media = recorder_media::open(&clip).unwrap();
        let facts = media.facts();
        let picture = facts.picture.as_ref().expect("a picture");
        assert_eq!((picture.width, picture.height), (320, 240));
        assert_eq!(facts.sound_tracks.len(), 2);
        assert!(
            (facts.length.as_secs_f64() - 3.).abs() < 0.2,
            "{:?}",
            facts.length
        );
        // It decodes.
        assert!(media.still(std::time::Duration::from_secs(1), 320).is_ok());
    }

    #[test]
    fn a_ring_cut_off_mid_write_still_becomes_a_clip() {
        use std::io::{Seek, SeekFrom, Write};

        let folder = tempfile::TempDir::new().unwrap();
        let (ring, _) = ring_of_a_video(folder.path(), 3);
        // The crash came while the last block was written: its end is
        // not what was sealed.
        let length = std::fs::metadata(&ring).unwrap().len();
        let mut file = std::fs::OpenOptions::new().write(true).open(&ring).unwrap();
        let blocks = (0..512u64)
            .rev()
            .find(|slot| {
                let mut head = [0u8; 4];
                use std::io::Read;
                let mut read = std::fs::File::open(&ring).unwrap();
                read.seek(SeekFrom::Start(4096 + slot * 8 * 1024)).unwrap();
                read.read_exact(&mut head).unwrap();
                &head == b"SPRB"
            })
            .expect("a block");
        assert!(4096 + (blocks + 1) * 8 * 1024 <= length);
        file.seek(SeekFrom::Start(4096 + blocks * 8 * 1024 + 64))
            .unwrap();
        file.write_all(&[0xAB; 32]).unwrap();
        drop(file);
        let clip = folder.path().join("clip.mp4");

        replay_ring::clip(&ring, None, &FakeGuard::default(), &MediaClips, &clip).unwrap();

        let media = recorder_media::open(&clip).unwrap();
        let length = media.facts().length.as_secs_f64();
        assert!(length > 1.5 && length <= 3.1, "{length}");
        assert!(media.still(std::time::Duration::from_secs(1), 320).is_ok());
    }

    #[test]
    fn a_ring_whose_key_cannot_be_unwrapped_gives_no_clip_and_no_file() {
        let folder = tempfile::TempDir::new().unwrap();
        let (ring, _) = ring_of_a_video(folder.path(), 2);
        let clip = folder.path().join("clip.mp4");

        let failed = replay_ring::clip(
            &ring,
            None,
            &FakeGuard { refuses: true },
            &MediaClips,
            &clip,
        );

        assert_eq!(
            failed,
            Err("the ring's key cannot be used: this guard refuses".into())
        );
        assert!(!clip.exists());
    }
}
