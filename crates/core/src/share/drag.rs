//! Dragging a video out of the window into another app: which file is
//! handed over, and when a press of the mouse has become a drag.
//!
//! - A drag hands over a file that already exists, as a copy: the app it
//!   is dropped on gets its own, and the library keeps the video.
//! - A video that is H.264 at normal brightness plays wherever it is
//!   dropped, so a drag follows the plan Copy follows
//!   ([`plan`](super::plan)): the video's own file, a part cut out, or a
//!   re-encode to fit a size.
//! - Any other video (HEVC, AV1, HDR) is never handed over as it is. Where
//!   Copy's plan would not re-encode it, it is re-encoded to H.264 all the
//!   same, at the reference's quality or inside the size. Such a copy has
//!   [`CONVERTED`] in its name, so that it is not taken for the part Copy
//!   cut out of the same video without re-encoding.
//! - A copy that is not there yet is made first; the drag that asked for
//!   it hands nothing over, and the next one hands the copy over
//!   ([`Dragged::ready`]).

use std::path::{Path, PathBuf};

use super::{CopySize, Cut, Plan, Source, Work, budget, can_reuse, copy_file, encode};

/// How far the mouse moves with its button down before the press is a
/// drag and no longer a click, in pixels.
pub const DRAG_AFTER: f32 = 6.;
/// What a copy's name ends with when it was re-encoded only because the
/// video would not play where it is dropped.
pub const CONVERTED: &str = " H.264";

/// Whether a press that has moved this far, in pixels, is a drag.
pub fn is_drag(across: f32, down: f32) -> bool {
    across.hypot(down) >= DRAG_AFTER
}

/// What decides whether a video plays wherever it is dropped.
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

/// What a drag hands over.
#[derive(Clone, Debug, PartialEq)]
pub struct Dragged {
    /// How the copy is made. [`Work::AsIs`] when nothing is.
    pub plan: Plan,
    /// The file the copy is kept in. `None` when the video's own file is
    /// handed over.
    pub copy: Option<PathBuf>,
}

impl Dragged {
    /// The file to hand over now, if it is there: the video itself, or
    /// the copy made before. `None` when the copy has to be made first.
    pub fn ready(&self, video: &Path) -> Option<PathBuf> {
        match &self.copy {
            None => Some(video.to_path_buf()),
            Some(copy) => can_reuse(copy, video).then(|| copy.clone()),
        }
    }
}

/// What dragging `cut` of `video` at `size` hands over. `limit` is the
/// size's limit in bytes, as for [`plan`](super::plan).
pub fn dragged(
    recordings_folder: &Path,
    video: &Path,
    source: &Source,
    picture: Picture,
    cut: Cut,
    size: CopySize,
    limit: Option<u64>,
) -> Dragged {
    let planned = super::plan(source, cut, limit);
    let converted = !picture.plays_anywhere() && !matches!(planned.work, Work::Encode(_));
    if !converted {
        return Dragged {
            copy: copy_file(recordings_folder, video, source, &planned, size),
            plan: planned,
        };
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
    Dragged { plan, copy }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, SystemTime};

    use tempfile::TempDir;

    use super::super::{Encode, FOLDER, SoundPlan, SourceSound};
    use super::*;

    const H264: Picture = Picture {
        h264: true,
        hdr: false,
    };
    const HEVC: Picture = Picture {
        h264: false,
        hdr: false,
    };
    const HDR: Picture = Picture {
        h264: true,
        hdr: true,
    };

    fn seconds(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    /// A minute of 1080p60 with AAC sound: 90 MB.
    fn a_minute() -> Source {
        Source {
            bytes: 90_000_000,
            length: seconds(60.),
            width: 1920,
            height: 1080,
            frames_per_second: 60.,
            sound: Some(SourceSound {
                aac: true,
                bits_per_second: 160_000,
            }),
        }
    }

    fn whole() -> Cut {
        Cut::whole(seconds(60.))
    }

    fn drag(source: &Source, picture: Picture, cut: Cut, size: CopySize) -> Dragged {
        dragged(
            Path::new("videos"),
            Path::new("videos/Deadlock/Deadlock match 42.mp4"),
            source,
            picture,
            cut,
            size,
            size.limit(),
        )
    }

    fn shared(name: &str) -> Option<PathBuf> {
        Some(Path::new("videos").join("Shared").join(name))
    }

    fn encode_of(dragged: &Dragged) -> Encode {
        match dragged.plan.work {
            Work::Encode(encode) => encode,
            other => panic!("not re-encoded: {other:?}"),
        }
    }

    #[test]
    fn a_press_is_a_drag_once_it_has_moved_six_pixels_any_way() {
        assert!(!is_drag(0., 0.));
        assert!(!is_drag(5., 0.));
        assert!(!is_drag(-4., 4.));
        assert!(is_drag(6., 0.));
        assert!(is_drag(0., -6.));
        assert!(is_drag(-5., 5.));
    }

    #[test]
    fn an_h264_video_at_normal_brightness_is_handed_over_as_it_is() {
        let dragged = drag(&a_minute(), H264, whole(), CopySize::Original);

        assert_eq!(dragged.plan.work, Work::AsIs);
        assert_eq!(dragged.copy, None);
        let video = Path::new("anywhere/a.mp4");
        assert_eq!(dragged.ready(video), Some(video.to_path_buf()));
    }

    #[test]
    fn an_hevc_video_gets_an_h264_copy_at_the_reference_s_quality() {
        let dragged = drag(&a_minute(), HEVC, whole(), CopySize::Original);

        // The video's own picture and frame rate, 12 Mb/s at 1080p, and
        // AAC sound kept as it is.
        assert_eq!(
            dragged.plan.work,
            Work::Encode(Encode {
                width: 1920,
                height: 1080,
                frames_per_second: 60.,
                video_bits: 12_000_000,
                sound: SoundPlan::Keep,
                stricter: false,
            })
        );
        assert_eq!(dragged.plan.cut, whole());
        assert_eq!(dragged.copy, shared("Deadlock match 42 H.264.mp4"));
    }

    #[test]
    fn an_hdr_video_gets_a_copy_even_when_it_is_h264() {
        let dragged = drag(&a_minute(), HDR, whole(), CopySize::Original);

        assert_eq!(encode_of(&dragged).video_bits, 12_000_000);
        assert_eq!(dragged.copy, shared("Deadlock match 42 H.264.mp4"));
    }

    #[test]
    fn the_copy_s_bitrate_follows_the_number_of_pixels_and_other_sound_becomes_aac() {
        let source = Source {
            width: 3840,
            height: 2160,
            frames_per_second: 120.,
            sound: Some(SourceSound {
                aac: false,
                bits_per_second: 128_000,
            }),
            ..a_minute()
        };

        let encode = encode_of(&drag(&source, HEVC, whole(), CopySize::Original));

        // Four times the pixels of 1080p; no copy has more than 60
        // frames a second.
        assert_eq!((encode.width, encode.height), (3840, 2160));
        assert_eq!(encode.video_bits, 48_000_000);
        assert_eq!(encode.frames_per_second, 60.);
        assert_eq!(encode.sound, SoundPlan::Aac(192_000));
    }

    #[test]
    fn a_part_of_an_hevc_video_is_re_encoded_where_copy_would_cut_it_out() {
        let cut = Cut {
            start: seconds(5.),
            end: seconds(17.3),
        };

        let h264 = drag(&a_minute(), H264, cut, CopySize::Original);
        let hevc = drag(&a_minute(), HEVC, cut, CopySize::Original);

        assert_eq!(h264.plan.work, Work::CutOut);
        assert_eq!(h264.copy, shared("Deadlock match 42 (0.05.0-0.17.3).mp4"));
        assert_eq!(encode_of(&hevc).video_bits, 12_000_000);
        assert_eq!(hevc.plan.cut, cut);
        assert_eq!(
            hevc.copy,
            shared("Deadlock match 42 (0.05.0-0.17.3) H.264.mp4")
        );
    }

    #[test]
    fn a_video_re_encoded_to_fit_a_size_is_the_copy_that_copy_makes() {
        // 90 MB does not fit 20 MB, so Copy re-encodes it to H.264
        // whatever it was.
        let hevc = drag(&a_minute(), HEVC, whole(), CopySize::Mb20);

        assert_eq!(
            hevc.plan,
            super::super::plan(&a_minute(), whole(), CopySize::Mb20.limit())
        );
        assert_eq!(hevc.copy, shared("Deadlock match 42 20 MB.mp4"));
    }

    #[test]
    fn an_hevc_video_that_fits_the_size_is_re_encoded_inside_it() {
        // Ten seconds, 5 MB: Copy would hand the file over as it is.
        let source = Source {
            bytes: 5_000_000,
            length: seconds(10.),
            ..a_minute()
        };
        let cut = Cut::whole(seconds(10.));

        let dragged = drag(&source, HEVC, cut, CopySize::Mb20);

        // 12 Mb/s for ten seconds is 15 MB, inside 92% of 20 MB.
        let encode = encode_of(&dragged);
        assert_eq!(encode.video_bits, 12_000_000);
        assert_eq!(dragged.copy, shared("Deadlock match 42 20 MB H.264.mp4"));

        // A minute of it would not fit at that quality, and is given
        // what the size has room for.
        let source = Source {
            bytes: 15_000_000,
            ..a_minute()
        };
        let encode = encode_of(&drag(&source, HEVC, whole(), CopySize::Mb20));
        let bytes = (encode.video_bits + 160_000) * 60 / 8;
        assert!(bytes <= 18_400_000, "{bytes}");
        assert!(bytes > 17_000_000, "{bytes}");
    }

    #[test]
    fn a_copy_is_handed_over_only_once_it_is_there_and_newer_than_the_video() {
        let dir = TempDir::new().unwrap();
        let video = dir.path().join("a.mp4");
        fs::write(&video, b"video").unwrap();
        let dragged = dragged(
            dir.path(),
            &video,
            &a_minute(),
            HEVC,
            whole(),
            CopySize::Original,
            None,
        );
        let copy = dir.path().join(FOLDER).join("a H.264.mp4");
        assert_eq!(dragged.copy, Some(copy.clone()));

        assert_eq!(dragged.ready(&video), None);

        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::write(&copy, b"copy").unwrap();
        assert_eq!(dragged.ready(&video), Some(copy.clone()));

        // The video changed after the copy was made.
        let later = SystemTime::now() + Duration::from_secs(60);
        let file = fs::File::options().write(true).open(&video).unwrap();
        file.set_modified(later).unwrap();
        assert_eq!(dragged.ready(&video), None);
    }
}
