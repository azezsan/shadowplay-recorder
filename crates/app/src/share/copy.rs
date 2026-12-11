//! Making the copy that Copy puts on the clipboard, and the clipboard
//! itself.
//!
//! [`make`] carries out a plan of the core's (`recorder_core::share`)
//! with the media crate, looks at the file that came out, and makes it
//! once more when the core says so. It runs on a thread of its own, for
//! as long as an encode takes; [`Job`] is how the panel follows and
//! cancels it. A re-encode goes through the renderer, which brings an HDR
//! video's pictures down to normal brightness.
//!
//! [`Clipboard`] and [`Limits`] are the two things a test replaces: where
//! a copied file goes, and how many bytes each size stands for, so that a
//! test's small videos can be too big for a size.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui_kit::{App, Global};
use recorder_core::share::{self, Checked, CopySize, Plan, SoundPlan, Source, Work};
use recorder_media::Picture;
use recorder_media::copy::{self, CopySound, Outcome, Part, Recipe};
use recorder_core::edit::Edit;
use recorder_core::edit::vertical::Vertical;
use recorder_render::{EditCanvas, ShownEdit, Size};

/// What putting a file on the clipboard does. The default is the
/// system's clipboard; a test build has none unless the test gives one.
#[derive(Clone)]
pub struct Clipboard(pub Rc<PutOnClipboard>);

/// Puts one file on the clipboard, or says why it could not.
pub type PutOnClipboard = dyn Fn(&Path) -> io::Result<()>;

impl Global for Clipboard {}

impl Default for Clipboard {
    fn default() -> Self {
        if cfg!(test) {
            return Self(Rc::new(|_| {
                Err(io::Error::other("a test has no clipboard"))
            }));
        }
        Self(Rc::new(recorder_core::platform::copy_file_to_clipboard))
    }
}

/// Puts `file` on the clipboard as a file. An error means the clipboard
/// did not take it.
pub fn put_on_clipboard(file: &Path, cx: &mut App) -> io::Result<()> {
    let clipboard = cx.default_global::<Clipboard>().clone();
    (clipboard.0)(file)
}

/// How many bytes each size stands for.
#[derive(Clone)]
pub struct Limits(pub Rc<dyn Fn(CopySize) -> Option<u64>>);

impl Global for Limits {}

impl Default for Limits {
    fn default() -> Self {
        Self(Rc::new(CopySize::limit))
    }
}

/// The most bytes a copy of this size may have.
pub fn limit(size: CopySize, cx: &mut App) -> Option<u64> {
    let limits = cx.default_global::<Limits>().clone();
    (limits.0)(size)
}

/// How making a copy ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Made {
    /// The file to put on the clipboard.
    Copy(PathBuf),
    /// The part is too long for the size, even after the stricter
    /// rewrite. The last `fits` of it would do.
    TooLong {
        fits: Duration,
    },
    Cancelled,
}

/// What [`make`] needs: the video, its facts, the plan, the size's limit
/// and the file the copy goes to.
#[derive(Clone, Debug)]
pub struct Order {
    pub video: PathBuf,
    pub source: Source,
    pub plan: Plan,
    pub limit: Option<u64>,
    pub to: PathBuf,
}

/// Makes the copy `order` asks for, or finds the one made before.
/// `progress` is given how far along it is, in percent.
pub fn make(order: &Order, progress: &AtomicU32, cancel: &AtomicBool) -> Result<Made, String> {
    make_with(order, None, progress, cancel)
}

/// As [`make`], and with `vertical` (#67) every picture of a re-encode
/// drawn by the editor's renderer into a 9:16 frame of the plan's size.
pub fn make_with(
    order: &Order,
    vertical: Option<Vertical>,
    progress: &AtomicU32,
    cancel: &AtomicBool,
) -> Result<Made, String> {
    let Order {
        video,
        source,
        limit,
        to,
        ..
    } = order;
    let mut plan = order.plan;
    if share::can_reuse(to, video) {
        log::info!("the copy made before is used again");
        return Ok(Made::Copy(to.clone()));
    }
    loop {
        let part = Part {
            start: plan.cut.start,
            end: plan.cut.end,
        };
        let outcome = match plan.work {
            // The video's own file is the copy.
            Work::AsIs => return Ok(Made::Copy(video.clone())),
            Work::CutOut => copy::cut_out(video, part, to, cancel).map_err(|e| e.to_string()),
            Work::Encode(encode) => {
                let recipe = Recipe {
                    width: encode.width,
                    height: encode.height,
                    frames_per_second: encode.frames_per_second,
                    video_bits: encode.video_bits,
                    sound: match encode.sound {
                        SoundPlan::Silent => CopySound::Silent,
                        SoundPlan::Keep => CopySound::Keep,
                        SoundPlan::Aac(bits) => CopySound::Aac(bits),
                    },
                    on_the_processor: encode.stricter,
                };
                let mut report = |done: f32| {
                    progress.store((done * 100.) as u32, Ordering::Relaxed);
                };
                match vertical {
                    // Vertical 9:16 (#67).
                    Some(vertical) => {
                        encode_upright(video, part, &recipe, vertical, to, &mut report, cancel)
                    }
                    None => encode_drawn(video, part, &recipe, to, &mut report, cancel),
                }
            }
        }?;
        let encoder = match outcome {
            Outcome::Cancelled => return Ok(Made::Cancelled),
            Outcome::Made { encoder } => encoder,
        };
        let made = fs::metadata(to).map_err(|e| e.to_string())?.len();
        // Never the file's name or where it is: only what was made.
        log::info!(
            "made a copy of {:.1} s: {made} bytes, {}",
            plan.cut.length().as_secs_f64(),
            match (plan.work, encoder) {
                (Work::Encode(encode), Some(encoder)) => format!(
                    "{}x{} at {} bits a second, encoded by {encoder}",
                    encode.width, encode.height, encode.video_bits
                ),
                _ => "not re-encoded".into(),
            }
        );
        match share::check(source, &plan, *limit, made) {
            Checked::Fits => return Ok(Made::Copy(to.clone())),
            Checked::Again(stricter) => {
                log::info!("the copy came out over the size and is made again");
                plan = stricter;
            }
            Checked::TooLong { fits } => {
                let _ = fs::remove_file(to);
                return Ok(Made::TooLong { fits });
            }
        }
        // The next try takes the same name.
        let _ = fs::remove_file(to);
        progress.store(0, Ordering::Relaxed);
    }
}

/// A copy being made on its own thread.
pub struct Job {
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    result: Arc<Mutex<Option<Result<Made, String>>>>,
}

impl Job {
    /// Starts making the copy.
    pub fn start(order: Order) -> Self {
        Self::start_with(order, None)
    }

    /// Starts making the copy, made vertical as `vertical` says (#67).
    pub fn start_with(order: Order, vertical: Option<Vertical>) -> Self {
        let job = Self {
            cancel: Arc::default(),
            progress: Arc::default(),
            result: Arc::default(),
        };
        let (cancel, progress, result) =
            (job.cancel.clone(), job.progress.clone(), job.result.clone());
        let work = move || {
            let made = make_with(&order, vertical, &progress, &cancel);
            *result.lock().unwrap_or_else(PoisonError::into_inner) = Some(made);
        };
        if let Err(e) = std::thread::Builder::new()
            .name("share-copy".into())
            .spawn(work)
        {
            *job.result.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Err(format!("The copy could not be started: {e}")));
        }
        job
    }

    /// Stops the copy. Its result is then [`Made::Cancelled`], unless it
    /// had just finished.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// How far along it is, in percent.
    pub fn progress(&self) -> u32 {
        self.progress.load(Ordering::Relaxed).min(100)
    }

    /// The result, once: `None` while the copy is still being made.
    pub fn take_result(&self) -> Option<Result<Made, String>> {
        self.result
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // Nobody waits for it any more.
        self.cancel();
    }
}

/// Re-encodes a copy with the renderer drawing every HDR picture, which
/// brings it down to normal brightness (#50). On a machine with no
/// renderer the copy is made all the same, and an HDR one looks washed
/// out.
fn encode_drawn(
    video: &Path,
    part: Part,
    recipe: &Recipe,
    to: &Path,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Outcome, String> {
    let Some(renderer) = crate::renderer::shared() else {
        return copy::encode(video, part, recipe, to, progress, cancel).map_err(|e| e.to_string());
    };
    let mut canvas = renderer.canvas();
    let mut failed = None;
    let mut finish = |picture: Picture| {
        if picture.hdr.is_none() {
            return picture;
        }
        match canvas.draw(&picture, Size::of(&picture)) {
            Ok(drawn) => drawn,
            Err(e) => {
                failed.get_or_insert(e.to_string());
                // A kept HDR signal is nothing an encoder can be given.
                Picture {
                    bgra: [0, 0, 0, 255].repeat(picture.bgra.len() / 4),
                    hdr: None,
                    ..picture
                }
            }
        }
    };
    let outcome = copy::encode_through(video, part, recipe, to, &mut finish, progress, cancel)
        .map_err(|e| e.to_string())?;
    match failed {
        None => Ok(outcome),
        Some(why) => {
            let _ = fs::remove_file(to);
            Err(format!("the renderer could not draw its pictures: {why}"))
        }
    }
}

/// Re-encodes a copy with every picture drawn by the renderer into a 9:16
/// frame as the editor draws a vertical edit (#67): through an
/// [`EditCanvas`], so the share panel and the editor cannot differ. The
/// pictures are decoded at their own size, so that a crop has all their
/// pixels to take from.
fn encode_upright(
    video: &Path,
    part: Part,
    recipe: &Recipe,
    vertical: Vertical,
    to: &Path,
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<Outcome, String> {
    let renderer = crate::renderer::shared()
        .ok_or("a 9:16 copy is drawn by the graphics card, and none could be used")?;
    let length = recorder_media::open(video)
        .map_err(|e| e.to_string())?
        .facts()
        .length;
    let mut edit = Edit::of(video, length);
    edit.set_vertical(Some(vertical));
    let mut canvas = EditCanvas::new(&renderer, ShownEdit::new(edit));
    let size = Size::new(recipe.width, recipe.height);
    let mut failed = None;
    let mut finish = |picture: Picture| match canvas.draw(&picture, size) {
        Ok(drawn) => drawn,
        Err(e) => {
            failed.get_or_insert(e.to_string());
            Picture {
                width: size.width,
                height: size.height,
                bgra: [0, 0, 0, 255].repeat((size.width * size.height) as usize),
                hdr: None,
                ..picture
            }
        }
    };
    let outcome = copy::encode_through_at(
        video,
        part,
        recipe,
        u32::MAX,
        to,
        &mut finish,
        progress,
        cancel,
    )
    .map_err(|e| e.to_string())?;
    match failed {
        None => Ok(outcome),
        Some(why) => {
            let _ = fs::remove_file(to);
            Err(format!("the renderer could not draw its pictures: {why}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use recorder_core::share::{Cut, Encode};
    use recorder_media::testing::{TestCodec, TestFile, TestVideo};
    use tempfile::TempDir;

    use super::*;

    fn noisy() -> TestFile {
        TestVideo {
            noisy: true,
            sound_tracks: 0,
            ..TestVideo::new(TestCodec::H264)
        }
        .make()
    }

    fn source(video: &Path) -> Source {
        Source {
            bytes: fs::metadata(video).unwrap().len(),
            length: Duration::from_secs(2),
            width: 320,
            height: 240,
            frames_per_second: 30.,
            sound: None,
        }
    }

    /// An order for the whole of a noisy two-second video, encoded with
    /// far more bits than `limit` has room for.
    fn greedy(video: &TestFile, folder: &TempDir, limit: u64) -> Order {
        Order {
            video: video.path().to_path_buf(),
            source: source(video.path()),
            plan: Plan {
                cut: Cut::whole(Duration::from_secs(2)),
                work: Work::Encode(Encode {
                    width: 320,
                    height: 240,
                    frames_per_second: 30.,
                    video_bits: 2_000_000,
                    sound: SoundPlan::Silent,
                    stricter: false,
                }),
                only_the_last: None,
            },
            limit: Some(limit),
            to: folder.path().join("Shared").join("copy.mp4"),
        }
    }

    fn made(order: &Order) -> Made {
        make(order, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn a_copy_that_came_out_over_the_size_is_made_again_and_then_fits() {
        let (video, folder) = (noisy(), TempDir::new().unwrap());
        // Two seconds at 2 Mb/s is about 500 kB.
        let order = greedy(&video, &folder, 200_000);

        assert_eq!(made(&order), Made::Copy(order.to.clone()));

        let bytes = fs::metadata(&order.to).unwrap().len();
        assert!(bytes <= 200_000, "{bytes}");
        assert!(
            bytes > 50_000,
            "the stricter copy still uses its room: {bytes}"
        );
    }

    #[test]
    fn a_copy_still_over_the_size_after_the_rewrite_is_too_long_and_is_not_kept() {
        let (video, folder) = (noisy(), TempDir::new().unwrap());
        // Less than an MP4 of sixty pictures takes with nothing in them.
        let order = greedy(&video, &folder, 1_000);

        let Made::TooLong { fits } = made(&order) else {
            panic!("no picture fits in a kilobyte");
        };

        assert!(fits < Duration::from_secs(2));
        assert!(!order.to.exists());
    }

    #[test]
    fn a_copy_made_before_is_used_again_while_the_video_is_unchanged() {
        let (video, folder) = (noisy(), TempDir::new().unwrap());
        let order = greedy(&video, &folder, 200_000);
        made(&order);
        let first = fs::metadata(&order.to).unwrap().modified().unwrap();

        assert_eq!(made(&order), Made::Copy(order.to.clone()));

        assert_eq!(fs::metadata(&order.to).unwrap().modified().unwrap(), first);
    }

    #[test]
    fn a_cancelled_job_says_so_and_leaves_no_file() {
        let (video, folder) = (noisy(), TempDir::new().unwrap());
        let order = greedy(&video, &folder, 200_000);
        let cancel = AtomicBool::new(true);

        let made = make(&order, &AtomicU32::new(0), &cancel).unwrap();

        assert_eq!(made, Made::Cancelled);
        assert!(!order.to.exists());
    }
}
