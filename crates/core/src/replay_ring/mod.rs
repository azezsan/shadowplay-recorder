//! Instant replay's ring file: the encoded packets of the last minutes,
//! kept on disk in place of memory, unreadable to anyone but the Windows
//! account that made them, and still there after a crash.
//!
//! What is encrypted, with what, where the key lives and what that does
//! and does not protect against is in `docs/apis/replay-ring.md`. In
//! short:
//!
//! - A ring is one preallocated file: a plain header ([`HEADER`] bytes)
//!   and a row of slots of one size. A block of packets is sealed into
//!   the next slot, and after the last slot the first is written over.
//! - Each block is sealed with AES-256-GCM (the `aes-gcm` crate) under a
//!   key made for this ring alone. The block's number is its nonce, and a
//!   block is sealed once, so no nonce is used twice under a key. The
//!   ring's id and the block's plain header are authenticated with it, so
//!   a block that was changed, cut off, moved to another slot or taken
//!   from another ring does not open.
//! - The key is never written as it is. [`KeyGuard`] wraps it for the
//!   Windows account ([`AccountGuard`]), and the wrapped key is kept in a
//!   file beside the ring ([`key_file`]).
//! - Every block starts with what the streams are, so any block that
//!   opens can be turned back into video by itself.
//!
//! [`Writer`] fills a ring, [`Feed`] does so on a thread of its own and
//! counts what waits, and [`Ring`] reads one back: the last seconds, from
//! a key picture on, skipping what does not open. Turning packets into a
//! video file is [`ClipMaker`]'s, which the media area implements.

mod feed;
mod reader;
mod writer;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use aes_gcm::aead::rand_core::RngCore;
use aes_gcm::aead::{AeadInPlace, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub use feed::{BACKLOG_LIMIT, Feed, Sink};
pub use reader::{Packets, Ring};
pub use writer::{Plan, Writer};

/// The size of a slot: a block with its header and its seal.
pub const BLOCK: u32 = 4 * 1024 * 1024;
/// The plain header at the start of a ring file.
pub const HEADER: u64 = 4096;
/// The smallest block a ring may be made of.
pub const LEAST_BLOCK: u32 = 256;

const RING_MAGIC: &[u8; 8] = b"SPRRING1";
const BLOCK_MAGIC: &[u8; 4] = b"SPRB";
const VERSION: u32 = 1;
/// A slot's plain header: magic, the block's number, its length and when
/// it was sealed.
const SLOT_HEADER: usize = 32;
/// AES-GCM's seal.
const TAG: usize = 16;
/// A packet's header inside a block: its mark, stream, flags, the two
/// times and its length.
const PACKET_HEADER: usize = 23;
const PACKET_MARK: u8 = 2;
const KEY_FLAG: u8 = 1;

/// The file a ring's wrapped key is kept in.
pub fn key_file(ring: &Path) -> PathBuf {
    ring.with_extension("key")
}

/// One encoded picture or stretch of sound, as the encoder gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// Which of the ring's streams it belongs to.
    pub stream: u8,
    /// A key picture: one that needs no earlier picture.
    pub key: bool,
    /// When it is shown, in microseconds.
    pub pts: i64,
    /// When it is decoded, in microseconds.
    pub dts: i64,
    pub data: Vec<u8>,
}

/// What one stream of a ring is: enough to write it into a video file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stream {
    pub kind: StreamKind,
    /// The codec's name as OBS gives it: `h264`, `hevc`, `av1`, `aac`.
    pub codec: String,
    /// The codec's own header, as the encoder gave it.
    pub extradata: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamKind {
    Video {
        width: u32,
        height: u32,
        /// Pictures a second, as a fraction.
        fps_num: u32,
        fps_den: u32,
    },
    Sound {
        sample_rate: u32,
        channels: u32,
    },
}

/// Turns packets into a video file without encoding them again. The media
/// area's, so that the core needs no FFmpeg.
pub trait ClipMaker: Send + Sync {
    /// Writes `packets` of `streams` into `file`, an MP4 that does not
    /// exist yet. An error is a sentence without its full stop.
    fn make(
        &self,
        streams: &[Stream],
        packets: &mut dyn Iterator<Item = Packet>,
        file: &Path,
    ) -> Result<(), String>;
}

/// Wraps a ring's key so that only one account of this PC can unwrap it.
pub trait KeyGuard: Send + Sync {
    fn protect(&self, key: &[u8]) -> io::Result<Vec<u8>>;
    fn unprotect(&self, wrapped: &[u8]) -> io::Result<Vec<u8>>;
}

/// The Windows account's guard: Windows's data protection, which ties the
/// wrapped key to the signed-in account. On any other system it refuses,
/// so nothing is ever kept on disk without it.
#[derive(Debug, Clone, Copy, Default)]
pub struct AccountGuard;

impl KeyGuard for AccountGuard {
    fn protect(&self, key: &[u8]) -> io::Result<Vec<u8>> {
        crate::platform::protect_for_account(key)
    }

    fn unprotect(&self, wrapped: &[u8]) -> io::Result<Vec<u8>> {
        crate::platform::unprotect_for_account(wrapped)
    }
}

/// A ring's key. It is wiped from memory when dropped, and nothing prints
/// it.
#[derive(Clone)]
pub struct Key(Zeroizing<[u8; 32]>);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

impl Key {
    /// A new key from the system's random numbers.
    pub fn fresh() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *key);
        Self(key)
    }

    /// Makes a key for the ring at `ring` and keeps it, wrapped by
    /// `guard`, in the ring's key file. Nothing is written when the guard
    /// refuses.
    pub fn fresh_for(ring: &Path, guard: &dyn KeyGuard) -> io::Result<Self> {
        let key = Self::fresh();
        let wrapped = guard.protect(&*key.0)?;
        fs::write(key_file(ring), wrapped)?;
        Ok(key)
    }

    /// The key of the ring at `ring`, unwrapped by `guard`.
    pub fn of(ring: &Path, guard: &dyn KeyGuard) -> io::Result<Self> {
        let wrapped = fs::read(key_file(ring))?;
        let plain = Zeroizing::new(guard.unprotect(&wrapped)?);
        let key: [u8; 32] = plain
            .as_slice()
            .try_into()
            .map_err(|_| invalid("the ring's key has the wrong length"))?;
        Ok(Self(Zeroizing::new(key)))
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new((&*self.0).into())
    }
}

/// What a ring's plain header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The size of a slot.
    pub block: u32,
    pub slots: u32,
    /// How many seconds the ring was made to keep.
    pub seconds: u32,
    /// When it was made, in seconds since 1970.
    pub started: u64,
    id: [u8; 16],
}

impl Header {
    fn fresh(plan: &Plan, started: u64) -> Self {
        let mut id = [0u8; 16];
        OsRng.fill_bytes(&mut id);
        Self {
            block: plan.block,
            slots: plan.slots,
            seconds: plan.seconds,
            started,
            id,
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER as usize);
        bytes.extend_from_slice(RING_MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&self.block.to_le_bytes());
        bytes.extend_from_slice(&self.slots.to_le_bytes());
        bytes.extend_from_slice(&self.seconds.to_le_bytes());
        bytes.extend_from_slice(&self.started.to_le_bytes());
        bytes.extend_from_slice(&self.id);
        bytes.resize(HEADER as usize, 0);
        bytes
    }

    fn decode(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() < 48 || &bytes[..8] != RING_MAGIC {
            return Err(invalid("this is not a ring file"));
        }
        if u32_at(bytes, 8) != VERSION {
            return Err(invalid("the ring file is of another version"));
        }
        let header = Self {
            block: u32_at(bytes, 12),
            slots: u32_at(bytes, 16),
            seconds: u32_at(bytes, 20),
            started: u64_at(bytes, 24),
            id: bytes[32..48].try_into().expect("16 bytes"),
        };
        if header.block < LEAST_BLOCK || header.slots == 0 {
            return Err(invalid("the ring file's header makes no sense"));
        }
        Ok(header)
    }

    /// How many bytes of packets and their headers a block holds.
    fn room(&self) -> usize {
        self.block as usize - SLOT_HEADER - TAG
    }

    fn slot_of(&self, number: u64) -> u64 {
        (number - 1) % u64::from(self.slots)
    }

    fn offset_of(&self, slot: u64) -> u64 {
        HEADER + slot * u64::from(self.block)
    }

    /// The ring file's whole size.
    pub fn size(&self) -> u64 {
        self.offset_of(self.slots.into())
    }
}

/// A slot's plain header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SlotHeader {
    /// The block's number, counted from 1 for the life of the ring.
    number: u64,
    /// How many bytes the block holds before sealing.
    length: u32,
    /// When it was sealed, in milliseconds since 1970.
    sealed_at: u64,
}

impl SlotHeader {
    fn encode(&self) -> [u8; SLOT_HEADER] {
        let mut bytes = [0u8; SLOT_HEADER];
        bytes[..4].copy_from_slice(BLOCK_MAGIC);
        bytes[4..12].copy_from_slice(&self.number.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.length.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.sealed_at.to_le_bytes());
        bytes
    }

    /// `None` for a slot that was never written or does not look like one.
    fn decode(bytes: &[u8; SLOT_HEADER]) -> Option<Self> {
        if &bytes[..4] != BLOCK_MAGIC || bytes[24..].iter().any(|byte| *byte != 0) {
            return None;
        }
        let header = Self {
            number: u64_at(bytes, 4),
            length: u32_at(bytes, 12),
            sealed_at: u64_at(bytes, 16),
        };
        (header.number > 0).then_some(header)
    }
}

/// A block's nonce: its number. A block is sealed once and numbers only
/// go up, so a key never sees a nonce twice.
fn nonce(number: u64) -> Nonce<aes_gcm::aead::consts::U12> {
    let mut nonce = [0u8; 12];
    nonce[..8].copy_from_slice(&number.to_le_bytes());
    nonce.into()
}

/// What is authenticated beside a block: the ring it is of and its plain
/// header.
fn beside(id: &[u8; 16], header: &[u8; SLOT_HEADER]) -> [u8; 16 + SLOT_HEADER] {
    let mut bytes = [0u8; 16 + SLOT_HEADER];
    bytes[..16].copy_from_slice(id);
    bytes[16..].copy_from_slice(header);
    bytes
}

/// Seals `block` in place and returns its seal.
fn seal(
    cipher: &Aes256Gcm,
    id: &[u8; 16],
    header: &[u8; SLOT_HEADER],
    number: u64,
    block: &mut [u8],
) -> io::Result<Tag> {
    cipher
        .encrypt_in_place_detached(&nonce(number), &beside(id, header), block)
        .map_err(|_| invalid("the block could not be sealed"))
}

/// Opens `block` in place. False when it is not what was sealed.
fn open(
    cipher: &Aes256Gcm,
    id: &[u8; 16],
    header: &[u8; SLOT_HEADER],
    number: u64,
    block: &mut [u8],
    tag: &[u8],
) -> bool {
    cipher
        .decrypt_in_place_detached(
            &nonce(number),
            &beside(id, header),
            block,
            Tag::from_slice(tag),
        )
        .is_ok()
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"))
}

fn i64_at(bytes: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"))
}

pub mod testing {
    //! Made-up packets and a guard for tests. The guard protects nothing.

    use super::*;

    /// A guard for tests: it marks the key and flips its bits, which
    /// protects nothing. `refusing` makes one that fails as a PC without
    /// Windows's data protection does.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct FakeGuard {
        pub refuses: bool,
    }

    const MARK: &[u8] = b"fake-guard:";

    impl KeyGuard for FakeGuard {
        fn protect(&self, key: &[u8]) -> io::Result<Vec<u8>> {
            if self.refuses {
                return Err(io::Error::other("this guard refuses"));
            }
            let mut wrapped = MARK.to_vec();
            wrapped.extend(key.iter().map(|byte| !byte));
            Ok(wrapped)
        }

        fn unprotect(&self, wrapped: &[u8]) -> io::Result<Vec<u8>> {
            match wrapped.strip_prefix(MARK) {
                Some(key) if !self.refuses => Ok(key.iter().map(|byte| !byte).collect()),
                _ => Err(io::Error::other("this guard refuses")),
            }
        }
    }

    /// The streams of a made-up video: one picture stream at 1920×1080
    /// and 60 pictures a second, and one sound stream.
    pub fn streams() -> Vec<Stream> {
        vec![
            Stream {
                kind: StreamKind::Video {
                    width: 1920,
                    height: 1080,
                    fps_num: 60,
                    fps_den: 1,
                },
                codec: "h264".into(),
                extradata: vec![0, 0, 0, 1, 0x67, 0x42],
            },
            Stream {
                kind: StreamKind::Sound {
                    sample_rate: 48_000,
                    channels: 2,
                },
                codec: "aac".into(),
                extradata: vec![0x11, 0x90],
            },
        ]
    }

    /// Made-up packets for `seconds` of [`streams`], from `from_second`
    /// on: ten pictures a second of `picture_bytes` each, the first of
    /// each second a key picture, and after each picture one packet of
    /// sound. Each packet's bytes say which packet it is, so that one read
    /// back wrong shows.
    pub fn packets(from_second: u32, seconds: u32, picture_bytes: usize) -> Vec<Packet> {
        let mut packets = Vec::new();
        for n in from_second * 10..(from_second + seconds) * 10 {
            let time = i64::from(n) * 100_000;
            let fill = |length: usize, salt: u32| -> Vec<u8> {
                (0..length)
                    .map(|i| (n.wrapping_mul(31).wrapping_add(salt) as usize + i) as u8)
                    .collect()
            };
            packets.push(Packet {
                stream: 0,
                key: n % 10 == 0,
                pts: time,
                dts: time,
                data: fill(picture_bytes, 0),
            });
            packets.push(Packet {
                stream: 1,
                key: true,
                pts: time,
                dts: time,
                data: fill(24, 7),
            });
        }
        packets
    }

    /// A clip maker for tests: the "video" it writes is one line for each
    /// stream and one for each packet, so a test reads what went in.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct ListingMaker {
        pub fails: bool,
    }

    impl ClipMaker for ListingMaker {
        fn make(
            &self,
            streams: &[Stream],
            packets: &mut dyn Iterator<Item = Packet>,
            file: &Path,
        ) -> Result<(), String> {
            if self.fails {
                return Err("the maker failed".into());
            }
            let mut text = String::new();
            for stream in streams {
                text.push_str(&format!("stream {}\n", stream.codec));
            }
            for packet in packets {
                text.push_str(&format!(
                    "{} {} {}{}\n",
                    packet.stream,
                    packet.dts,
                    packet.data.len(),
                    if packet.key { " key" } else { "" }
                ));
            }
            fs::write(file, text).map_err(|e| e.to_string())
        }
    }
}

/// Writes the last `seconds` of the ring at `ring` into the video `file`:
/// the ring's key is unwrapped by `guard`, and `maker` writes the packets.
/// `None` takes all the ring was made to keep. An error is a sentence without
/// its full stop, and may leave a part of `file`.
pub fn clip(
    ring: &Path,
    seconds: Option<u32>,
    guard: &dyn KeyGuard,
    maker: &dyn ClipMaker,
    file: &Path,
) -> Result<(), String> {
    let key = Key::of(ring, guard).map_err(|e| format!("the ring's key cannot be used: {e}"))?;
    let ring = Ring::open(ring, &key).map_err(|e| format!("the ring file cannot be read: {e}"))?;
    let seconds = seconds.unwrap_or(ring.header().seconds);
    let (streams, mut packets) = ring
        .last(seconds)
        .map_err(|e| format!("the ring file cannot be read: {e}"))?;
    maker.make(&streams, &mut packets, file)
}
