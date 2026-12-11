//! Filling a ring: packets go into a block, a full block is sealed into
//! the next slot, and after the last slot the first is written over.
//!
//! A block that is not full is sealed too once its first packet has
//! waited [`Plan::seal_after_ms`], so that a crash loses seconds and not
//! a block's worth at a low bitrate, and whenever [`Writer::seal`] is
//! called, as before a save. A sealed block is never written again: what
//! comes next goes into a new block with a new number.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;

use aes_gcm::Aes256Gcm;

use super::{
    BLOCK, Header, KEY_FLAG, Key, LEAST_BLOCK, PACKET_HEADER, PACKET_MARK, Packet, SLOT_HEADER,
    SlotHeader, Stream, TAG, invalid, seal,
};

/// A block waits at least this long for more packets before it is sealed
/// as it is.
const SEAL_AFTER_AT_LEAST_MS: u64 = 2000;

/// The shape of a ring to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// The size of a slot.
    pub block: u32,
    pub slots: u32,
    /// How many seconds the ring is to keep.
    pub seconds: u32,
}

impl Plan {
    /// The plan for a ring of `size` bytes that keeps `seconds`.
    pub fn of_size(size: u64, seconds: u32) -> Self {
        Self {
            block: BLOCK,
            slots: u32::try_from(size.div_ceil(BLOCK.into()))
                .unwrap_or(u32::MAX)
                .max(2),
            seconds,
        }
    }

    /// How long a block's first packet may wait before the block is
    /// sealed as it is, in milliseconds. Never so short that blocks sealed
    /// by the clock alone would wrap the ring before its seconds are over.
    pub fn seal_after_ms(&self) -> u64 {
        let a_slot =
            u64::from(self.seconds) * 1000 / u64::from(self.slots.saturating_sub(2).max(1));
        a_slot.max(SEAL_AFTER_AT_LEAST_MS)
    }
}

/// Fills a ring file.
pub struct Writer {
    file: File,
    cipher: Aes256Gcm,
    header: Header,
    /// What every block starts with: the streams.
    streams: Vec<u8>,
    /// The number the open block is sealed with.
    number: u64,
    /// The open block: room for its slot header, then what it holds.
    block: Vec<u8>,
    /// Whether the open block holds a packet or a part of one.
    holds_packets: bool,
    /// When the open block got its first packet, in milliseconds.
    opened_at: u64,
    /// How many blocks were sealed.
    sealed: u64,
}

impl Writer {
    /// Makes the ring file at `path`, at its whole size, for `streams`.
    /// The file must not exist. `started` is the time, in seconds since
    /// 1970.
    pub fn create(
        path: &Path,
        key: &Key,
        plan: Plan,
        streams: &[Stream],
        started: u64,
    ) -> io::Result<Self> {
        let streams = serde_json::to_vec(streams).map_err(io::Error::other)?;
        // A block must hold the streams and at least a packet's header and
        // a byte.
        if plan.block < LEAST_BLOCK
            || (plan.block as usize) < SLOT_HEADER + TAG + 8 + streams.len() + PACKET_HEADER + 1
        {
            return Err(invalid("the ring's blocks are too small"));
        }
        let header = Header::fresh(&plan, started);
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(&header.encode())?;
        // The whole size now, so that a full disk shows here and not in
        // the middle of a game.
        file.set_len(header.size())?;
        let mut writer = Self {
            file,
            cipher: key.cipher(),
            header,
            streams,
            number: 1,
            block: Vec::with_capacity(plan.block as usize),
            holds_packets: false,
            opened_at: 0,
            sealed: 0,
        };
        writer.open_block(0);
        Ok(writer)
    }

    /// The ring's whole size on disk.
    pub fn size(&self) -> u64 {
        self.header.size()
    }

    /// How many blocks were sealed so far.
    pub fn sealed(&self) -> u64 {
        self.sealed
    }

    /// Starts the open block: its header's place, how many bytes carry
    /// the last block's packet on, and the streams.
    fn open_block(&mut self, carried: u32) {
        self.block.clear();
        self.block.resize(SLOT_HEADER, 0);
        self.block.extend_from_slice(&carried.to_le_bytes());
        self.block
            .extend_from_slice(&(self.streams.len() as u32).to_le_bytes());
        self.block.extend_from_slice(&self.streams);
        self.holds_packets = false;
    }

    fn room(&self) -> usize {
        self.header.room() + SLOT_HEADER - self.block.len()
    }

    /// Adds `packet`. `now` is the time in milliseconds since 1970.
    pub fn push(&mut self, packet: &Packet, now: u64) -> io::Result<()> {
        let length = u32::try_from(packet.data.len())
            .map_err(|_| invalid("a packet is too large for the ring"))?;
        let waited = self.holds_packets && now.abs_diff(self.opened_at) >= self.plan_seal_after();
        if waited || self.room() < PACKET_HEADER + 1 {
            self.seal_block(now, 0)?;
        }
        if !self.holds_packets {
            self.opened_at = now;
            self.holds_packets = true;
        }
        self.block.push(PACKET_MARK);
        self.block.push(packet.stream);
        self.block.push(if packet.key { KEY_FLAG } else { 0 });
        self.block.extend_from_slice(&packet.pts.to_le_bytes());
        self.block.extend_from_slice(&packet.dts.to_le_bytes());
        self.block.extend_from_slice(&length.to_le_bytes());

        let mut rest = packet.data.as_slice();
        loop {
            let fits = rest.len().min(self.room());
            self.block.extend_from_slice(&rest[..fits]);
            rest = &rest[fits..];
            if rest.is_empty() {
                return Ok(());
            }
            // The packet goes on in the next block.
            self.seal_block(now, rest.len())?;
            self.opened_at = now;
            self.holds_packets = true;
        }
    }

    fn plan_seal_after(&self) -> u64 {
        Plan {
            block: self.header.block,
            slots: self.header.slots,
            seconds: self.header.seconds,
        }
        .seal_after_ms()
    }

    /// Seals what the open block holds into the ring now, if it holds any
    /// packet, so that a reader finds everything pushed so far.
    pub fn seal(&mut self, now: u64) -> io::Result<()> {
        if self.holds_packets {
            self.seal_block(now, 0)?;
        }
        Ok(())
    }

    /// Seals the open block into its slot and opens the next. `left` is
    /// how many bytes of the packet being written are still to come.
    fn seal_block(&mut self, now: u64, left: usize) -> io::Result<()> {
        let header = SlotHeader {
            number: self.number,
            length: (self.block.len() - SLOT_HEADER) as u32,
            sealed_at: now,
        }
        .encode();
        let (plain_header, body) = self.block.split_at_mut(SLOT_HEADER);
        plain_header.copy_from_slice(&header);
        let tag = seal(&self.cipher, &self.header.id, &header, self.number, body)?;
        self.block.extend_from_slice(&tag);

        let at = self.header.offset_of(self.header.slot_of(self.number));
        self.file.seek(SeekFrom::Start(at))?;
        self.file.write_all(&self.block)?;

        self.number += 1;
        self.sealed += 1;
        // What the next block can carry of the packet being written.
        let room = self.header.room() - 8 - self.streams.len();
        self.open_block(left.min(room) as u32);
        Ok(())
    }
}
