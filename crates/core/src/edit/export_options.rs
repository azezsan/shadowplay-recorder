//! What an export is and where it goes: the export's options (#63).
//!
//! [`Options`] is what the user chooses: a name and a folder, a format, a
//! picture height and a frame rate no higher than the source's, a size the
//! file must fit, and whether the export replaces the original.
//! [`Options::of`] is what a video starts with.
//!
//! [`recipe`] turns the options into the work: a copy when nothing asks
//! for more, otherwise an encode with its picture size, its rate, its
//! bits and its sound. It also says about how big the file will be, and,
//! when the length cannot fit the size, how much of the end would.
//!
//! - A GIF is silent, at most [`GIF_SECONDS`] long (the end of the edit),
//!   [`GIF_FRAMES`] pictures a second and [`GIF_SHORT_SIDE`] pixels on its
//!   short side.
//! - An export made to fit a size carries the mix only: the first sound
//!   track.
//! - [`trimmed`] is the edit an export really writes: the end of it when
//!   only the end was asked for or the format holds no more.
//! - [`Options::temporary`] and [`Options::keep`] name the file: written
//!   as `name.mp4.part`, then `name.mp4`, or `name (2).mp4` when that is
//!   taken. Nothing is ever replaced.
//! - [`replace`] is "Replace the original": the original goes to the
//!   Recycle Bin, and only when the export is there.
//!
//! Which encoders are tried, and in which order, is the media crate's
//! (`recorder_media::encoders`): the names are FFmpeg's.

use std::io;
use std::path::{Path, PathBuf};

use super::Edit;
use crate::library::{Bin, EDITED};
use crate::platform::BinError;
use crate::recognise::clean_name;
use crate::recording_name::move_without_replacing;

/// The picture heights an export can be brought down to.
pub const HEIGHTS: [u32; 5] = [2160, 1440, 1080, 720, 480];
/// The frame rates an export can be brought down to.
pub const FRAME_RATES: [u32; 3] = [120, 60, 30];
/// The sizes an export can be made to fit, in bytes, with 1 MB as
/// 1,000,000 bytes.
pub const SIZES: [u64; 4] = [500_000_000, 100_000_000, 50_000_000, 20_000_000];
/// A video wider than this starts as HEVC: H.264 does not hold it.
pub const WIDEST_H264: u32 = 4096;
/// A GIF holds this much, in seconds, from the end of the edit.
pub const GIF_SECONDS: f64 = 20.;
/// A GIF's pictures a second, at most.
pub const GIF_FRAMES: u32 = 30;
/// A GIF's shorter side in pixels, at most.
pub const GIF_SHORT_SIDE: u32 = 480;

/// The share of a size an export is planned to fill. The rest is room for
/// the encoder missing its bitrate.
const BUDGET: f64 = 0.92;
/// Sound may take this share of the budget.
const SOUND_SHARE: f64 = 0.10;
/// The AAC bitrates the mix is encoded at, best first, in bits a second.
const SOUND_BITRATES: [u64; 4] = [192_000, 128_000, 96_000, 64_000];
/// An H.264 picture with fewer bits than this for each pixel of each
/// frame is too thin to look at. The share panel's number.
const THINNEST: f64 = 0.035;
/// How far under the size a second try aims, as a share of what the first
/// try's miss asks for.
const STRICTER: f64 = 0.9;
/// About how many bytes a GIF takes for each pixel of each frame.
const GIF_BYTES_A_PIXEL: f64 = 0.25;
/// How many exports can sit side by side under one name.
const MOST_EXPORTS: u32 = 99;

/// What an export is written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    H264,
    Hevc,
    Av1,
    Gif,
}

impl Format {
    /// Every format, in the order they are offered.
    pub const ALL: [Format; 4] = [Self::H264, Self::Hevc, Self::Av1, Self::Gif];

    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
            Self::Gif => "GIF",
        }
    }

    /// The ending of the file's name. The three video formats are MP4s.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            _ => "mp4",
        }
    }

    /// The bits this format needs for a picture, as a share of H.264's.
    fn bits(self) -> f64 {
        match self {
            Self::H264 | Self::Gif => 1.,
            Self::Hevc => 0.65,
            Self::Av1 => 0.55,
        }
    }
}

/// What the options need to know of the source video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub width: u32,
    pub height: u32,
    pub frames_per_second: f64,
    /// The file's size.
    pub bytes: u64,
    /// How long it runs, in seconds.
    pub length: f64,
    /// What its picture is stored as, when that is one of the formats.
    pub format: Option<Format>,
    pub sound_tracks: usize,
}

impl Source {
    /// The picture heights under the source's own, tallest first.
    pub fn lower_heights(&self) -> Vec<u32> {
        let lower = HEIGHTS.into_iter().filter(|step| *step < self.height);
        lower.collect()
    }

    /// The frame rates under the source's own, fastest first.
    pub fn lower_frame_rates(&self) -> Vec<u32> {
        let lower = FRAME_RATES
            .into_iter()
            // 59.94 is 60 to a person: 60 is not offered under it.
            .filter(|step| f64::from(*step) < self.frames_per_second - 0.5);
        lower.collect()
    }

    /// The width that keeps the source's shape at `height`, made even.
    fn width_at(&self, height: u32) -> u32 {
        if height == self.height {
            return self.width;
        }
        let width = u64::from(self.width) * u64::from(height) / u64::from(self.height.max(1));
        (width as u32 / 2 * 2).max(2)
    }

    /// The whole file's bits a second.
    fn bits_a_second(&self) -> f64 {
        self.bytes as f64 * 8. / self.length.max(0.001)
    }
}

/// What the user chose for an export.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// The file's name without its ending.
    pub name: String,
    pub folder: PathBuf,
    pub format: Format,
    /// The picture's height. `None` is the source's.
    pub height: Option<u32>,
    /// Pictures a second. `None` is the source's.
    pub frame_rate: Option<u32>,
    /// The most bytes the file may have. `None` is no compression.
    pub size: Option<u64>,
    /// Only this many seconds from the end of the edit are exported.
    pub last: Option<f64>,
    /// The original goes to the Recycle Bin once the export is written,
    /// and the export takes its place.
    pub replace: bool,
}

impl Options {
    /// What an export of `video` starts as: beside the original, named
    /// after it with " (edited)", as the source is, in H.264 unless the
    /// picture is too wide for it.
    pub fn of(video: &Path, source: &Source) -> Self {
        Self {
            name: default_name(video),
            folder: video.parent().unwrap_or(Path::new("")).to_path_buf(),
            format: if source.width > WIDEST_H264 {
                Format::Hevc
            } else {
                Format::H264
            },
            height: None,
            frame_rate: None,
            size: None,
            last: None,
            replace: false,
        }
    }

    /// The file's name with its ending. A name that is empty once it is
    /// made safe for a file gives "export".
    pub fn file_name(&self, number: u32) -> String {
        let name = clean_name(&self.name);
        let name = if name.is_empty() { "export" } else { &name };
        let extension = self.format.extension();
        match number {
            0 | 1 => format!("{name}.{extension}"),
            _ => format!("{name} ({number}).{extension}"),
        }
    }

    /// The name the export is written under until it is whole. The
    /// library leaves a `.part` file out.
    pub fn temporary(&self) -> PathBuf {
        self.folder.join(format!("{}.part", self.file_name(1)))
    }

    /// Gives the whole export at `temporary` its name, or the name with
    /// ` (2)` and so on when that is taken. Nothing is ever replaced.
    pub fn keep(&self, temporary: &Path) -> io::Result<PathBuf> {
        for number in 1..=MOST_EXPORTS {
            let target = self.folder.join(self.file_name(number));
            match move_without_replacing(temporary, &target) {
                Ok(()) => return Ok(target),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{MOST_EXPORTS} exports with this name are already there"),
        ))
    }
}

/// The name an export of `video` starts with: `name (edited)`.
pub fn default_name(video: &Path) -> String {
    let stem = video.file_stem().unwrap_or_default().to_string_lossy();
    format!("{stem}{EDITED}")
}

/// How an export is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    pub work: Work,
    /// About how many bytes the file will have.
    pub estimate: u64,
    /// Set when the length cannot fit the size: the last this many
    /// seconds would.
    pub fits_the_last: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    /// The source's own video and sound are copied, not encoded again.
    Copy,
    Encode(Encode),
}

/// An export drawn by the renderer and encoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Encode {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    /// Pictures a second. `None` is the source's own rate.
    pub frame_rate: Option<u32>,
    /// The picture's bits a second. `None` is a quality, not a bitrate.
    pub picture_bits: Option<u64>,
    pub sound: Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// The mix and each track beside it, so the export can be edited
    /// again.
    EveryTrack,
    /// The mix only, as AAC at this many bits a second.
    Mix(u64),
    Silent,
}

/// The edit an export with `options` writes: all of `edit`, or the end of
/// it when only the end was asked for, or when a GIF holds no more.
pub fn trimmed(edit: &Edit, options: &Options) -> Edit {
    let most = match options.format {
        Format::Gif => Some(GIF_SECONDS),
        _ => None,
    };
    let last = match (options.last, most) {
        (Some(last), Some(most)) => Some(last.min(most)),
        (last, most) => last.or(most),
    };
    match last {
        Some(last) if last < edit.length() => last_of(edit, last),
        _ => edit.clone(),
    }
}

/// The last `seconds` of `edit`.
fn last_of(edit: &Edit, seconds: f64) -> Edit {
    let mut skip = (edit.length() - seconds).max(0.);
    let (starts, lengths) = (edit.starts(), edit.lengths());
    let mut parts = Vec::new();
    for (place, part) in edit.parts.iter().enumerate() {
        // As long as the part plays, at its speed, held or backwards (#64).
        let length = lengths[place];
        if skip >= length {
            skip -= length;
            continue;
        }
        let mut kept = *part;
        if skip > 0. {
            let from = edit.source_time(starts[place] + skip);
            if part.is_hold() {
                kept.hold = length - skip;
            } else if part.reversed {
                kept.end = from;
            } else {
                kept.start = from;
            }
        }
        parts.push(kept);
        skip = 0.;
    }
    if parts.is_empty() {
        return edit.clone();
    }
    let mut last = Edit {
        parts,
        ..edit.clone()
    };
    // Added sounds (#70) stay on what they were heard over.
    last.skip_sounds((edit.length() - seconds).max(0.));
    last
}

/// How an edit that runs `length` seconds (already [`trimmed`]) is
/// exported with `options`. `copyable` is whether the edit only trims on
/// key frames (`export::plan`).
pub fn recipe(options: &Options, source: &Source, length: f64, copyable: bool) -> Recipe {
    let length = length.max(0.001);
    if options.format == Format::Gif {
        return gif(source, length);
    }
    let as_the_source = Some(options.format) == source.format
        && options.height.is_none_or(|height| height >= source.height)
        && options.frame_rate.is_none()
        && options.size.is_none();
    if copyable && as_the_source {
        return Recipe {
            work: Work::Copy,
            estimate: (source.bytes as f64 * (length / source.length.max(0.001)).min(1.)) as u64,
            fits_the_last: None,
        };
    }

    // Never taller or faster than the source.
    let height = options
        .height
        .map_or(source.height, |h| h.min(source.height));
    let width = source.width_at(height);
    let frame_rate = options
        .frame_rate
        .filter(|rate| f64::from(*rate) < source.frames_per_second);
    let frames = frame_rate.map_or(source.frames_per_second, f64::from);
    let pixels = f64::from(width) * f64::from(height);
    let encode = Encode {
        format: options.format,
        width,
        height,
        frame_rate,
        picture_bits: None,
        sound: match source.sound_tracks {
            0 => Sound::Silent,
            _ => Sound::EveryTrack,
        },
    };
    // What the picture takes at the quality an export is encoded at: the
    // source's own bits, for fewer pixels, fewer frames and this format.
    let source_pixels = (f64::from(source.width) * f64::from(source.height)).max(1.);
    let quality = source.bits_a_second()
        * (pixels / source_pixels).powf(0.75)
        * (frames / source.frames_per_second.max(1.)).min(1.)
        * options.format.bits()
        / source.format.map_or(1., Format::bits);

    let Some(size) = options.size else {
        return Recipe {
            work: Work::Encode(encode),
            estimate: (quality * length / 8.) as u64,
            fits_the_last: None,
        };
    };
    let budget = size as f64 * BUDGET;
    let a_second = budget * 8. / length;
    let sound = match source.sound_tracks {
        0 => Sound::Silent,
        _ => Sound::Mix(
            SOUND_BITRATES
                .into_iter()
                .find(|bits| *bits as f64 <= a_second * SOUND_SHARE)
                .unwrap_or(SOUND_BITRATES[SOUND_BITRATES.len() - 1]),
        ),
    };
    let sound_bits = match sound {
        Sound::Mix(bits) => bits as f64,
        _ => 0.,
    };
    let thinnest = THINNEST * options.format.bits() * pixels * frames;
    let for_picture = a_second - sound_bits;
    let fits = for_picture >= thinnest;
    // A file that is small already is not blown up to fill the size.
    let bits = for_picture.min(quality.max(thinnest)).max(1.);
    Recipe {
        work: Work::Encode(Encode {
            picture_bits: Some(bits as u64),
            sound,
            ..encode
        }),
        estimate: ((bits + sound_bits) * length / 8.) as u64,
        fits_the_last: (!fits).then(|| {
            let least = SOUND_BITRATES[SOUND_BITRATES.len() - 1] as f64;
            let sound = if sound == Sound::Silent { 0. } else { least };
            (budget * 8. / (thinnest + sound)).floor().max(1.)
        }),
    }
}

fn gif(source: &Source, length: f64) -> Recipe {
    let short = source.width.min(source.height).max(1);
    let scale = (f64::from(GIF_SHORT_SIDE) / f64::from(short)).min(1.);
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    let (width, height) = (side(source.width), side(source.height));
    let frame_rate = (source.frames_per_second > f64::from(GIF_FRAMES) + 0.5).then_some(GIF_FRAMES);
    let frames = frame_rate.map_or(source.frames_per_second, f64::from);
    Recipe {
        work: Work::Encode(Encode {
            format: Format::Gif,
            width,
            height,
            frame_rate,
            picture_bits: None,
            sound: Sound::Silent,
        }),
        estimate: (f64::from(width) * f64::from(height) * frames * length * GIF_BYTES_A_PIXEL)
            as u64,
        fits_the_last: None,
    }
}

/// The picture's bits a second for a second try, when an export encoded
/// at `bits` to fit `size` bytes came out at `made`. `None` when it fits.
pub fn stricter(bits: u64, size: u64, made: u64) -> Option<u64> {
    (made > size).then(|| (bits as f64 * (size as f64 * BUDGET / made as f64) * STRICTER) as u64)
}

/// A size in words: `20 MB`, `1.5 GB`, with 1 MB as 1,000,000 bytes.
pub fn size_text(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1_000_000.;
    if megabytes >= 1000. {
        format!("{:.1} GB", megabytes / 1000.)
    } else if megabytes >= 10. {
        format!("{megabytes:.0} MB")
    } else {
        format!("{megabytes:.1} MB")
    }
}

/// Why an export did not take its original's place. The export is whole
/// and where it was either way, and so is the original.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotReplaced {
    /// There is no whole export to put in the original's place.
    NoExport,
    /// Another program holds the original open.
    InUse,
    /// The Recycle Bin will not take the original.
    Refused,
    Failed(String),
}

impl std::fmt::Display for NotReplaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoExport => f.write_str("the export is not there"),
            Self::InUse => f.write_str("another program has it open"),
            Self::Refused => f.write_str("the Recycle Bin will not take it"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// "Replace the original": sends `original` to `bin` and gives `export`
/// its name, with the export's own ending. Returns where the export is
/// now.
///
/// The original is touched only when `export` is a file that is there,
/// which is why this is called with what a finished export returned. If
/// the export cannot take the name once the original is gone, it stays
/// under its own, and that path is returned.
pub fn replace(bin: &dyn Bin, original: &Path, export: &Path) -> Result<PathBuf, NotReplaced> {
    if !export.is_file() || export == original {
        return Err(NotReplaced::NoExport);
    }
    match bin.take(original) {
        Ok(()) => {}
        Err(BinError::InUse) => return Err(NotReplaced::InUse),
        Err(BinError::Refused) => return Err(NotReplaced::Refused),
        Err(BinError::Failed(why)) => return Err(NotReplaced::Failed(why)),
    }
    let mut target = original.to_path_buf();
    if let Some(extension) = export.extension() {
        target.set_extension(extension);
    }
    match move_without_replacing(export, &target) {
        Ok(()) => Ok(target),
        Err(e) => {
            log::warn!("the export keeps its own name: {e}");
            Ok(export.to_path_buf())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use tempfile::TempDir;

    use super::*;
    use crate::library::testing::FakeBin;

    /// A minute of 1440p at 60 pictures a second, 30 Mbit/s, as H.264
    /// with two sound tracks.
    fn recording() -> Source {
        Source {
            width: 2560,
            height: 1440,
            frames_per_second: 60.,
            bytes: 225_000_000,
            length: 60.,
            format: Some(Format::H264),
            sound_tracks: 2,
        }
    }

    fn options() -> Options {
        Options::of(Path::new("videos/Deadlock/match.mp4"), &recording())
    }

    fn encode(recipe: Recipe) -> Encode {
        match recipe.work {
            Work::Encode(encode) => encode,
            Work::Copy => panic!("the export is copied"),
        }
    }

    #[test]
    fn an_export_starts_beside_the_original_named_edited_as_h264() {
        let options = options();

        assert_eq!(options.name, "match (edited)");
        assert_eq!(options.folder, Path::new("videos/Deadlock"));
        assert_eq!(options.format, Format::H264);
        assert_eq!(
            (options.height, options.frame_rate, options.size),
            (None, None, None)
        );
        assert!(!options.replace);
    }

    #[test]
    fn a_video_too_wide_for_h264_starts_as_hevc() {
        let wide = Source {
            width: 5120,
            ..recording()
        };

        assert_eq!(Options::of(Path::new("a.mp4"), &wide).format, Format::Hevc);
    }

    #[test]
    fn only_heights_and_frame_rates_under_the_source_s_are_offered() {
        assert_eq!(recording().lower_heights(), [1080, 720, 480]);
        assert_eq!(recording().lower_frame_rates(), [30]);
        let small = Source {
            height: 480,
            frames_per_second: 30.,
            ..recording()
        };
        assert_eq!(small.lower_heights(), [0u32; 0]);
        assert_eq!(small.lower_frame_rates(), [0u32; 0]);
        let fast = Source {
            frames_per_second: 59.94,
            ..recording()
        };
        assert_eq!(fast.lower_frame_rates(), [30]);
    }

    #[test]
    fn an_untouched_export_of_a_trim_on_key_frames_is_copied() {
        let recipe = recipe(&options(), &recording(), 30., true);

        assert_eq!(recipe.work, Work::Copy);
        // Half the video is half the file.
        assert_eq!(recipe.estimate, 112_500_000);
    }

    #[test]
    fn anything_chosen_away_from_the_source_is_encoded() {
        let changed = [
            Options {
                format: Format::Hevc,
                ..options()
            },
            Options {
                height: Some(1080),
                ..options()
            },
            Options {
                frame_rate: Some(30),
                ..options()
            },
            Options {
                size: Some(500_000_000),
                ..options()
            },
        ];
        for options in changed {
            let recipe = recipe(&options, &recording(), 60., true);
            assert!(matches!(recipe.work, Work::Encode(_)), "{options:?}");
        }
        // And so is an edit that cannot be copied.
        let recipe = recipe(&options(), &recording(), 60., false);
        assert!(matches!(recipe.work, Work::Encode(_)));
    }

    #[test]
    fn a_lower_height_keeps_the_shape_and_a_higher_one_is_the_source_s() {
        let lower = Options {
            height: Some(720),
            frame_rate: Some(30),
            ..options()
        };
        let made = encode(recipe(&lower, &recording(), 60., false));
        assert_eq!(
            (made.width, made.height, made.frame_rate),
            (1280, 720, Some(30))
        );
        assert_eq!(made.sound, Sound::EveryTrack);
        assert_eq!(made.picture_bits, None);

        let higher = Options {
            height: Some(2160),
            frame_rate: Some(120),
            ..options()
        };
        let made = encode(recipe(&higher, &recording(), 60., false));
        assert_eq!(
            (made.width, made.height, made.frame_rate),
            (2560, 1440, None)
        );
    }

    #[test]
    fn the_estimate_shrinks_with_the_picture_the_rate_and_the_format() {
        let estimate = |options: Options| recipe(&options, &recording(), 60., false).estimate;
        let whole = estimate(options());
        // As the source is: about the source's size.
        assert_eq!(whole, 225_000_000);
        let smaller = estimate(Options {
            height: Some(720),
            ..options()
        });
        let slower = estimate(Options {
            frame_rate: Some(30),
            ..options()
        });
        let hevc = estimate(Options {
            format: Format::Hevc,
            ..options()
        });
        assert!(smaller < whole / 2, "{smaller}");
        assert_eq!(slower, whole / 2);
        assert!(hevc < whole && hevc > whole / 2, "{hevc}");
    }

    #[test]
    fn a_size_sets_the_bits_and_carries_the_mix_only() {
        let sized = Options {
            size: Some(100_000_000),
            ..options()
        };
        let recipe = recipe(&sized, &recording(), 60., false);
        let made = encode(recipe);

        // 92 MB over a minute is 12.27 Mbit/s, less 192 kbit/s of sound.
        assert_eq!(made.sound, Sound::Mix(192_000));
        assert_eq!(made.picture_bits, Some(12_074_666));
        assert_eq!(recipe.estimate, 92_000_000);
        assert_eq!(recipe.fits_the_last, None);
    }

    #[test]
    fn a_video_smaller_than_the_size_is_not_blown_up() {
        let sized = Options {
            size: Some(500_000_000),
            ..options()
        };
        let recipe = recipe(&sized, &recording(), 60., false);

        // The source's own 30 Mbit/s, not the 61 the size has room for.
        assert_eq!(encode(recipe).picture_bits, Some(30_000_000));
        assert!(recipe.estimate < 230_000_000);
    }

    #[test]
    fn a_length_that_cannot_fit_offers_the_end_that_does() {
        let sized = Options {
            size: Some(20_000_000),
            ..options()
        };
        let ten_minutes = Source {
            length: 600.,
            bytes: 2_250_000_000,
            ..recording()
        };
        let recipe = recipe(&sized, &ten_minutes, 600., false);

        // 1440p60 needs 0.035 * 2560 * 1440 * 60 = 7.74 Mbit/s at least,
        // and 64 kbit/s of sound: 18.4 MB hold 18 s of that.
        assert_eq!(recipe.fits_the_last, Some(18.));
        // The offer fits.
        let last = Options {
            last: Some(18.),
            ..sized.clone()
        };
        assert_eq!(recipe_of_last(&last, &ten_minutes).fits_the_last, None);
        // A smaller picture holds more.
        let smaller = Options {
            height: Some(480),
            frame_rate: Some(30),
            ..sized
        };
        let offered = super::recipe(&smaller, &ten_minutes, 600., false).fits_the_last;
        // 852 by 480 at 30: 0.43 Mbit/s and the sound.
        assert_eq!(offered, Some(298.));
    }

    fn recipe_of_last(options: &Options, source: &Source) -> Recipe {
        let edit = Edit::of(Path::new("a.mp4"), Duration::from_secs_f64(source.length));
        recipe(options, source, trimmed(&edit, options).length(), false)
    }

    #[test]
    fn a_gif_is_silent_small_slow_and_the_last_twenty_seconds() {
        let gif = Options {
            format: Format::Gif,
            // Neither applies to a GIF.
            height: Some(1080),
            size: Some(20_000_000),
            ..options()
        };
        let edit = Edit::of(Path::new("a.mp4"), Duration::from_secs(60));
        let written = trimmed(&edit, &gif);
        let made = encode(recipe(&gif, &recording(), written.length(), true));

        assert_eq!(written.parts.len(), 1);
        assert_eq!((written.parts[0].start, written.parts[0].end), (40., 60.));
        assert_eq!((made.width, made.height), (853, 480));
        assert_eq!(made.frame_rate, Some(30));
        assert_eq!(made.sound, Sound::Silent);
        assert_eq!(gif.file_name(1), "match (edited).gif");
    }

    #[test]
    fn a_small_slow_video_s_gif_keeps_its_picture_and_rate() {
        let small = Source {
            width: 320,
            height: 240,
            frames_per_second: 24.,
            ..recording()
        };
        let gif = Options {
            format: Format::Gif,
            ..options()
        };
        let made = encode(recipe(&gif, &small, 2., true));

        assert_eq!((made.width, made.height, made.frame_rate), (320, 240, None));
    }

    #[test]
    fn the_last_seconds_of_an_edit_cross_its_cuts() {
        let mut edit = Edit::of(Path::new("a.mp4"), Duration::from_secs(10));
        edit.split(2.);
        edit.split(4.);
        edit.split(8.);
        // Keeps 0 to 2 s, 4 to 8 s: six seconds.
        edit.delete(&[1, 3]);
        let last = Options {
            last: Some(5.),
            ..options()
        };

        let written = trimmed(&edit, &last);

        let parts: Vec<(f64, f64)> = written.parts.iter().map(|p| (p.start, p.end)).collect();
        assert_eq!(parts, [(1., 2.), (4., 8.)]);
        // More than there is, is all of it.
        let all = Options {
            last: Some(50.),
            ..options()
        };
        assert_eq!(trimmed(&edit, &all), edit);
    }

    #[test]
    fn a_second_try_aims_under_the_size_by_the_first_one_s_miss() {
        assert_eq!(stricter(10_000_000, 20_000_000, 19_999_999), None);
        // A quarter over: 0.92 / 1.25 * 0.9 of the bits.
        assert_eq!(
            stricter(10_000_000, 20_000_000, 25_000_000),
            Some(6_624_000)
        );
    }

    #[test]
    fn sizes_are_said_in_megabytes() {
        assert_eq!(size_text(20_000_000), "20 MB");
        assert_eq!(size_text(1_540_000), "1.5 MB");
        assert_eq!(size_text(2_250_000_000), "2.2 GB");
    }

    #[test]
    fn the_file_takes_the_chosen_name_and_folder_and_never_replaces_one() {
        let folder = TempDir::new().unwrap();
        let options = Options {
            name: "My: best? clip".to_string(),
            folder: folder.path().join("out"),
            ..options()
        };
        fs::create_dir(&options.folder).unwrap();
        let export = |words: &str| {
            let temporary = options.temporary();
            fs::write(&temporary, words).unwrap();
            options.keep(&temporary).unwrap()
        };

        assert_eq!(
            options.temporary(),
            folder.path().join("out").join("My best clip.mp4.part")
        );
        let first = export("first");
        let second = export("second");

        assert_eq!(first, folder.path().join("out").join("My best clip.mp4"));
        assert_eq!(
            second,
            folder.path().join("out").join("My best clip (2).mp4")
        );
        assert_eq!(fs::read_to_string(&first).unwrap(), "first");
        assert!(!options.temporary().exists());
        // A name with nothing a file can be called.
        let unnamed = Options {
            name: " ?? ".to_string(),
            ..options
        };
        assert_eq!(unnamed.file_name(1), "export.mp4");
    }

    /// A folder with an original, its export and a bin.
    fn replacing() -> (TempDir, PathBuf, PathBuf, FakeBin) {
        let folder = TempDir::new().unwrap();
        let original = folder.path().join("match.mkv");
        let export = folder.path().join("match (edited).mp4");
        fs::write(&original, "original").unwrap();
        fs::write(&export, "export").unwrap();
        let bin = FakeBin::new(folder.path().join("bin"));
        (folder, original, export, bin)
    }

    #[test]
    fn replace_bins_the_original_and_gives_the_export_its_name() {
        let (folder, original, export, bin) = replacing();

        let now = replace(&bin, &original, &export).unwrap();

        assert_eq!(now, folder.path().join("match.mp4"));
        assert_eq!(fs::read_to_string(&now).unwrap(), "export");
        assert!(!original.exists() && !export.exists());
        assert_eq!(bin.holds(), ["match.mkv"]);
    }

    #[test]
    fn an_original_is_never_binned_for_an_export_that_is_not_there() {
        let (_folder, original, export, bin) = replacing();
        fs::remove_file(&export).unwrap();

        assert_eq!(
            replace(&bin, &original, &export),
            Err(NotReplaced::NoExport)
        );

        assert_eq!(fs::read_to_string(&original).unwrap(), "original");
        assert!(bin.holds().is_empty());
    }

    #[test]
    fn an_original_the_bin_will_not_take_stays_beside_the_export() {
        let (_folder, original, export, bin) = replacing();
        bin.refuse("match.mkv");

        assert_eq!(replace(&bin, &original, &export), Err(NotReplaced::Refused));

        assert_eq!(fs::read_to_string(&original).unwrap(), "original");
        assert_eq!(fs::read_to_string(&export).unwrap(), "export");
    }

    #[test]
    fn the_last_seconds_of_a_paced_edit_are_counted_as_it_plays() {
        let mut edit = Edit::of(Path::new("a.mp4"), Duration::from_secs(8));
        edit.split(4.0);
        edit.set_speed(&[1], 2.0);
        // Four seconds, then four at twice the speed: two.
        let options = Options {
            last: Some(3.0),
            ..options()
        };
        let last = trimmed(&edit, &options);
        assert!((last.length() - 3.0).abs() < 1e-9, "{}", last.length());
        assert_eq!(last.parts[0].start, 3.0);
        assert_eq!(last.parts[1].speed, 2.0);
    }
}
