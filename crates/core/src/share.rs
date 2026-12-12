//! Sharing's rules that need no window and no video: the part of a video
//! that is shared, the sizes a copy can be made to fit, and the plan for
//! making one.
//!
//! - A [`Cut`] is the part between the trim strip's two handles. It is
//!   never shorter than [`SHORTEST`] and is kept in tenths of a second.
//! - [`plan`] decides how a copy is made: the file as it is, the cut
//!   copied without re-encoding, or a re-encode at a picture size, frame
//!   rate and bitrate that fit the size. It is a pure function of the
//!   video's facts ([`Source`]), the cut and the [`CopySize`].
//! - [`check`] looks at the copy that was made: one that came out over
//!   the size is made once more, stricter, and then given up on.
//! - [`copy_file`] names a copy in the [`FOLDER`] inside the recordings
//!   folder, after the video, the cut and the size.
//! - [`Remembered`] is the size chosen last, kept in a small file of its
//!   own in the app's data folder.
//!
//! - [`drag`] says what dragging a video into another app hands over.
//!
//! The numbers follow the sharing reference of spec #21, "Copy sized for
//! Discord".

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

// #50: what dragging a video into another app hands over.
pub mod drag;

/// The shortest part that can be shared.
pub const SHORTEST: Duration = Duration::from_secs(1);
/// How many thumbnails the trim strip shows.
pub const STRIP_THUMBNAILS: usize = 10;
/// How long "Copied" stays up.
pub const COPIED_STAYS: Duration = Duration::from_millis(1800);
/// The folder inside the recordings folder that keeps the copies made.
pub const FOLDER: &str = "Shared";
/// Said when a copy is still over the size after the stricter rewrite.
pub const TOO_LONG: &str = "Too long for this size. Choose a shorter part.";

/// The share of a size a copy is planned to fill. The rest is room for
/// the encoder missing its bitrate.
const BUDGET: f64 = 0.92;
/// Sound may take this share of the budget.
const SOUND_SHARE: f64 = 0.10;
/// The AAC bitrates sound is re-encoded at, best first, in bits a second.
const SOUND_BITRATES: [u64; 4] = [192_000, 128_000, 96_000, 64_000];
/// The picture heights a copy steps down through.
const HEIGHTS: [u32; 5] = [2160, 1440, 1080, 720, 480];
/// A picture with fewer bits than this for each pixel of each frame is
/// too thin to look at.
const THINNEST: f64 = 0.035;
/// The most bits a second a 1920 by 1080 picture is given. Other sizes
/// get it in proportion to their pixels.
pub(crate) const QUALITY_CAP_1080P: f64 = 12_000_000.;
/// No copy has more frames a second than this.
const MOST_FRAMES: f64 = 60.;
/// The frame rate a copy drops to when its smallest picture is too thin.
const FEWER_FRAMES: f64 = 30.;
/// How far under the size the stricter rewrite aims, as a share of what
/// the first try's miss asks for.
const STRICTER: f64 = 0.9;

/// The size a copy is made to fit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CopySize {
    /// The video as it is, whatever its size.
    Original,
    /// What Discord takes from anyone.
    #[default]
    Mb20,
    /// What Discord takes with Nitro Basic.
    Mb50,
    /// What Discord takes with Nitro.
    Mb500,
}

impl CopySize {
    /// Every size, in the order they are offered.
    pub const ALL: [CopySize; 4] = [Self::Original, Self::Mb20, Self::Mb50, Self::Mb500];

    /// The size as the panel names it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Mb20 => "20 MB",
            Self::Mb50 => "50 MB",
            Self::Mb500 => "500 MB",
        }
    }

    /// The most bytes a copy may have, with 1 MB as 1,000,000 bytes.
    /// `None` for the original.
    pub fn limit(self) -> Option<u64> {
        match self {
            Self::Original => None,
            Self::Mb20 => Some(20_000_000),
            Self::Mb50 => Some(50_000_000),
            Self::Mb500 => Some(500_000_000),
        }
    }
}

/// The bytes a copy is planned to have under a limit.
pub(crate) fn budget(limit: u64) -> f64 {
    limit as f64 * BUDGET
}

/// The part of a video that is shared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub start: Duration,
    pub end: Duration,
}

impl Cut {
    /// The whole of a video this long.
    pub fn whole(length: Duration) -> Self {
        Self {
            start: Duration::ZERO,
            end: tenths(length),
        }
    }

    pub fn length(self) -> Duration {
        self.end.saturating_sub(self.start)
    }

    /// Whether this is all of a video this long.
    pub fn is_whole(self, length: Duration) -> bool {
        self.start.is_zero() && self.end >= tenths(length)
    }

    /// The cut with its start handle dragged to `to`. The handle stops
    /// [`SHORTEST`] before the end.
    pub fn with_start(self, to: Duration) -> Self {
        Self {
            start: nearest_tenth(to).min(self.end.saturating_sub(SHORTEST)),
            ..self
        }
    }

    /// The cut with its end handle dragged to `to`, in a video this long.
    /// The handle stops [`SHORTEST`] after the start.
    pub fn with_end(self, to: Duration, length: Duration) -> Self {
        let length = tenths(length);
        Self {
            end: nearest_tenth(to).clamp((self.start + SHORTEST).min(length), length),
            ..self
        }
    }

    /// The cut dragged by its middle so that it starts at `start`: it
    /// keeps its length and stops at either end of the video.
    pub fn moved_to(self, start: Duration, length: Duration) -> Self {
        let own = self.length();
        let start = nearest_tenth(start).min(tenths(length).saturating_sub(own));
        Self {
            start,
            end: start + own,
        }
    }

    /// The last `length` of this cut: what "Trim to fit" leaves.
    pub fn last(self, length: Duration) -> Self {
        let length = tenths(length).max(SHORTEST).min(self.length());
        Self {
            start: self.end - length,
            end: self.end,
        }
    }

    /// The cut in words, in tenths of a second: `0:05.0 to 0:17.3 (12.3 s)`.
    pub fn text(self) -> String {
        format!(
            "{} to {} ({:.1} s)",
            time_text(self.start),
            time_text(self.end),
            self.length().as_secs_f64()
        )
    }
}

/// A time rounded down to a tenth of a second.
fn tenths(time: Duration) -> Duration {
    Duration::from_millis((time.as_millis() / 100 * 100) as u64)
}

/// A time rounded to the nearest tenth of a second, which is where a
/// handle stops.
fn nearest_tenth(time: Duration) -> Duration {
    Duration::from_millis(((time.as_millis() + 50) / 100 * 100) as u64)
}

/// A time in tenths of a second: `0:05.0`, `1:02:03.4`.
pub fn time_text(time: Duration) -> String {
    let all = time.as_millis() / 100;
    let (tenth, seconds) = (all % 10, all / 10);
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{tenth}")
    } else {
        format!("{minutes}:{seconds:02}.{tenth}")
    }
}

/// What a plan needs to know of the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    /// The file's size.
    pub bytes: u64,
    pub length: Duration,
    pub width: u32,
    pub height: u32,
    pub frames_per_second: f64,
    /// The first sound track, which is the one a copy carries.
    pub sound: Option<SourceSound>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceSound {
    /// Whether it is AAC, which a copy can carry as it is.
    pub aac: bool,
    pub bits_per_second: u64,
}

/// How a copy is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    /// The part the copy holds.
    pub cut: Cut,
    pub work: Work,
    /// Set when the part asked for is too long for the size at any
    /// picture: the copy holds only this much, from the end.
    pub only_the_last: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    /// Nothing is made: the video's own file is the copy.
    AsIs,
    /// The cut is copied out without re-encoding.
    CutOut,
    Encode(Encode),
}

/// A re-encode to H.264 with AAC.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Encode {
    pub width: u32,
    pub height: u32,
    pub frames_per_second: f64,
    /// The picture's bits a second.
    pub video_bits: u64,
    pub sound: SoundPlan,
    /// This is the one stricter rewrite of a copy that came out too big.
    pub stricter: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundPlan {
    /// The video has no sound.
    Silent,
    /// The sound is copied as it is.
    Keep,
    /// Re-encoded as AAC at this many bits a second.
    Aac(u64),
}

impl Plan {
    /// About how many bytes the copy will have.
    pub fn estimate(&self, source: &Source) -> u64 {
        let seconds = self.cut.length().as_secs_f64();
        match self.work {
            Work::AsIs => source.bytes,
            Work::CutOut => bytes_of(source, self.cut) as u64,
            Work::Encode(encode) => {
                let sound = sound_bits(encode.sound, source);
                ((encode.video_bits + sound) as f64 * seconds / 8.) as u64
            }
        }
    }

    /// What the panel says under the strip when only the end fits.
    pub fn only_the_end_text(&self, size: CopySize) -> Option<String> {
        let fits = self.only_the_last?.as_secs_f64();
        Some(format!(
            "Only the last {} s fit in {}.",
            fits.floor(),
            size.label()
        ))
    }
}

/// The bytes of the video that fall inside `cut`, taking the file as
/// evenly spread over its length.
fn bytes_of(source: &Source, cut: Cut) -> f64 {
    let whole = source.length.as_secs_f64().max(f64::EPSILON);
    source.bytes as f64 * (cut.length().as_secs_f64() / whole).min(1.)
}

fn sound_bits(sound: SoundPlan, source: &Source) -> u64 {
    match sound {
        SoundPlan::Silent => 0,
        SoundPlan::Keep => source.sound.map_or(0, |sound| sound.bits_per_second),
        SoundPlan::Aac(bits) => bits,
    }
}

/// How to make a copy of `cut` of at most `limit` bytes, which is the
/// chosen size's [`CopySize::limit`]. `None` is the original.
pub fn plan(source: &Source, cut: Cut, limit: Option<u64>) -> Plan {
    let whole = cut.is_whole(source.length);
    let untouched = |work| Plan {
        cut,
        work,
        only_the_last: None,
    };
    let Some(limit) = limit else {
        return untouched(if whole { Work::AsIs } else { Work::CutOut });
    };
    let budget = budget(limit);
    // A video that already fits is not re-encoded. The whole file's size
    // is known; a cut's is a guess, so it gets the budget's margin.
    if whole && source.bytes <= limit {
        return untouched(Work::AsIs);
    }
    if !whole && bytes_of(source, cut) <= budget {
        return untouched(Work::CutOut);
    }
    encode(source, cut, budget)
}

/// A re-encode of `cut` into `budget` bytes.
pub(crate) fn encode(source: &Source, cut: Cut, budget: f64) -> Plan {
    let seconds = cut.length().as_secs_f64().max(0.1);
    let a_second = budget * 8. / seconds;
    let sound = match source.sound {
        None => SoundPlan::Silent,
        Some(sound) if sound.aac && sound.bits_per_second as f64 <= a_second * SOUND_SHARE => {
            SoundPlan::Keep
        }
        Some(_) => SoundPlan::Aac(
            SOUND_BITRATES
                .into_iter()
                .find(|bits| *bits as f64 <= a_second * SOUND_SHARE)
                .unwrap_or(SOUND_BITRATES[SOUND_BITRATES.len() - 1]),
        ),
    };
    let for_picture = a_second - sound_bits(sound, source) as f64;
    let frames = source.frames_per_second.clamp(1., MOST_FRAMES);
    let fewer_frames = frames.min(FEWER_FRAMES);

    // The video's own height first, then each step under it; at the
    // smallest, fewer frames.
    let heights = std::iter::once(source.height)
        .chain(HEIGHTS.into_iter().filter(|step| *step < source.height));
    let mut tries: Vec<(u32, f64)> = heights.map(|height| (height, frames)).collect();
    let smallest = tries[tries.len() - 1].0;
    tries.push((smallest, fewer_frames));
    for (height, frames) in tries {
        let width = width_at(source, height);
        let pixels = f64::from(width) * f64::from(height);
        let bits = for_picture.min(QUALITY_CAP_1080P * pixels / (1920. * 1080.));
        if bits / (pixels * frames) >= THINNEST {
            return Plan {
                cut,
                work: Work::Encode(Encode {
                    width,
                    height,
                    frames_per_second: frames,
                    video_bits: bits as u64,
                    sound,
                    stricter: false,
                }),
                only_the_last: None,
            };
        }
    }

    // Too long at any picture: the end is kept, as much of it as fits
    // at the thinnest picture with the least sound.
    let width = width_at(source, smallest);
    let thinnest = THINNEST * f64::from(width) * f64::from(smallest) * fewer_frames;
    let least = SOUND_BITRATES[SOUND_BITRATES.len() - 1];
    let sound = match sound {
        SoundPlan::Keep if sound_bits(sound, source) <= least => sound,
        SoundPlan::Silent => sound,
        _ => SoundPlan::Aac(least),
    };
    let fits = budget * 8. / (thinnest + sound_bits(sound, source) as f64);
    let cut = cut.last(Duration::from_secs_f64(fits));
    Plan {
        cut,
        work: Work::Encode(Encode {
            width,
            height: smallest,
            frames_per_second: fewer_frames,
            video_bits: thinnest as u64,
            sound,
            stricter: false,
        }),
        only_the_last: Some(cut.length()),
    }
}

/// The width that keeps the video's shape at `height`, made even.
fn width_at(source: &Source, height: u32) -> u32 {
    if height == source.height {
        return source.width;
    }
    let width = u64::from(source.width) * u64::from(height) / u64::from(source.height.max(1));
    (width as u32 / 2 * 2).max(2)
}

/// What to do with a copy that was made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Checked {
    /// It fits: it is the copy.
    Fits,
    /// It came out over the size: make it again with this plan.
    Again(Plan),
    /// Still over the size after the stricter rewrite. The part is too
    /// long; the last `fits` of it would do.
    TooLong { fits: Duration },
}

/// Looks at a copy of `made` bytes, made with `plan` to fit `limit`.
pub fn check(source: &Source, plan: &Plan, limit: Option<u64>, made: u64) -> Checked {
    let Some(limit) = limit else {
        return Checked::Fits;
    };
    let budget = budget(limit);
    if made <= limit {
        return Checked::Fits;
    }
    match plan.work {
        // The guess of the cut's size was wrong: fit it by re-encoding.
        Work::AsIs | Work::CutOut => Checked::Again(encode(source, plan.cut, budget)),
        Work::Encode(first) if !first.stricter => {
            let aim = budget / made as f64 * STRICTER;
            Checked::Again(Plan {
                work: Work::Encode(Encode {
                    video_bits: (first.video_bits as f64 * aim) as u64,
                    stricter: true,
                    ..first
                }),
                ..*plan
            })
        }
        Work::Encode(_) => Checked::TooLong {
            fits: plan
                .cut
                .length()
                .mul_f64(budget / made as f64 * STRICTER)
                .max(SHORTEST),
        },
    }
}

/// The file a copy made with `plan` to fit `size` is kept in: in the
/// [`FOLDER`] of the recordings folder, named after the video, the part,
/// where the video is ([`place_tag`]) and the size, as in
/// `Deadlock match 42 (0.05.0-0.17.3) 1f2e3d4c 20 MB.mp4`. `None` when
/// nothing is made because the video's own file is the copy.
pub fn copy_file(
    recordings_folder: &Path,
    video: &Path,
    source: &Source,
    plan: &Plan,
    size: CopySize,
) -> Option<PathBuf> {
    if plan.work == Work::AsIs {
        return None;
    }
    let mut name = video.file_stem()?.to_string_lossy().into_owned();
    if !plan.cut.is_whole(source.length) {
        let part = |time: Duration| time_text(time).replace(':', ".");
        name += &format!(" ({}-{})", part(plan.cut.start), part(plan.cut.end));
    }
    name += &format!(" {}", place_tag(video));
    if size != CopySize::Original {
        name += &format!(" {}", size.label());
    }
    Some(recordings_folder.join(FOLDER).join(name + ".mp4"))
}

/// What decides whether a video plays wherever it is pasted or dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    /// The picture is H.264.
    pub h264: bool,
    pub hdr: bool,
}

impl Picture {
    /// H.264 at normal brightness: what Discord, a browser and a phone
    /// all play.
    pub fn plays_anywhere(self) -> bool {
        self.h264 && !self.hdr
    }
}

/// What a copy's name ends with when it was re-encoded only because the
/// video would not play everywhere as it is.
pub const CONVERTED: &str = " H.264";

/// How Copy and a drag make a copy of `cut` of `video` at `size`, and the
/// file it is kept in (`None` when the video's own file is the copy).
/// `limit` is the size's limit in bytes, as for [`plan`].
///
/// A copy is H.264 with AAC. A video that is H.264 at normal brightness
/// follows [`plan`]: its own file, a part cut out, or a re-encode to fit
/// the size. Any other video (HEVC, AV1, HDR) is never handed over as it
/// is: where [`plan`] would not re-encode it, it is re-encoded to H.264
/// all the same, at the reference's quality or inside the size. Such a
/// copy has [`CONVERTED`] in its name, so that it is not taken for a part
/// cut out of the same video without re-encoding.
pub fn copied(
    recordings_folder: &Path,
    video: &Path,
    source: &Source,
    picture: Picture,
    cut: Cut,
    size: CopySize,
    limit: Option<u64>,
) -> (Plan, Option<PathBuf>) {
    let planned = plan(source, cut, limit);
    let converted = !picture.plays_anywhere() && !matches!(planned.work, Work::Encode(_));
    if !converted {
        let copy = copy_file(recordings_folder, video, source, &planned, size);
        return (planned, copy);
    }
    // With no size to fit there is room for the reference's quality.
    let room = limit.map_or(f64::INFINITY, budget);
    let plan = encode(source, cut, room);
    let copy = copy_file(recordings_folder, video, source, &plan, size).map(|file| {
        let mut name = file.file_stem().unwrap_or_default().to_os_string();
        name.push(CONVERTED);
        name.push(".mp4");
        file.with_file_name(name)
    });
    (plan, copy)
}

/// Eight hex digits that tell two videos of the same name apart by where
/// they are, for the names of the copies made of them. The same for the
/// same path in every version of the app (FNV-1a).
pub fn place_tag(video: &Path) -> String {
    let hash = video
        .to_string_lossy()
        .bytes()
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    format!("{hash:08x}")
}

/// Whether `copy` can stand in for a new copy of `video`: it exists, has
/// something in it and was made after the video last changed.
pub fn can_reuse(copy: &Path, video: &Path) -> bool {
    let changed =
        |file: &Path| fs::metadata(file).and_then(|file| Ok((file.len(), file.modified()?)));
    match (changed(copy), changed(video)) {
        (Ok((bytes, copied)), Ok((_, made))) => bytes > 0 && copied >= made,
        _ => false,
    }
}

/// What the share panel remembers between videos and between runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remembered {
    /// The size last chosen for Copy.
    pub size: CopySize,
}

impl Remembered {
    /// What was saved in `file`, or the defaults if nothing usable is
    /// there.
    pub fn load(file: &Path) -> Self {
        fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the file whole, so a crash cannot leave half of it.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let part = file.with_extension("part");
        fs::write(&part, serde_json::to_string_pretty(self)?)?;
        fs::rename(part, file)
    }
}

// Send to phone (#51).

pub mod phone;

// #58: the temporary link.
pub mod link;

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    fn cut(start: f64, end: f64) -> Cut {
        Cut {
            start: seconds(start),
            end: seconds(end),
        }
    }

    const AAC_160: Option<SourceSound> = Some(SourceSound {
        aac: true,
        bits_per_second: 160_000,
    });
    const OPUS_128: Option<SourceSound> = Some(SourceSound {
        aac: false,
        bits_per_second: 128_000,
    });

    /// A minute of 1080p60 at 12 Mb/s with AAC sound: 90 MB.
    fn a_minute() -> Source {
        Source {
            bytes: 90_000_000,
            length: seconds(60.),
            width: 1920,
            height: 1080,
            frames_per_second: 60.,
            sound: AAC_160,
        }
    }

    /// Ten minutes of 1440p60 with Opus sound: 3 GB.
    fn ten_minutes() -> Source {
        Source {
            bytes: 3_000_000_000,
            length: seconds(600.),
            width: 2560,
            height: 1440,
            frames_per_second: 60.,
            sound: OPUS_128,
        }
    }

    fn encode(
        width: u32,
        height: u32,
        frames_per_second: f64,
        video_bits: u64,
        sound: SoundPlan,
    ) -> Work {
        Work::Encode(Encode {
            width,
            height,
            frames_per_second,
            video_bits,
            sound,
            stricter: false,
        })
    }

    #[test]
    fn the_plan_follows_the_reference_s_numbers() {
        use CopySize::*;
        let whole_minute = cut(0., 60.);
        let whole_ten = cut(0., 600.);
        // Each expected figure is worked out by hand from the reference:
        // 92% of the size as the budget, at most 10% of it for sound,
        // 12 Mb/s at 1080p as the cap, and 0.035 bits a pixel as the
        // thinnest picture.
        let table: [(&str, Source, Cut, CopySize, Cut, Work); 12] = [
            (
                "the original, whole, is the file itself",
                a_minute(),
                whole_minute,
                Original,
                whole_minute,
                Work::AsIs,
            ),
            (
                "a cut of the original is copied without re-encoding",
                a_minute(),
                cut(10., 20.),
                Original,
                cut(10., 20.),
                Work::CutOut,
            ),
            (
                "a video under the size is not re-encoded",
                a_minute(),
                whole_minute,
                Mb500,
                whole_minute,
                Work::AsIs,
            ),
            (
                "a cut that fits is copied without re-encoding: 5 s of 12 Mb/s is 7.5 MB",
                a_minute(),
                cut(0., 5.),
                Mb20,
                cut(0., 5.),
                Work::CutOut,
            ),
            (
                "20 s in 20 MB: 7.36 Mb/s less the sound kept, still 1080p60",
                a_minute(),
                cut(10., 30.),
                Mb20,
                cut(10., 30.),
                encode(1920, 1080, 60., 7_200_000, SoundPlan::Keep),
            ),
            (
                "60 s in 20 MB: 2.29 Mb/s is too thin for 1080p, enough for 720p",
                a_minute(),
                whole_minute,
                Mb20,
                whole_minute,
                encode(1280, 720, 60., 2_293_333, SoundPlan::Keep),
            ),
            (
                "60 s in 50 MB stays at 1080p",
                a_minute(),
                whole_minute,
                Mb50,
                whole_minute,
                encode(1920, 1080, 60., 5_973_333, SoundPlan::Keep),
            ),
            (
                "sound that is not AAC is re-encoded, at the best rate under a tenth",
                ten_minutes(),
                whole_ten,
                Mb500,
                whole_ten,
                encode(1920, 1080, 60., 5_941_333, SoundPlan::Aac(192_000)),
            ),
            (
                "300 s in 50 MB steps down to 480p, sound at 96 kb/s",
                ten_minutes(),
                cut(100., 400.),
                Mb50,
                cut(100., 400.),
                encode(852, 480, 60., 1_130_666, SoundPlan::Aac(96_000)),
            ),
            (
                "500 s in 50 MB is too thin for 480p60 and drops to 30 frames",
                ten_minutes(),
                cut(0., 500.),
                Mb50,
                cut(0., 500.),
                encode(852, 480, 30., 672_000, SoundPlan::Aac(64_000)),
            ),
            (
                "600 s in 20 MB: only the last 298.3 s fit at the thinnest picture",
                ten_minutes(),
                whole_ten,
                Mb20,
                cut(301.7, 600.),
                encode(852, 480, 30., 429_408, SoundPlan::Aac(64_000)),
            ),
            (
                "the bitrate never passes the quality cap: 5.33 Mb/s at 720p",
                Source {
                    bytes: 60_000_000,
                    length: seconds(10.),
                    width: 1280,
                    height: 720,
                    frames_per_second: 30.,
                    sound: None,
                },
                cut(0., 10.),
                Mb50,
                cut(0., 10.),
                encode(1280, 720, 30., 5_333_333, SoundPlan::Silent),
            ),
        ];

        for (what, source, asked, size, copied, work) in table {
            let plan = plan(&source, asked, size.limit());

            assert_eq!(plan.cut, copied, "{what}");
            assert_eq!(plan.work, work, "{what}");
            let only_the_end = (copied != asked).then(|| copied.length());
            assert_eq!(plan.only_the_last, only_the_end, "{what}");
        }
    }

    #[test]
    fn a_plan_that_keeps_only_the_end_says_how_much() {
        let plan = plan(&ten_minutes(), cut(0., 600.), CopySize::Mb20.limit());

        assert_eq!(
            plan.only_the_end_text(CopySize::Mb20).as_deref(),
            Some("Only the last 298 s fit in 20 MB.")
        );
        let fits = super::plan(&a_minute(), cut(0., 60.), CopySize::Mb20.limit());
        assert_eq!(fits.only_the_end_text(CopySize::Mb20), None);
    }

    #[test]
    fn the_estimate_is_the_file_the_cut_s_share_or_the_planned_bits() {
        let source = a_minute();
        let estimate =
            |asked: Cut, size: CopySize| plan(&source, asked, size.limit()).estimate(&source);

        assert_eq!(estimate(cut(0., 60.), CopySize::Original), 90_000_000);
        assert_eq!(estimate(cut(10., 20.), CopySize::Original), 15_000_000);
        // 20 s at 7.2 Mb/s of picture and 160 kb/s of sound.
        assert_eq!(estimate(cut(10., 30.), CopySize::Mb20), 18_400_000);
    }

    #[test]
    fn a_copy_over_the_size_is_made_once_more_stricter_and_then_given_up() {
        let source = a_minute();
        let mb20 = CopySize::Mb20.limit();
        let first = plan(&source, cut(0., 60.), mb20);

        assert_eq!(check(&source, &first, mb20, 20_000_000), Checked::Fits);
        // 23 MB against a budget of 18.4 MB: the picture gets 0.8 of the
        // bits it had, less a tenth.
        let Checked::Again(second) = check(&source, &first, mb20, 23_000_000) else {
            panic!("the first miss is tried again");
        };
        assert_eq!(second.cut, first.cut);
        assert_eq!(
            second.work,
            Work::Encode(Encode {
                width: 1280,
                height: 720,
                frames_per_second: 60.,
                video_bits: 1_651_199,
                sound: SoundPlan::Keep,
                stricter: true,
            })
        );
        // Still over: 18.4 / 21 of a minute, less a tenth, would fit.
        assert_eq!(
            check(&source, &second, mb20, 21_000_000),
            Checked::TooLong {
                fits: seconds(47.314285714)
            }
        );
        assert_eq!(check(&source, &second, mb20, 19_999_999), Checked::Fits);
    }

    #[test]
    fn a_cut_copied_out_that_came_out_over_the_size_is_re_encoded() {
        let source = a_minute();
        let mb20 = CopySize::Mb20.limit();
        let cut_out = plan(&source, cut(0., 5.), mb20);
        assert_eq!(cut_out.work, Work::CutOut);

        let Checked::Again(again) = check(&source, &cut_out, mb20, 20_000_001) else {
            panic!("a cut over the size is tried again");
        };

        // 5 s in 18.4 MB is more than the cap of 12 Mb/s.
        assert_eq!(
            again.work,
            encode(1920, 1080, 60., 12_000_000, SoundPlan::Keep)
        );
    }

    #[test]
    fn the_original_is_never_checked_against_a_size() {
        let source = a_minute();
        let original = plan(&source, cut(0., 5.), None);

        assert_eq!(check(&source, &original, None, u64::MAX), Checked::Fits);
    }

    #[test]
    fn the_handles_stop_a_second_apart_and_at_the_video_s_ends() {
        let length = seconds(60.);
        let whole = Cut::whole(length);
        assert_eq!(whole, cut(0., 60.));
        assert!(whole.is_whole(length));

        assert_eq!(whole.with_start(seconds(12.34)), cut(12.3, 60.));
        assert_eq!(whole.with_start(seconds(59.8)), cut(59., 60.));
        assert_eq!(whole.with_end(seconds(30.06), length), cut(0., 30.1));
        assert_eq!(whole.with_end(seconds(29.9999), length), cut(0., 30.));
        assert_eq!(whole.with_end(seconds(0.2), length), cut(0., 1.));
        assert_eq!(whole.with_end(seconds(90.), length), cut(0., 60.));
        assert!(!cut(0., 59.9).is_whole(length));
        assert!(!cut(0.1, 60.).is_whole(length));
    }

    #[test]
    fn a_drag_by_the_middle_moves_the_whole_cut_and_keeps_its_length() {
        let length = seconds(60.);
        let part = cut(10., 25.5);

        assert_eq!(part.moved_to(seconds(20.), length), cut(20., 35.5));
        assert_eq!(part.moved_to(Duration::ZERO, length), cut(0., 15.5));
        assert_eq!(part.moved_to(seconds(58.), length), cut(44.5, 60.));
    }

    #[test]
    fn trim_to_fit_keeps_the_end() {
        assert_eq!(cut(10., 60.).last(seconds(20.36)), cut(39.7, 60.));
        assert_eq!(cut(10., 60.).last(seconds(0.2)), cut(59., 60.));
        assert_eq!(cut(10., 12.).last(seconds(30.)), cut(10., 12.));
    }

    #[test]
    fn a_cut_is_said_in_tenths_of_a_second() {
        assert_eq!(cut(5., 17.3).text(), "0:05.0 to 0:17.3 (12.3 s)");
        assert_eq!(time_text(seconds(3723.45)), "1:02:03.4");
    }

    #[test]
    fn the_sizes_are_original_20_50_and_500_mb_of_a_million_bytes() {
        let offered: Vec<(&str, Option<u64>)> = CopySize::ALL
            .iter()
            .map(|size| (size.label(), size.limit()))
            .collect();

        assert_eq!(
            offered,
            [
                ("Original", None),
                ("20 MB", Some(20_000_000)),
                ("50 MB", Some(50_000_000)),
                ("500 MB", Some(500_000_000)),
            ]
        );
    }

    #[test]
    fn copies_of_two_videos_of_the_same_name_are_kept_apart() {
        let source = a_minute();
        let recordings = Path::new("recordings");
        let plan = plan(&source, cut(5., 17.3), CopySize::Mb20.limit());
        let copy = |video: &str| {
            copy_file(recordings, Path::new(video), &source, &plan, CopySize::Mb20).unwrap()
        };

        let deadlock = copy("recordings/Deadlock/clip.mp4");
        assert_ne!(deadlock, copy("recordings/Elden Ring/clip.mp4"));
        assert_eq!(deadlock, copy("recordings/Deadlock/clip.mp4"));
        // The tag is the same in every version of the app.
        assert_eq!(
            place_tag(Path::new("recordings/Deadlock/clip.mp4")),
            "6a1890f7"
        );
    }

    #[test]
    fn a_copy_is_named_with_the_part_and_the_size_in_the_shared_folder() {
        let source = a_minute();
        let recordings = Path::new("recordings");
        let video = Path::new("recordings/Deadlock/Deadlock 2026-12-10 21-03-11 match 42.mp4");
        let named = |asked: Cut, size: CopySize| {
            let plan = plan(&source, asked, size.limit());
            copy_file(recordings, video, &source, &plan, size)
        };
        let shared = |name: &str| Some(recordings.join("Shared").join(name));

        assert_eq!(
            named(cut(5., 17.3), CopySize::Mb20),
            shared("Deadlock 2026-12-10 21-03-11 match 42 (0.05.0-0.17.3) 700173cd 20 MB.mp4")
        );
        assert_eq!(
            named(cut(0., 60.), CopySize::Mb20),
            shared("Deadlock 2026-12-10 21-03-11 match 42 700173cd 20 MB.mp4")
        );
        assert_eq!(
            named(cut(5., 17.3), CopySize::Original),
            shared("Deadlock 2026-12-10 21-03-11 match 42 (0.05.0-0.17.3) 700173cd.mp4")
        );
        // The video's own file is the copy: nothing is made.
        assert_eq!(named(cut(0., 60.), CopySize::Original), None);
        assert_eq!(named(cut(0., 60.), CopySize::Mb500), None);
    }

    #[test]
    fn a_copy_is_no_recording_to_the_retention_rule() {
        let name = "Deadlock 2026-12-10 21-03-11 match 42 (0.05.0-0.17.3) 700173cd 20 MB";

        assert_eq!(crate::recording_name::read(name), None);
        assert_eq!(
            crate::recording_name::read("Deadlock 2026-12-10 21-03-11 match 42 700173cd 20 MB"),
            None
        );
    }

    #[test]
    fn a_copy_is_reused_only_while_it_is_newer_than_the_video() {
        let folder = tempfile::tempdir().unwrap();
        let video = folder.path().join("video.mp4");
        let copy = folder.path().join("copy.mp4");
        fs::write(&video, b"video").unwrap();
        assert!(!can_reuse(&copy, &video), "there is no copy yet");

        fs::write(&copy, b"copy").unwrap();
        assert!(can_reuse(&copy, &video));

        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        let file = fs::File::options().write(true).open(&video).unwrap();
        file.set_modified(later).unwrap();
        assert!(!can_reuse(&copy, &video), "the video changed since");

        fs::write(&copy, b"").unwrap();
        assert!(!can_reuse(&copy, &copy), "an empty copy is no copy");
    }

    #[test]
    fn the_chosen_size_is_remembered_in_its_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("data").join("share.json");
        assert_eq!(Remembered::load(&file).size, CopySize::Mb20);

        let chosen = Remembered {
            size: CopySize::Mb500,
        };
        chosen.save(&file).unwrap();

        assert_eq!(Remembered::load(&file), chosen);
        fs::write(&file, "not json").unwrap();
        assert_eq!(Remembered::load(&file), Remembered::default());
    }
}
