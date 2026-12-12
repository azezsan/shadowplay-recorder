//! The facts of an MP4 file, read from its box headers: how long it is, the
//! picture's size, its tracks, and whether it is a normal MP4 or still a
//! fragmented one. Nothing is decoded and the video data is never read, so
//! this is cheap on a file of any size.
//!
//! A recording is written fragmented, so that a crash leaves it playable,
//! and made a normal MP4 when it stops cleanly. A fragmented file has `moof`
//! boxes at its top level; a normal one has none.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

/// What an MP4 file's headers say about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Facts {
    /// The file's size.
    pub bytes: u64,
    /// The length its header states. `None` in a fragmented file, whose
    /// header does not know it.
    pub duration: Option<Duration>,
    /// The picture's size, of the first video track.
    pub width: u32,
    pub height: u32,
    pub video_tracks: u32,
    pub audio_tracks: u32,
    /// True when the file is still in the form it was recorded in.
    pub fragmented: bool,
}

/// A header bigger than this is not a recording's.
const LARGEST_HEADER: u64 = 64 * 1024 * 1024;

/// Reads the facts of the MP4 at `path`. An error means the file could not
/// be read or is not an MP4 with a header.
pub fn facts(path: &Path) -> io::Result<Mp4Facts> {
    let mut file = File::open(path)?;
    let bytes = file.metadata()?.len();
    let mut header = None;
    let mut fragmented = false;
    let mut at = 0;
    while at + 8 <= bytes {
        file.seek(SeekFrom::Start(at))?;
        let mut start = [0; 16];
        let read = read_up_to(&mut file, &mut start)?;
        let Some((kind, header_size, size)) = box_start(&start[..read], bytes - at) else {
            break;
        };
        match &kind {
            b"moov" if size - header_size <= LARGEST_HEADER => {
                file.seek(SeekFrom::Start(at + header_size))?;
                let mut body = vec![0; (size - header_size) as usize];
                file.read_exact(&mut body)?;
                header = Some(body);
            }
            b"moof" => fragmented = true,
            _ => {}
        }
        at += size;
    }
    let header = header.ok_or_else(|| invalid("the file has no MP4 header"))?;

    let mut facts = Mp4Facts {
        bytes,
        duration: None,
        width: 0,
        height: 0,
        video_tracks: 0,
        audio_tracks: 0,
        fragmented,
    };
    for (kind, body) in boxes(&header) {
        match &kind {
            b"mvhd" => facts.duration = movie_duration(body),
            b"trak" => track(body, &mut facts),
            _ => {}
        }
    }
    if facts.fragmented {
        facts.duration = None;
    }
    Ok(facts)
}

fn track(body: &[u8], facts: &mut Mp4Facts) {
    let mut size = (0, 0);
    let mut handler = None;
    for (kind, body) in boxes(body) {
        match &kind {
            // Width and height close the box, as 16.16 fixed-point numbers.
            b"tkhd" if body.len() >= 8 => {
                let end = &body[body.len() - 8..];
                size = (be32(end) >> 16, be32(&end[4..]) >> 16);
            }
            b"mdia" => {
                handler = boxes(body)
                    .find(|(kind, body)| kind == b"hdlr" && body.len() >= 12)
                    .map(|(_, body)| [body[8], body[9], body[10], body[11]]);
            }
            _ => {}
        }
    }
    match handler.as_ref() {
        Some(b"vide") => {
            if facts.video_tracks == 0 {
                (facts.width, facts.height) = size;
            }
            facts.video_tracks += 1;
        }
        Some(b"soun") => facts.audio_tracks += 1,
        _ => {}
    }
}

/// The length an `mvhd` box states: a count of ticks and how many make a
/// second. Zero ticks means the header does not know.
fn movie_duration(body: &[u8]) -> Option<Duration> {
    let (timescale, ticks) = match body.first()? {
        0 if body.len() >= 20 => (be32(&body[12..]), u64::from(be32(&body[16..]))),
        1 if body.len() >= 32 => (be32(&body[20..]), be64(&body[24..])),
        _ => return None,
    };
    if timescale == 0 || ticks == 0 {
        return None;
    }
    Some(Duration::from_secs_f64(ticks as f64 / f64::from(timescale)))
}

/// The boxes directly inside `bytes`, each with its body.
fn boxes(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        let (kind, header_size, size) = box_start(rest, rest.len() as u64)?;
        let (this, after) = rest.split_at(size as usize);
        rest = after;
        Some((kind, &this[header_size as usize..]))
    })
}

/// A box's type, its header's size and its whole size, from its first
/// bytes. `available` is how much room is left for it. `None` when the bytes
/// are not a box that fits.
fn box_start(start: &[u8], available: u64) -> Option<([u8; 4], u64, u64)> {
    if start.len() < 8 {
        return None;
    }
    let kind = [start[4], start[5], start[6], start[7]];
    let (header_size, size) = match be32(start) {
        // The box runs to the end.
        0 => (8, available),
        // The size did not fit in 32 bits and follows the type.
        1 if start.len() >= 16 => (16, be64(&start[8..])),
        1 => return None,
        size => (8, u64::from(size)),
    };
    (size >= header_size && size <= available).then_some((kind, header_size, size))
}

fn read_up_to(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn be64(bytes: &[u8]) -> u64 {
    (u64::from(be32(bytes)) << 32) | u64::from(be32(&bytes[4..]))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
pub mod testing {
    //! MP4 files small enough to write by hand.

    pub fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(body);
        bytes
    }

    /// A movie header saying `ticks` at `timescale` ticks a second.
    fn mvhd(timescale: u32, ticks: u32) -> Vec<u8> {
        let mut body = vec![0; 12];
        body.extend_from_slice(&timescale.to_be_bytes());
        body.extend_from_slice(&ticks.to_be_bytes());
        body.extend_from_slice(&[0; 80]);
        boxed(b"mvhd", &body)
    }

    fn trak(handler: &[u8; 4], width: u32, height: u32) -> Vec<u8> {
        let mut tkhd = vec![0; 76];
        tkhd.extend_from_slice(&(width << 16).to_be_bytes());
        tkhd.extend_from_slice(&(height << 16).to_be_bytes());
        let mut hdlr = vec![0; 8];
        hdlr.extend_from_slice(handler);
        hdlr.extend_from_slice(&[0; 13]);
        let mdia = boxed(b"mdia", &boxed(b"hdlr", &hdlr));
        boxed(b"trak", &[boxed(b"tkhd", &tkhd), mdia].concat())
    }

    /// A header for a 2560×1440 picture and one sound track.
    pub fn moov(timescale: u32, ticks: u32) -> Vec<u8> {
        let body = [
            mvhd(timescale, ticks),
            trak(b"vide", 2560, 1440),
            trak(b"soun", 0, 0),
        ]
        .concat();
        boxed(b"moov", &body)
    }

    /// A normal MP4 of `seconds`, with `video_bytes` of video data.
    pub fn normal(seconds: u32, video_bytes: usize) -> Vec<u8> {
        [
            boxed(b"ftyp", b"isom\0\0\0\0"),
            boxed(b"mdat", &vec![7; video_bytes]),
            moov(1000, seconds * 1000),
        ]
        .concat()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::testing::{boxed, moov, normal};
    use super::*;

    fn facts_of(bytes: &[u8]) -> io::Result<Mp4Facts> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("video.mp4");
        fs::write(&path, bytes).unwrap();
        facts(&path)
    }

    #[test]
    fn a_normal_mp4_states_its_length_size_and_tracks() {
        let file = normal(10, 5000);

        let facts = facts_of(&file).unwrap();

        assert_eq!(
            facts,
            Mp4Facts {
                bytes: file.len() as u64,
                duration: Some(Duration::from_secs(10)),
                width: 2560,
                height: 1440,
                video_tracks: 1,
                audio_tracks: 1,
                fragmented: false,
            }
        );
    }

    #[test]
    fn a_recording_cut_short_is_fragmented_and_does_not_know_its_length() {
        let file = [
            boxed(b"ftyp", b"isom\0\0\0\0"),
            moov(1000, 0),
            boxed(b"moof", &[0; 16]),
            boxed(b"mdat", &[7; 64]),
            // The crash came while this fragment was being written.
            boxed(b"moof", &[0; 16]),
            vec![0, 0, 4, 0, b'm', b'd', b'a', b't', 7, 7],
        ]
        .concat();

        let facts = facts_of(&file).unwrap();

        assert!(facts.fragmented);
        assert_eq!(facts.duration, None);
        assert_eq!((facts.width, facts.height), (2560, 1440));
    }

    #[test]
    fn video_data_past_four_gigabytes_is_stepped_over() {
        // A box whose size is written in 64 bits, as a long recording's is.
        let mut mdat = vec![0, 0, 0, 1];
        mdat.extend_from_slice(b"mdat");
        mdat.extend_from_slice(&(16u64 + 32).to_be_bytes());
        mdat.extend_from_slice(&[7; 32]);
        let file = [mdat, moov(600, 1500)].concat();

        let facts = facts_of(&file).unwrap();

        assert_eq!(facts.duration, Some(Duration::from_millis(2500)));
    }

    #[test]
    fn a_file_that_is_not_an_mp4_is_an_error() {
        assert!(facts_of(b"not a video at all, just some text").is_err());
        assert!(facts_of(b"").is_err());
    }
}
