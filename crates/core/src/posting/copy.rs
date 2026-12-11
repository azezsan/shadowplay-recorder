//! The part of a video a site takes, the plan for the copy made for it,
//! and where that copy is kept.
//!
//! The recipe is the sharing reference's: H.264 with AAC, at most the
//! site's picture size and 60 frames a second, 12 Mb/s at 1080p scaled by
//! the picture's pixels, and no re-encode for a video that already is all
//! of that. `share` plans the bytes; this adds what only a site asks for.
//!
//! A copy made for a site is not for the user to keep: it goes in the
//! app's data folder ([`FOLDER`]) and is deleted after [`KEPT_FOR`].

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::share::{self, Cut, Plan, Source, Work, time_text};
use crate::site_browser::sites::Limits;

/// The folder in the app's data folder that keeps the copies made for
/// sites.
pub const FOLDER: &str = "posting";
/// How long a copy made for a site is kept.
pub const KEPT_FOR: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// Which handle of the trim strip was moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    Start,
    End,
}

/// The cut when a site is chosen. A cut the user has not touched becomes
/// as long as the site takes, ending at the video's end. One they moved
/// keeps its end and is shortened from the start if it is too long.
pub fn cut_for(cut: Cut, touched: bool, length: Duration, longest: Duration) -> Cut {
    let from = if touched { cut } else { Cut::whole(length) };
    from.last(longest)
}

/// The cut after a handle was moved while a site is chosen: when it grew
/// longer than the site takes, the other handle follows.
pub fn held_to(cut: Cut, longest: Duration, moved: Moved) -> Cut {
    if cut.length() <= longest {
        return cut;
    }
    match moved {
        Moved::Start => Cut {
            start: cut.start,
            end: cut.start + longest,
        },
        Moved::End => cut.last(longest),
    }
}

/// How the copy for a site is made. `plays_everywhere` says the video is
/// already H.264 with AAC sound or none, at normal brightness; only such
/// a video is posted as it is or cut out without re-encoding.
///
/// A part is cut out without re-encoding only when it starts where the
/// video does. A cut-out starts on the key picture at or before its
/// start, so any other part could come out longer than the site takes.
pub fn plan(source: &Source, plays_everywhere: bool, cut: Cut, limits: &Limits) -> Plan {
    let cut = cut.last(limits.longest);
    let short_side = source.width.min(source.height);
    // A frame rate is read as a fraction: 60000/1001 is still 60.
    let fits_picture = short_side <= limits.short_side
        && source.frames_per_second <= limits.frames_per_second + 0.5;
    let planned = share::plan(source, cut, Some(limits.largest));
    let starts_on_a_key_picture = planned.work == Work::AsIs || cut.start.is_zero();
    let mut plan = match planned.work {
        Work::AsIs | Work::CutOut
            if plays_everywhere && fits_picture && starts_on_a_key_picture =>
        {
            return planned;
        }
        Work::AsIs | Work::CutOut => share::encode(source, cut, share::budget(limits.largest)),
        Work::Encode(_) => planned,
    };
    if let Work::Encode(encode) = &mut plan.work {
        let short_side = encode.width.min(encode.height);
        if short_side > limits.short_side {
            let scaled = |side: u32| {
                let side = u64::from(side) * u64::from(limits.short_side) / u64::from(short_side);
                (side as u32 / 2 * 2).max(2)
            };
            (encode.width, encode.height) = (scaled(encode.width), scaled(encode.height));
            let pixels = f64::from(encode.width) * f64::from(encode.height);
            let cap = share::QUALITY_CAP_1080P * pixels / (1920. * 1080.);
            encode.video_bits = encode.video_bits.min(cap as u64);
        }
        encode.frames_per_second = encode.frames_per_second.min(limits.frames_per_second);
    }
    plan
}

/// The file the copy of `cut` of `video` for the site called `site` is
/// kept in, or `None` when the video's own file is posted. The name tells
/// two videos of the same name apart by where they are.
pub fn copy_file(folder: &Path, video: &Path, plan: &Plan, site: &str) -> Option<PathBuf> {
    if plan.work == Work::AsIs {
        return None;
    }
    let name = video.file_stem()?.to_string_lossy();
    let mut place = DefaultHasher::new();
    video.hash(&mut place);
    let part = |time: Duration| time_text(time).replace(':', ".");
    Some(folder.join(format!(
        "{name} ({}-{}) {:08x} {site}.mp4",
        part(plan.cut.start),
        part(plan.cut.end),
        place.finish() as u32,
    )))
}

/// Deletes the copies in `folder` that were made more than [`KEPT_FOR`]
/// before `now`, and says how many went.
pub fn clean_up(folder: &Path, now: SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    let mut deleted = 0;
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|file| Ok(file.is_file() && file.modified()? + KEPT_FOR < now))
            .unwrap_or(false);
        if old && fs::remove_file(entry.path()).is_ok() {
            deleted += 1;
        }
    }
    deleted
}

// ---- Vertical 9:16 (#67) ----

/// How the copy for a site is made when the video goes up in 9:16: always
/// drawn and encoded, at exactly [`WIDTH`](crate::edit::vertical::WIDTH)
/// by [`HEIGHT`](crate::edit::vertical::HEIGHT), with the bits counted on
/// that picture.
pub fn vertical_plan(source: &Source, cut: Cut, limits: &Limits) -> Plan {
    use crate::edit::vertical::{HEIGHT, WIDTH};
    let cut = cut.last(limits.longest);
    let upright = Source {
        width: WIDTH,
        height: HEIGHT,
        ..*source
    };
    let mut plan = share::encode(&upright, cut, share::budget(limits.largest));
    if let Work::Encode(encode) = &mut plan.work {
        // A picture too big for the size is thinner, never smaller.
        (encode.width, encode.height) = (WIDTH, HEIGHT);
        encode.frames_per_second = encode.frames_per_second.min(limits.frames_per_second);
    }
    plan
}

/// The file a 9:16 copy is kept in: the file [`copy_file`] names, marked
/// with how it was made, so that a copy of another shape is never taken
/// for it.
pub fn vertical_file(file: &Path, vertical: crate::edit::vertical::Vertical) -> PathBuf {
    use crate::edit::vertical::Vertical;
    let how = match vertical {
        Vertical::Crop { position } => format!("crop {:.0}", position * 100.),
        Vertical::Blurred => "blurred".to_string(),
    };
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    file.with_file_name(format!("{stem} 9x16 {how}.mp4"))
}

#[cfg(test)]
mod vertical_tests {
    use super::*;
    use crate::edit::vertical::Vertical;
    use crate::share::{SoundPlan, SourceSound};
    use crate::site_browser::sites::{tiktok, x};

    fn recording(width: u32, height: u32) -> Source {
        Source {
            bytes: 80 * 1024 * 1024,
            length: Duration::from_secs(60),
            width,
            height,
            frames_per_second: 120.,
            sound: Some(SourceSound {
                aac: true,
                bits_per_second: 160_000,
            }),
        }
    }

    fn encoded(plan: &Plan) -> share::Encode {
        match plan.work {
            Work::Encode(encode) => encode,
            other => panic!("not re-encoded: {other:?}"),
        }
    }

    #[test]
    fn a_vertical_copy_is_exactly_1080_by_1920_whatever_the_video_is() {
        for (width, height) in [(1920, 1080), (2560, 1440), (3840, 2160), (1280, 720)] {
            let source = recording(width, height);
            let plan = vertical_plan(&source, Cut::whole(source.length), &tiktok::LIMITS);
            let encode = encoded(&plan);
            assert_eq!(
                (encode.width, encode.height),
                (1080, 1920),
                "{width}x{height}"
            );
            assert_eq!(encode.frames_per_second, 60.);
            assert_eq!(encode.video_bits, 12_000_000);
            assert_eq!(encode.sound, SoundPlan::Keep);
        }
    }

    #[test]
    fn a_vertical_copy_keeps_its_size_and_gets_thinner_to_fit_a_site() {
        let source = recording(1920, 1080);
        // Over two minutes for X's 512 MB is plenty; ten seconds for 2 MB
        // is not.
        let tight = Limits {
            largest: 2_000_000,
            ..x::LIMITS
        };
        let cut = Cut {
            start: Duration::from_secs(50),
            end: Duration::from_secs(60),
        };

        let encode = encoded(&vertical_plan(&source, cut, &tight));

        assert_eq!((encode.width, encode.height), (1080, 1920));
        assert!(encode.video_bits < 2_000_000, "{}", encode.video_bits);
    }

    #[test]
    fn a_vertical_copy_is_held_to_the_sites_length() {
        let source = Source {
            length: Duration::from_secs(600),
            ..recording(1920, 1080)
        };
        let plan = vertical_plan(&source, Cut::whole(source.length), &x::LIMITS);
        assert_eq!(plan.cut.length(), x::LIMITS.longest);
    }

    #[test]
    fn a_vertical_copy_is_named_for_how_it_was_made() {
        let file = Path::new("/data/posting/a (0.00.0-0.10.0) 1234abcd tiktok.mp4");
        assert_eq!(
            vertical_file(file, Vertical::Blurred),
            Path::new("/data/posting/a (0.00.0-0.10.0) 1234abcd tiktok 9x16 blurred.mp4")
        );
        assert_eq!(
            vertical_file(file, Vertical::Crop { position: 0.25 }),
            Path::new("/data/posting/a (0.00.0-0.10.0) 1234abcd tiktok 9x16 crop 25.mp4")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::{Encode, SoundPlan, SourceSound};
    use crate::site_browser::sites::x;

    const MB: u64 = 1024 * 1024;

    fn seconds(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    fn cut(start: f64, end: f64) -> Cut {
        Cut {
            start: seconds(start),
            end: seconds(end),
        }
    }

    /// A recording as the built-in recorder makes one: 1080p at 60, with
    /// AAC sound.
    fn recording(length: f64, bytes: u64) -> Source {
        Source {
            bytes,
            length: seconds(length),
            width: 1920,
            height: 1080,
            frames_per_second: 60.,
            sound: Some(SourceSound {
                aac: true,
                bits_per_second: 160_000,
            }),
        }
    }

    fn encoded(plan: &Plan) -> Encode {
        match plan.work {
            Work::Encode(encode) => encode,
            other => panic!("not re-encoded: {other:?}"),
        }
    }

    #[test]
    fn choosing_x_cuts_an_untouched_video_to_its_last_140_seconds() {
        let longest = x::LIMITS.longest;
        let whole = Cut::whole(seconds(600.));
        assert_eq!(
            cut_for(whole, false, seconds(600.), longest),
            cut(460., 600.)
        );
        // A video X takes whole stays whole.
        let short = Cut::whole(seconds(42.5));
        assert_eq!(cut_for(short, false, seconds(42.5), longest), short);
    }

    #[test]
    fn a_cut_the_user_moved_keeps_its_end() {
        let longest = x::LIMITS.longest;
        assert_eq!(
            cut_for(cut(100., 400.), true, seconds(600.), longest),
            cut(260., 400.)
        );
        assert_eq!(
            cut_for(cut(100., 130.), true, seconds(600.), longest),
            cut(100., 130.)
        );
    }

    #[test]
    fn a_handle_dragged_past_the_sites_length_takes_the_other_along() {
        let longest = seconds(140.);
        assert_eq!(
            held_to(cut(50., 400.), longest, Moved::Start),
            cut(50., 190.)
        );
        assert_eq!(
            held_to(cut(260., 500.), longest, Moved::End),
            cut(360., 500.)
        );
        assert_eq!(
            held_to(cut(260., 300.), longest, Moved::End),
            cut(260., 300.)
        );
    }

    #[test]
    fn a_video_that_already_is_what_x_takes_is_posted_as_it_is() {
        let source = recording(60., 80 * MB);
        let whole = Cut::whole(source.length);
        assert_eq!(plan(&source, true, whole, &x::LIMITS).work, Work::AsIs);
        // Its start is cut out, not re-encoded.
        let part = plan(&source, true, cut(0., 30.), &x::LIMITS);
        assert_eq!(part.work, Work::CutOut);
        assert_eq!(part.cut, cut(0., 30.));
    }

    #[test]
    fn a_part_from_the_middle_is_re_encoded_so_that_it_is_no_longer_than_asked() {
        // Cut out as it is, it would start on the key picture before 10 s.
        let source = recording(60., 80 * MB);
        let part = plan(&source, true, cut(10., 30.), &x::LIMITS);
        assert_eq!(part.cut, cut(10., 30.));
        assert_eq!(encoded(&part).video_bits, 12_000_000);
    }

    #[test]
    fn a_video_in_another_codec_is_re_encoded_at_the_references_bitrate() {
        let source = recording(60., 80 * MB);
        let plan = plan(&source, false, Cut::whole(source.length), &x::LIMITS);
        let encode = encoded(&plan);
        assert_eq!((encode.width, encode.height), (1920, 1080));
        assert_eq!(encode.frames_per_second, 60.);
        assert_eq!(encode.video_bits, 12_000_000);
        assert_eq!(encode.sound, SoundPlan::Keep);
    }

    #[test]
    fn a_bigger_picture_comes_down_to_1080_on_its_short_side() {
        let wide = Source {
            width: 3840,
            height: 2160,
            frames_per_second: 120.,
            ..recording(30., 200 * MB)
        };
        let encode = encoded(&plan(&wide, true, Cut::whole(wide.length), &x::LIMITS));
        assert_eq!((encode.width, encode.height), (1920, 1080));
        assert_eq!(encode.frames_per_second, 60.);
        assert_eq!(encode.video_bits, 12_000_000);

        // An ultrawide picture keeps its shape.
        let ultrawide = Source {
            width: 3440,
            height: 1440,
            ..recording(30., 200 * MB)
        };
        let encode = encoded(&plan(
            &ultrawide,
            true,
            Cut::whole(ultrawide.length),
            &x::LIMITS,
        ));
        assert_eq!((encode.width, encode.height), (2580, 1080));
        assert_eq!(
            encode.video_bits, 16_125_000,
            "12 Mb/s scaled by the pixels"
        );

        // A tall picture's short side is its width.
        let tall = Source {
            width: 1440,
            height: 2560,
            ..recording(30., 200 * MB)
        };
        let encode = encoded(&plan(&tall, true, Cut::whole(tall.length), &x::LIMITS));
        assert_eq!((encode.width, encode.height), (1080, 1920));
    }

    #[test]
    fn a_smaller_picture_is_not_made_bigger() {
        let small = Source {
            width: 1280,
            height: 720,
            frames_per_second: 30.,
            ..recording(30., 20 * MB)
        };
        let encode = encoded(&plan(&small, false, Cut::whole(small.length), &x::LIMITS));
        assert_eq!((encode.width, encode.height), (1280, 720));
        assert_eq!(encode.frames_per_second, 30.);
        assert_eq!(encode.video_bits, 5_333_333);
    }

    #[test]
    fn a_frame_rate_just_over_60_as_a_fraction_is_still_60() {
        let source = Source {
            frames_per_second: 60000. / 1000.5,
            ..recording(60., 80 * MB)
        };
        assert_eq!(
            plan(&source, true, Cut::whole(source.length), &x::LIMITS).work,
            Work::AsIs
        );
    }

    #[test]
    fn a_video_over_xs_size_is_re_encoded_to_fit_it() {
        // Two minutes at 50 Mb/s.
        let source = recording(120., 750 * MB);
        let plan = plan(&source, true, Cut::whole(source.length), &x::LIMITS);
        let encode = encoded(&plan);
        assert_eq!(encode.video_bits, 12_000_000);
        assert!(plan.estimate(&source) < x::LIMITS.largest);
    }

    #[test]
    fn a_part_longer_than_x_takes_is_planned_as_its_last_140_seconds() {
        let source = recording(600., 900 * MB);
        let plan = plan(&source, true, Cut::whole(source.length), &x::LIMITS);
        assert_eq!(plan.cut, cut(460., 600.));
        assert_eq!(encoded(&plan).video_bits, 12_000_000);
    }

    #[test]
    fn a_copy_is_named_after_the_video_the_part_and_the_site() {
        let folder = Path::new("data").join(FOLDER);
        let source = recording(60., 80 * MB);
        let video = Path::new("videos").join("Deadlock").join("a match.mp4");
        let part = plan(&source, true, cut(5., 17.3), &x::LIMITS);

        let file = copy_file(&folder, &video, &part, "x").unwrap();

        assert_eq!(file.parent(), Some(folder.as_path()));
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("a match (0.05.0-0.17.3) "), "{name}");
        assert!(name.ends_with(" x.mp4"), "{name}");

        // The same name in another game's folder is another copy.
        let other = Path::new("videos").join("Hollow Mole").join("a match.mp4");
        assert_ne!(copy_file(&folder, &other, &part, "x").unwrap(), file);
        // Another part, and another site, too.
        let longer = plan(&source, true, cut(5., 20.), &x::LIMITS);
        assert_ne!(copy_file(&folder, &video, &longer, "x").unwrap(), file);
        assert_ne!(copy_file(&folder, &video, &part, "tiktok").unwrap(), file);
    }

    #[test]
    fn a_video_posted_as_it_is_has_no_copy() {
        let source = recording(60., 80 * MB);
        let whole = plan(&source, true, Cut::whole(source.length), &x::LIMITS);
        assert_eq!(
            copy_file(Path::new("data"), Path::new("a.mp4"), &whole, "x"),
            None
        );
    }

    #[test]
    fn copies_older_than_three_days_are_deleted_and_newer_ones_kept() {
        let folder = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let day = Duration::from_secs(24 * 60 * 60);
        let put = |name: &str, age: Duration| {
            let path = folder.path().join(name);
            fs::write(&path, "video").unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(now - age).unwrap();
            path
        };
        let old = put("old x.mp4", day * 3 + Duration::from_secs(60));
        let left_over = put("half x.mp4.part", day * 10);
        let recent = put("recent x.mp4", day * 2);
        let new = put("new x.mp4", Duration::ZERO);

        assert_eq!(clean_up(folder.path(), now), 2);

        assert!(!old.exists() && !left_over.exists());
        assert!(recent.exists() && new.exists());
        // Nothing to do, and no folder at all, are both fine.
        assert_eq!(clean_up(folder.path(), now), 0);
        assert_eq!(clean_up(&folder.path().join("none"), now), 0);
    }

    // TikTok (#54).

    #[test]
    fn choosing_tiktok_cuts_an_untouched_video_to_its_last_ten_minutes() {
        use crate::site_browser::sites::tiktok;
        let longest = tiktok::LIMITS.longest;
        assert_eq!(
            cut_for(Cut::whole(seconds(1500.)), false, seconds(1500.), longest),
            cut(900., 1500.)
        );
        let short = Cut::whole(seconds(140.5));
        assert_eq!(cut_for(short, false, seconds(140.5), longest), short);
    }

    #[test]
    fn tiktok_takes_a_large_video_as_it_is_and_brings_a_larger_picture_down() {
        use crate::site_browser::sites::tiktok;
        // Five minutes at 80 Mb/s: far over what X takes, and TikTok
        // enforces no size.
        let large = recording(300., 3000 * MB);
        assert_eq!(
            plan(&large, true, Cut::whole(large.length), &tiktok::LIMITS).work,
            Work::AsIs
        );
        // 4K is within TikTok's 2160 on the short side.
        let four_k = Source {
            width: 3840,
            height: 2160,
            ..recording(60., 400 * MB)
        };
        assert_eq!(
            plan(&four_k, true, Cut::whole(four_k.length), &tiktok::LIMITS).work,
            Work::AsIs
        );
        // 120 frames a second is brought down to 60.
        let fast = Source {
            frames_per_second: 120.,
            ..recording(60., 400 * MB)
        };
        let encode = encoded(&plan(&fast, true, Cut::whole(fast.length), &tiktok::LIMITS));
        assert_eq!((encode.width, encode.height), (1920, 1080));
        assert_eq!(encode.frames_per_second, 60.);
        assert_eq!(encode.video_bits, 12_000_000);
    }
}
