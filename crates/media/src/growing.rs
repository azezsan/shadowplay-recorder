//! Look back (#89): reading a recording while it is still being written.
//!
//! A recorder writes a recording in pieces: after a start that describes
//! the tracks (`moov`), one `moof` box with the piece's times followed by
//! one `mdat` box with its pictures and sound, again and again. Each piece
//! is whole by itself, so everything up to the last whole piece can be
//! played while the recorder writes the next.
//!
//! [`Pieces`] keeps the list of whole pieces of one file and looks for new
//! ones when asked. It never reads a piece that is not all there, and it
//! opens the file for reading only: the recorder is not disturbed.
//!
//! FFmpeg reads a file in pieces only from front to back, and it stops for
//! good at the end it finds. So a decoder is handed a [`Tail`] instead of
//! the file: the start of the file, then the pieces from a chosen one to
//! the last whole one, with everything in between passed over. A seek
//! opens a new tail at the piece that holds the time asked for, and a
//! decoder that reached the end opens one at the pieces written since.
//! Every byte keeps its place in the file, so it does not matter how the
//! recorder points from a piece's times to its pictures.
//!
//! When the recorder stops it makes a normal video of the file, in place:
//! the pieces stay where they are and an index is written after them. The
//! start of the file is read once and kept in memory, so what was read
//! goes on playing; no new piece is found after that.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ffmpeg_next as ffmpeg;

use crate::Error;

/// The most a recording's start may hold before its first piece. A file
/// with more than this before a `moof` is no recording in progress.
const LARGEST_START: u64 = 8 * 1024 * 1024;
/// The most a piece's `moof` may hold: times for a few seconds of
/// pictures and sound are a few kilobytes.
const LARGEST_TIMES: u64 = 8 * 1024 * 1024;
/// A box that stands for the pieces passed over: `size` 1 says the real
/// size follows the kind as eight bytes.
const PASSED_OVER: usize = 16;

/// The whole pieces of a recording in progress.
pub(crate) struct Pieces {
    file: File,
    /// Everything before the first piece.
    start: Arc<Vec<u8>>,
    /// The track whose times say how long the recording is: its picture.
    clock: Track,
    pieces: Vec<Piece>,
    /// Where the next piece begins, once it is written.
    end: u64,
    /// Something that is no piece came after the pieces: the recorder made
    /// the file whole. Nothing more is looked for.
    closed: bool,
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    /// Where its `moof` begins in the file.
    at: u64,
    /// When its first picture starts, in the clock track's ticks.
    starts: u64,
    /// When its last picture ends.
    ends: u64,
}

#[derive(Clone, Copy, Debug)]
struct Track {
    id: u32,
    /// Ticks in a second.
    timescale: u32,
    /// How long a picture stays when a piece does not say.
    default_duration: u32,
}

impl Pieces {
    /// Reads the start of a recording in progress and lists its whole
    /// pieces. Fails for a file that is not written in pieces, and for one
    /// with no whole piece yet.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let failed = |e: io::Error| Error::new("could not read the recording in progress", e);
        let file = File::open(path).map_err(failed)?;
        let size = file.metadata().map_err(failed)?.len();
        // The boxes before the first `moof`.
        let mut at = 0;
        let first_piece = loop {
            let Some(header) = header_at(&file, at, size).map_err(failed)? else {
                return Err(nothing_yet());
            };
            if &header.kind == b"moof" {
                break at;
            }
            at += header.size;
            if at > LARGEST_START {
                return Err(Error::new(
                    "could not follow the video",
                    "it is not written in pieces",
                ));
            }
        };
        let mut start = vec![0; first_piece as usize];
        read_at(&file, 0, &mut start).map_err(failed)?;
        let clock = clock_track(&start)
            .ok_or_else(|| Error::new("could not follow the video", "its start names no track"))?;
        let mut pieces = Self {
            file,
            start: Arc::new(start),
            clock,
            pieces: Vec::new(),
            end: first_piece,
            closed: false,
        };
        pieces.look();
        if pieces.pieces.is_empty() {
            return Err(nothing_yet());
        }
        Ok(pieces)
    }

    /// Looks for pieces written since the last look.
    pub fn look(&mut self) {
        if self.closed {
            return;
        }
        let Ok(size) = self.file.metadata().map(|facts| facts.len()) else {
            return;
        };
        loop {
            let Ok(Some(times)) = header_at(&self.file, self.end, size) else {
                return;
            };
            if &times.kind != b"moof" {
                // An index, written when the recorder stopped.
                self.closed = true;
                return;
            }
            let pictures = self.end + times.size;
            let Ok(Some(data)) = header_at(&self.file, pictures, size) else {
                return;
            };
            if &data.kind != b"mdat" || times.size > LARGEST_TIMES {
                self.closed = true;
                return;
            }
            let mut moof = vec![0; times.size as usize];
            if read_at(&self.file, self.end, &mut moof).is_err() {
                return;
            }
            let last = self.pieces.last().map_or(0, |piece| piece.ends);
            let (starts, ends) = times_of(&moof[times.header..], &self.clock)
                // A piece with sound only: it takes no time of the picture.
                .unwrap_or((last, last));
            self.pieces.push(Piece {
                at: self.end,
                starts,
                ends: ends.max(starts),
            });
            self.end = pictures + data.size;
        }
    }

    /// How many whole pieces there are.
    pub fn count(&self) -> usize {
        self.pieces.len()
    }

    /// The time the first piece starts at, which the recording's times are
    /// counted from.
    pub fn origin(&self) -> Duration {
        self.time(self.pieces.first().map_or(0, |piece| piece.starts))
    }

    /// How much of the recording is written, from its start to the end of
    /// the last whole piece.
    pub fn length(&self) -> Duration {
        let ends = self.pieces.iter().map(|piece| piece.ends).max();
        self.time(ends.unwrap_or(0)).saturating_sub(self.origin())
    }

    /// The piece that holds `at`, counted from the start of the recording:
    /// the last one that starts at or before it.
    pub fn piece_at(&self, at: Duration) -> usize {
        let at = at + self.origin();
        self.pieces
            .iter()
            .rposition(|piece| self.time(piece.starts) <= at)
            .unwrap_or(0)
    }

    /// Opens the recording for FFmpeg from piece `from` to the last whole
    /// piece.
    pub fn input_from(&self, from: usize) -> Result<ffmpeg::format::context::Input, Error> {
        let failed = |e: ffmpeg::Error| Error::new("could not open the recording in progress", e);
        crate::set_up_ffmpeg();
        let from = self.pieces.get(from).map_or(self.end, |piece| piece.at);
        let tail = Tail {
            // The same open file, so a recording that is renamed when it
            // is saved stays readable. Every read says where it reads.
            file: self
                .file
                .try_clone()
                .map_err(|e| Error::new("could not open the recording in progress", e))?,
            start: self.start.clone(),
            from,
            to: self.end,
            at: 0,
        };
        let io = ffmpeg::format::context::StreamIo::from_read_seek(tail).map_err(failed)?;
        ffmpeg::format::input_from_stream(io, Some("recording.mp4"), None).map_err(failed)
    }

    fn time(&self, ticks: u64) -> Duration {
        let micros = u128::from(ticks) * 1_000_000 / u128::from(self.clock.timescale.max(1));
        Duration::from_micros(u64::try_from(micros).unwrap_or(u64::MAX))
    }
}

fn nothing_yet() -> Error {
    Error::new(
        "could not follow the recording",
        "nothing of it is written yet",
    )
}

/// A recording in progress as FFmpeg is shown it: the start of the file,
/// one box that stands for the pieces passed over, and the pieces from
/// `from` up to `to`. Places are the file's own.
struct Tail {
    file: File,
    start: Arc<Vec<u8>>,
    from: u64,
    to: u64,
    at: u64,
}

impl Tail {
    /// The box that stands for the pieces passed over, when any are.
    fn passed_over(&self) -> Option<[u8; PASSED_OVER]> {
        let start = self.start.len() as u64;
        (self.from >= start + PASSED_OVER as u64).then(|| {
            let mut header = [0; PASSED_OVER];
            header[..4].copy_from_slice(&1u32.to_be_bytes());
            header[4..8].copy_from_slice(b"free");
            header[8..].copy_from_slice(&(self.from - start).to_be_bytes());
            header
        })
    }
}

impl Read for Tail {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let start = self.start.len() as u64;
        let room = (self.to.saturating_sub(self.at)).min(out.len() as u64) as usize;
        let out = &mut out[..room];
        if out.is_empty() {
            return Ok(0);
        }
        let read = if self.at < start {
            let from = self.at as usize;
            let count = out.len().min(self.start.len() - from);
            out[..count].copy_from_slice(&self.start[from..from + count]);
            count
        } else if self.at < self.from {
            // Passed over: its box header, then nothing anyone reads.
            let count = out.len().min((self.from - self.at) as usize);
            out[..count].fill(0);
            if let Some(header) = self.passed_over() {
                let into = (self.at - start) as usize;
                if into < PASSED_OVER {
                    let some = count.min(PASSED_OVER - into);
                    out[..some].copy_from_slice(&header[into..into + some]);
                }
            }
            count
        } else {
            self.file.seek(SeekFrom::Start(self.at))?;
            self.file.read(out)?
        };
        self.at += read as u64;
        Ok(read)
    }
}

impl Seek for Tail {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let (base, by) = match to {
            SeekFrom::Start(at) => (at, 0),
            SeekFrom::Current(by) => (self.at, by),
            SeekFrom::End(by) => (self.to, by),
        };
        self.at = base
            .checked_add_signed(by)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

/// The header of a box.
struct Header {
    kind: [u8; 4],
    /// The whole box, header and all.
    size: u64,
    /// How long the header itself is.
    header: usize,
}

/// The header of the box at `at`, or `None` unless the whole box lies
/// inside the first `size` bytes of the file.
fn header_at(file: &File, at: u64, size: u64) -> io::Result<Option<Header>> {
    if at + 8 > size {
        return Ok(None);
    }
    let mut bytes = [0; 16];
    read_at(file, at, &mut bytes[..8])?;
    let mut header = Header {
        kind: [bytes[4], bytes[5], bytes[6], bytes[7]],
        size: u64::from(be32(&bytes)),
        header: 8,
    };
    match header.size {
        // To the end of the file: a box still being written.
        0 => return Ok(None),
        1 => {
            if at + 16 > size {
                return Ok(None);
            }
            read_at(file, at + 8, &mut bytes[8..])?;
            header.size = be64(&bytes[8..]);
            header.header = 16;
        }
        _ => {}
    }
    let whole = header.size >= header.header as u64
        && at.checked_add(header.size).is_some_and(|end| end <= size);
    Ok(whole.then_some(header))
}

fn read_at(mut file: &File, at: u64, into: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(into)
}

fn be32(bytes: &[u8]) -> u32 {
    bytes
        .get(..4)
        .and_then(|four| four.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}

fn be64(bytes: &[u8]) -> u64 {
    bytes
        .get(..8)
        .and_then(|eight| eight.try_into().ok())
        .map_or(0, u64::from_be_bytes)
}

/// The boxes inside `bytes`, as their kind and what they hold. Stops at
/// the first one that does not fit.
fn boxes(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        if rest.len() < 8 {
            return None;
        }
        let kind = [rest[4], rest[5], rest[6], rest[7]];
        let (header, size) = match be32(rest) {
            1 => (16, usize::try_from(be64(rest.get(8..)?)).ok()?),
            0 => (8, rest.len()),
            size => (8, size as usize),
        };
        if size < header || size > rest.len() {
            return None;
        }
        let body = &rest[header..size];
        rest = &rest[size..];
        Some((kind, body))
    })
}

fn child<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(bytes).find(|(k, _)| k == kind).map(|(_, body)| body)
}

/// The track a recording's length is read from, out of the start of the
/// file: its first picture track, or its first track if it has none.
fn clock_track(start: &[u8]) -> Option<Track> {
    let moov = child(start, b"moov")?;
    let mut tracks = Vec::new();
    for (_, trak) in boxes(moov).filter(|(kind, _)| kind == b"trak") {
        let (Some(tkhd), Some(mdia)) = (child(trak, b"tkhd"), child(trak, b"mdia")) else {
            continue;
        };
        let (Some(mdhd), Some(hdlr)) = (child(mdia, b"mdhd"), child(mdia, b"hdlr")) else {
            continue;
        };
        // Version 1 of either box writes its two dates as eight bytes.
        let wide = |header: &[u8]| header.first() == Some(&1);
        let id = be32(tkhd.get(if wide(tkhd) { 20 } else { 12 }..)?);
        let timescale = be32(mdhd.get(if wide(mdhd) { 20 } else { 12 }..)?);
        let picture = hdlr.get(8..12) == Some(b"vide");
        let default_duration = child(moov, b"mvex")
            .into_iter()
            .flat_map(boxes)
            .filter(|(kind, _)| kind == b"trex")
            .find(|(_, trex)| be32(trex.get(4..).unwrap_or_default()) == id)
            .map_or(0, |(_, trex)| be32(trex.get(12..).unwrap_or_default()));
        tracks.push((
            picture,
            Track {
                id,
                timescale,
                default_duration,
            },
        ));
    }
    let chosen = tracks.iter().find(|(picture, _)| *picture);
    chosen.or(tracks.first()).map(|(_, track)| *track)
}

/// When `track`'s part of a piece starts and ends, in the track's ticks,
/// read from what the piece's `moof` holds. `None` if the piece has
/// nothing of the track.
fn times_of(moof: &[u8], track: &Track) -> Option<(u64, u64)> {
    let mut times: Option<(u64, u64)> = None;
    for (_, traf) in boxes(moof).filter(|(kind, _)| kind == b"traf") {
        let tfhd = child(traf, b"tfhd")?;
        if be32(tfhd.get(4..)?) != track.id {
            continue;
        }
        let flags = be32(tfhd) & 0x00ff_ffff;
        // What comes before the default duration, when it is there.
        let before =
            8 + if flags & 0x1 != 0 { 8 } else { 0 } + if flags & 0x2 != 0 { 4 } else { 0 };
        let default_duration = match flags & 0x8 != 0 {
            true => be32(tfhd.get(before..)?),
            false => track.default_duration,
        };
        let starts = match child(traf, b"tfdt") {
            Some(tfdt) if tfdt.first() == Some(&1) => be64(tfdt.get(4..)?),
            Some(tfdt) => u64::from(be32(tfdt.get(4..)?)),
            None => times.map_or(0, |(_, ends)| ends),
        };
        let mut length = 0u64;
        for (_, trun) in boxes(traf).filter(|(kind, _)| kind == b"trun") {
            let flags = be32(trun) & 0x00ff_ffff;
            let count = u64::from(be32(trun.get(4..)?));
            if flags & 0x100 == 0 {
                length += count * u64::from(default_duration);
                continue;
            }
            let first =
                8 + if flags & 0x1 != 0 { 4 } else { 0 } + if flags & 0x4 != 0 { 4 } else { 0 };
            let each = [0x100, 0x200, 0x400, 0x800]
                .iter()
                .filter(|flag| flags & **flag != 0)
                .count()
                * 4;
            for sample in 0..count as usize {
                length += u64::from(be32(trun.get(first + sample * each..)?));
            }
        }
        times = Some(match times {
            Some((first, _)) => (first.min(starts), starts + length),
            None => (starts, starts + length),
        });
    }
    times
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(body);
        bytes
    }

    fn piece(track: u32, starts: u32, durations: &[u32]) -> Vec<u8> {
        let mut tfhd = 0u32.to_be_bytes().to_vec();
        tfhd.extend_from_slice(&track.to_be_bytes());
        let mut tfdt = 0u32.to_be_bytes().to_vec();
        tfdt.extend_from_slice(&starts.to_be_bytes());
        // Each sample says its duration and its size.
        let mut trun = 0x300u32.to_be_bytes().to_vec();
        trun.extend_from_slice(&(durations.len() as u32).to_be_bytes());
        for duration in durations {
            trun.extend_from_slice(&duration.to_be_bytes());
            trun.extend_from_slice(&1000u32.to_be_bytes());
        }
        let traf = [
            boxed(b"tfhd", &tfhd),
            boxed(b"tfdt", &tfdt),
            boxed(b"trun", &trun),
        ]
        .concat();
        boxed(b"traf", &traf)
    }

    #[test]
    fn a_piece_s_times_are_its_track_s_start_and_the_sum_of_its_pictures() {
        let track = Track {
            id: 1,
            timescale: 600,
            default_duration: 0,
        };
        let moof = [piece(2, 48_000, &[1024; 4]), piece(1, 1200, &[10, 20, 10])].concat();

        assert_eq!(times_of(&moof, &track), Some((1200, 1240)));
        assert_eq!(times_of(&piece(2, 0, &[1024]), &track), None);
    }

    #[test]
    fn a_piece_that_does_not_time_its_pictures_uses_the_track_s_usual_time() {
        let track = Track {
            id: 1,
            timescale: 600,
            default_duration: 10,
        };
        let mut tfhd = 0u32.to_be_bytes().to_vec();
        tfhd.extend_from_slice(&1u32.to_be_bytes());
        let mut trun = 0u32.to_be_bytes().to_vec();
        trun.extend_from_slice(&60u32.to_be_bytes());
        let traf = [boxed(b"tfhd", &tfhd), boxed(b"trun", &trun)].concat();

        assert_eq!(times_of(&boxed(b"traf", &traf), &track), Some((0, 600)));
    }

    #[test]
    fn the_pieces_passed_over_are_one_box_and_every_byte_keeps_its_place() {
        let folder = std::env::temp_dir().join(format!("growing-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("tail.bin");
        let bytes: Vec<u8> = (0..200u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let mut tail = Tail {
            file: File::open(&path).unwrap(),
            start: Arc::new(bytes[..40].to_vec()),
            from: 120,
            to: 180,
            at: 0,
        };

        let mut read = Vec::new();
        tail.read_to_end(&mut read).unwrap();

        assert_eq!(read.len(), 180, "it ends at the last whole piece");
        assert_eq!(read[..40], bytes[..40]);
        assert_eq!(read[40..44], 1u32.to_be_bytes());
        assert_eq!(&read[44..48], b"free");
        assert_eq!(read[48..56], 80u64.to_be_bytes(), "up to the piece");
        assert_eq!(read[120..], bytes[120..180]);
        assert_eq!(tail.seek(SeekFrom::End(0)).unwrap(), 180);
        let _ = std::fs::remove_dir_all(folder);
    }
}
