//! Reading a ring back: the packets of its last seconds, oldest first.
//!
//! A ring may be read while it is written, and after a crash that cut a
//! block off. Either way a block that does not open is passed over: what
//! is read starts again at the next key picture after it. Nothing a ring
//! holds is trusted before its block opened, and what an opened block
//! says is still checked, so a ring someone tampered with gives an error
//! or fewer packets, never a wrong read.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use aes_gcm::Aes256Gcm;

use super::{
    HEADER, Header, KEY_FLAG, Key, PACKET_HEADER, PACKET_MARK, Packet, SLOT_HEADER, SlotHeader,
    Stream, StreamKind, TAG, i64_at, invalid, open, u32_at,
};

/// How much before the asked-for seconds a clip may start, so that it
/// starts on a key picture and is not shorter than asked.
const KEY_PICTURE_WITHIN: i64 = 1_000_000;
/// How much earlier than the asked-for seconds reading starts, by the
/// times blocks were sealed at, in milliseconds.
const READ_FROM_BEFORE_MS: u64 = 2000;

/// A ring file opened for reading.
pub struct Ring {
    file: File,
    cipher: Aes256Gcm,
    header: Header,
    /// The slots that hold a block, by the block's number.
    blocks: Vec<SlotHeader>,
}

/// A block that opened: its streams and the bytes after them.
struct Opened {
    streams: Vec<Stream>,
    /// How many of `rest`'s first bytes carry the block before's packet
    /// on.
    carried: usize,
    rest: Vec<u8>,
}

impl Ring {
    /// Opens the ring at `path` with its key.
    pub fn open(path: &Path, key: &Key) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut bytes = vec![0u8; HEADER as usize];
        file.read_exact(&mut bytes)?;
        let header = Header::decode(&bytes)?;
        let length = file.metadata()?.len();

        let mut blocks = Vec::new();
        for slot in 0..u64::from(header.slots) {
            let at = header.offset_of(slot);
            // A file shorter than its header says holds fewer slots.
            if at + u64::from(header.block) > length {
                break;
            }
            let mut plain = [0u8; SLOT_HEADER];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut plain)?;
            if let Some(block) = SlotHeader::decode(&plain)
                && header.slot_of(block.number) == slot
                && block.length as usize <= header.room()
            {
                blocks.push(block);
            }
        }
        blocks.sort_by_key(|block| block.number);
        Ok(Self {
            file,
            cipher: key.cipher(),
            header,
            blocks,
        })
    }

    pub fn header(&self) -> Header {
        self.header
    }

    /// Reads and opens `block`. `None` when it is not what was sealed, or
    /// cannot be read.
    fn opened(&mut self, block: SlotHeader) -> Option<Opened> {
        let at = self.header.offset_of(self.header.slot_of(block.number));
        let mut bytes = vec![0u8; SLOT_HEADER + block.length as usize + TAG];
        self.file.seek(SeekFrom::Start(at)).ok()?;
        self.file.read_exact(&mut bytes).ok()?;
        let (plain, sealed) = bytes.split_at_mut(SLOT_HEADER);
        let plain: &[u8; SLOT_HEADER] = (&*plain).try_into().ok()?;
        // The slot may have been written over since the ring was opened.
        if SlotHeader::decode(plain) != Some(block) {
            return None;
        }
        let (body, tag) = sealed.split_at_mut(block.length as usize);
        if !open(
            &self.cipher,
            &self.header.id,
            plain,
            block.number,
            body,
            tag,
        ) {
            return None;
        }
        if body.len() < 8 {
            return None;
        }
        let carried = u32_at(body, 0) as usize;
        let streams_length = u32_at(body, 4) as usize;
        let streams_end = 8usize.checked_add(streams_length)?;
        let streams = serde_json::from_slice(body.get(8..streams_end)?).ok()?;
        let rest = body[streams_end..].to_vec();
        (carried <= rest.len()).then_some(Opened {
            streams,
            carried,
            rest,
        })
    }

    /// The newest block that opens, with the index of its place among the
    /// blocks. Blocks after it are dropped: they were cut off.
    fn newest(&mut self) -> Option<(usize, Opened)> {
        while let Some(block) = self.blocks.last().copied() {
            if let Some(opened) = self.opened(block) {
                return Some((self.blocks.len() - 1, opened));
            }
            self.blocks.pop();
        }
        None
    }

    /// When the ring was last written to, in milliseconds since 1970:
    /// when its newest block that opens was sealed. `None` for a ring
    /// that holds nothing readable.
    pub fn stopped_at(&mut self) -> Option<u64> {
        let (index, _) = self.newest()?;
        Some(self.blocks[index].sealed_at)
    }

    /// The ring's streams and the packets of its last `seconds`, oldest
    /// first, from a key picture on.
    pub fn last(mut self, seconds: u32) -> io::Result<(Vec<Stream>, Packets)> {
        let Some((newest, opened)) = self.newest() else {
            return Err(invalid("the ring holds nothing that can be read"));
        };
        let end = newest_time(&opened).or_else(|| {
            // A block that only carries a large packet on: the one before
            // it tells the time.
            let before = *self.blocks.get(newest.checked_sub(1)?)?;
            newest_time(&self.opened(before)?)
        });
        let from = end.map(|end| end - i64::from(seconds) * 1_000_000 - KEY_PICTURE_WITHIN);

        let sealed_at = self.blocks[newest].sealed_at;
        let read_from = sealed_at.saturating_sub(u64::from(seconds) * 1000 + READ_FROM_BEFORE_MS);
        // Back from the newest to the last block sealed before the seconds
        // began. A clock that was set back on the way means the times
        // cannot be gone by, and reading starts at the oldest.
        let mut first = newest;
        while first > 0 && self.blocks[first].sealed_at > read_from {
            if self.blocks[first - 1].sealed_at > self.blocks[first].sealed_at {
                first = 0;
                break;
            }
            first -= 1;
        }
        let has_video = opened
            .streams
            .iter()
            .any(|stream| matches!(stream.kind, StreamKind::Video { .. }));
        let streams = opened.streams.clone();
        let blocks = self.blocks[first..=newest].to_vec();
        Ok((
            streams,
            Packets {
                ring: self,
                blocks: blocks.into_iter(),
                from,
                video: has_video.then(|| video_streams(&opened.streams)),
                started: false,
                last_number: None,
                partial: None,
                ready: std::collections::VecDeque::new(),
            },
        ))
    }
}

/// Which streams are pictures.
fn video_streams(streams: &[Stream]) -> Vec<bool> {
    streams
        .iter()
        .map(|stream| matches!(stream.kind, StreamKind::Video { .. }))
        .collect()
}

/// The latest decode time among the packets that start in `opened`.
fn newest_time(opened: &Opened) -> Option<i64> {
    let mut at = opened.carried;
    let mut newest = None;
    while let Some(header) = opened.rest.get(at..at + PACKET_HEADER) {
        if header[0] != PACKET_MARK {
            break;
        }
        let dts = i64_at(header, 11);
        newest = Some(newest.map_or(dts, |newest: i64| newest.max(dts)));
        at = at
            .saturating_add(PACKET_HEADER)
            .saturating_add(u32_at(header, 19) as usize);
    }
    newest
}

/// A packet whose bytes go on in the next block.
struct Partial {
    packet: Packet,
    length: usize,
}

/// The packets of a ring's last seconds. See [`Ring::last`].
pub struct Packets {
    ring: Ring,
    blocks: std::vec::IntoIter<SlotHeader>,
    /// Packets decoded before this time are left out; `None` leaves none
    /// out.
    from: Option<i64>,
    /// Which streams are pictures; `None` when the ring has no pictures.
    video: Option<Vec<bool>>,
    /// A key picture was given, so everything after it is.
    started: bool,
    /// The number of the block read last.
    last_number: Option<u64>,
    partial: Option<Partial>,
    ready: std::collections::VecDeque<Packet>,
}

impl Packets {
    /// Takes `packet` if the clip has begun, or begins with it.
    fn take(&mut self, packet: Packet) {
        if !self.started {
            let in_time = self.from.is_none_or(|from| packet.dts >= from);
            let begins = match &self.video {
                Some(video) => packet.key && video.get(usize::from(packet.stream)) == Some(&true),
                None => true,
            };
            if !(in_time && begins) {
                return;
            }
            self.started = true;
        }
        self.ready.push_back(packet);
    }

    /// Reads the next block into `ready`. False when there is none left.
    fn read_block(&mut self) -> bool {
        let Some(block) = self.blocks.next() else {
            return false;
        };
        let follows = self
            .last_number
            .is_some_and(|last| last + 1 == block.number);
        let Some(opened) = self.ring.opened(block) else {
            self.gap();
            return true;
        };
        if !follows {
            self.gap();
        }
        self.last_number = Some(block.number);

        let rest = &opened.rest;
        if let Some(mut partial) = self.partial.take() {
            partial
                .packet
                .data
                .extend_from_slice(&rest[..opened.carried]);
            match partial.packet.data.len() >= partial.length {
                true => self.take(partial.packet),
                false => self.partial = Some(partial),
            }
        }
        let mut at = opened.carried;
        while let Some(header) = rest.get(at..at + PACKET_HEADER) {
            if header[0] != PACKET_MARK {
                break;
            }
            let length = u32_at(header, 19) as usize;
            at += PACKET_HEADER;
            let here = length.min(rest.len() - at);
            let packet = Packet {
                stream: header[1],
                key: header[2] & KEY_FLAG != 0,
                pts: i64_at(header, 3),
                dts: i64_at(header, 11),
                data: rest[at..at + here].to_vec(),
            };
            at += here;
            match here == length {
                true => self.take(packet),
                false => self.partial = Some(Partial { packet, length }),
            }
        }
        true
    }

    /// A block is missing: the packet being put together is lost, and the
    /// clip goes on at the next key picture.
    fn gap(&mut self) {
        self.partial = None;
        self.last_number = None;
        if self.video.is_some() {
            self.started = false;
        }
    }
}

impl Iterator for Packets {
    type Item = Packet;

    fn next(&mut self) -> Option<Packet> {
        loop {
            if let Some(packet) = self.ready.pop_front() {
                return Some(packet);
            }
            if !self.read_block() {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::path::PathBuf;

    use super::super::testing::{packets, streams};
    use super::super::{Plan, Writer};
    use super::*;

    /// A ring of small blocks in a temporary folder.
    struct Made {
        _folder: tempfile::TempDir,
        path: PathBuf,
        key: Key,
        writer: Writer,
        now: u64,
    }

    const BLOCK: u32 = 1024;

    fn made(slots: u32, seconds: u32) -> Made {
        made_of(BLOCK, slots, seconds)
    }

    fn made_of(block: u32, slots: u32, seconds: u32) -> Made {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("replay.ring");
        let key = Key::fresh();
        let plan = Plan {
            block,
            slots,
            seconds,
        };
        let writer = Writer::create(&path, &key, plan, &streams(), 1_800_000_000).unwrap();
        Made {
            _folder: folder,
            path,
            key,
            writer,
            now: 0,
        }
    }

    impl Made {
        /// Pushes `packets`, each at the time of day its own time says.
        fn push(&mut self, packets: &[Packet]) {
            for packet in packets {
                self.now = wall(packet);
                self.writer.push(packet, self.now).unwrap();
            }
        }

        /// Seals what waits, at the time of the last packet pushed.
        fn seal(&mut self) {
            self.writer.seal(self.now).unwrap();
        }

        fn read(&self, seconds: u32) -> Vec<Packet> {
            let ring = Ring::open(&self.path, &self.key).unwrap();
            let (_, packets) = ring.last(seconds).unwrap();
            packets.collect()
        }
    }

    fn wall(packet: &Packet) -> u64 {
        1_800_000_000_000 + (packet.dts / 1000) as u64
    }

    #[test]
    fn what_was_written_is_read_back_as_it_was() {
        let mut ring = made(64, 300);
        let written = packets(0, 3, 100);
        ring.push(&written);
        ring.seal();

        let reader = Ring::open(&ring.path, &ring.key).unwrap();
        assert_eq!(reader.header().seconds, 300);
        let (read_streams, read) = reader.last(300).unwrap();

        assert_eq!(read_streams, streams());
        assert_eq!(read.collect::<Vec<_>>(), written);
    }

    #[test]
    fn the_file_is_its_whole_size_from_the_start() {
        let ring = made(64, 300);

        let size = std::fs::metadata(&ring.path).unwrap().len();

        assert_eq!(size, HEADER + 64 * u64::from(BLOCK));
        assert_eq!(ring.writer.size(), size);
    }

    #[test]
    fn a_packet_larger_than_a_block_is_read_back_whole() {
        let mut ring = made(256, 300);
        let written = packets(0, 1, 5000);
        ring.push(&written);
        ring.seal();

        assert_eq!(ring.read(300), written);
    }

    #[test]
    fn nothing_of_a_packet_can_be_read_in_the_file() {
        let mut ring = made(64, 300);
        let written = packets(0, 2, 300);
        ring.push(&written);
        ring.seal();

        let file = std::fs::read(&ring.path).unwrap();

        for packet in &written[..4] {
            let found = file
                .windows(packet.data.len())
                .any(|window| window == packet.data);
            assert!(!found, "a packet's bytes are in the file as they were");
        }
        // Nor what the streams are.
        assert!(!file.windows(4).any(|window| window == b"h264"));
    }

    #[test]
    fn another_key_reads_nothing() {
        let mut ring = made(64, 300);
        ring.push(&packets(0, 2, 100));
        ring.seal();

        let read = Ring::open(&ring.path, &Key::fresh()).unwrap().last(300);

        assert!(read.is_err());
    }

    #[test]
    fn a_full_ring_keeps_the_newest_and_starts_on_a_key_picture() {
        // 16 slots of 1 KB hold far less than 20 s of these packets.
        let mut ring = made(16, 300);
        let written = packets(0, 20, 300);
        ring.push(&written);
        ring.seal();

        let read = ring.read(300);

        assert!(read.len() < written.len());
        assert!(read[0].key && read[0].stream == 0);
        // Everything from that key picture to the end, in order.
        let from = written.iter().position(|p| *p == read[0]).unwrap();
        assert_eq!(read, written[from..]);
    }

    #[test]
    fn the_last_seconds_start_at_the_key_picture_that_far_back() {
        let mut ring = made(2048, 300);
        let written = packets(0, 30, 100);
        ring.push(&written);
        ring.seal();

        let read = ring.read(10);

        // The last packet is at 29.9 s; ten seconds back, on a key
        // picture at most a second earlier, is 19 s.
        assert_eq!(read[0].dts, 19_000_000);
        assert!(read[0].key && read[0].stream == 0);
        assert_eq!(read.last(), written.last());
        let from = written.iter().position(|p| *p == read[0]).unwrap();
        assert_eq!(read, written[from..]);
    }

    #[test]
    fn a_block_waiting_too_long_is_sealed_without_being_full() {
        // Two seconds of these packets are far from filling a block.
        let mut ring = made_of(4096, 64, 60);
        let written = packets(0, 5, 10);
        ring.push(&written);

        // Nothing was asked to be sealed, and a reader still finds the
        // first four seconds: sealed when the packets at 2 s and at 4 s
        // came.
        assert_eq!(ring.writer.sealed(), 2);
        assert_eq!(ring.read(60), written[..80]);
    }

    /// Writes over `length` bytes of the file at `at`.
    fn scribble(path: &Path, at: u64, length: usize) {
        let mut file = OpenOptions::new().write(true).open(path).unwrap();
        file.seek(SeekFrom::Start(at)).unwrap();
        file.write_all(&vec![0xAB; length]).unwrap();
    }

    #[test]
    fn a_ring_cut_off_mid_write_gives_what_was_whole_before() {
        let mut ring = made(64, 300);
        let written = packets(0, 6, 300);
        ring.push(&written);
        ring.seal();
        let blocks = ring.writer.sealed();
        // The newest block is half there: its header says more than the
        // slot holds of it.
        let newest = HEADER + (blocks - 1) * u64::from(BLOCK);
        scribble(&ring.path, newest + 200, 600);

        let read = ring.read(300);

        assert!(!read.is_empty());
        assert_eq!(read, written[..read.len()]);
        // Only the cut-off block's packets are missing.
        assert!(
            written.len() - read.len() <= 8,
            "{} lost",
            written.len() - read.len()
        );
    }

    #[test]
    fn a_ring_cut_off_while_writing_over_its_oldest_block_gives_the_rest() {
        let mut ring = made(8, 300);
        let written = packets(0, 20, 300);
        ring.push(&written);
        ring.seal();
        // The next block to be written goes over the oldest: a crash left
        // a new header there and half of the old body.
        let oldest = (ring.writer.sealed()) % 8;
        scribble(&ring.path, HEADER + oldest * u64::from(BLOCK) + 40, 300);

        let read = ring.read(300);

        assert!(read[0].key && read[0].stream == 0);
        let from = written.iter().position(|p| *p == read[0]).unwrap();
        assert_eq!(read, written[from..]);
    }

    #[test]
    fn a_block_lost_in_the_middle_is_passed_over_to_the_next_key_picture() {
        let mut ring = made(256, 300);
        let written = packets(0, 6, 300);
        ring.push(&written);
        ring.seal();
        let middle = ring.writer.sealed() / 2;
        scribble(&ring.path, HEADER + middle * u64::from(BLOCK) + 100, 50);

        let read = ring.read(300);

        // Every packet read is one that was written, in order, and after
        // the gap the first is a key picture.
        let mut at = 0;
        let mut gaps = 0;
        for packet in &read {
            let found = written[at..].iter().position(|p| p == packet).unwrap();
            if found > 0 {
                gaps += 1;
                assert!(packet.key && packet.stream == 0);
            }
            at += found + 1;
        }
        assert_eq!(gaps, 1);
        assert_eq!(read.last(), written.last());
    }

    #[test]
    fn a_block_put_into_another_slot_does_not_open() {
        let mut ring = made(64, 300);
        ring.push(&packets(0, 3, 300));
        ring.seal();
        // The second block's bytes copied over the third's.
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&ring.path)
            .unwrap();
        let mut block = vec![0u8; BLOCK as usize];
        file.seek(SeekFrom::Start(HEADER + u64::from(BLOCK)))
            .unwrap();
        file.read_exact(&mut block).unwrap();
        file.seek(SeekFrom::Start(HEADER + 2 * u64::from(BLOCK)))
            .unwrap();
        file.write_all(&block).unwrap();
        drop(file);

        let reader = Ring::open(&ring.path, &ring.key).unwrap();

        // The slot holds a block whose number belongs elsewhere.
        assert!(reader.blocks.iter().all(|block| block.number != 3));
        assert_eq!(reader.blocks.iter().filter(|b| b.number == 2).count(), 1);
    }

    #[test]
    fn a_ring_with_nothing_sealed_holds_nothing_to_read() {
        let ring = made(8, 300);

        let mut reader = Ring::open(&ring.path, &ring.key).unwrap();

        assert_eq!(reader.stopped_at(), None);
        assert!(reader.last(300).is_err());
    }

    #[test]
    fn a_ring_says_when_it_was_last_written() {
        let mut ring = made(64, 300);
        let written = packets(0, 3, 300);
        ring.push(&written);
        ring.writer.seal(1_800_000_009_000).unwrap();

        let mut reader = Ring::open(&ring.path, &ring.key).unwrap();

        assert_eq!(reader.stopped_at(), Some(1_800_000_009_000));
    }

    #[test]
    fn a_file_that_is_no_ring_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("replay.ring");
        std::fs::write(&path, vec![7u8; 9000]).unwrap();

        assert!(Ring::open(&path, &Key::fresh()).is_err());
    }
}
