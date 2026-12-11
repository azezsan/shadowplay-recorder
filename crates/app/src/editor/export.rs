//! An export on a thread of its own, and how the editor follows it.
//!
//! The work is the renderer crate's (`recorder_render::export`), which
//! blocks until the file is whole. A [`Job`] runs it, says how far along
//! it is, and gives it up when cancelled or dropped. The thread never
//! wakes the window: the editor looks at the job on a timer.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use recorder_core::edit::Edit;
use recorder_core::edit::export_options::Options;
use recorder_render::Exported;

/// Said when the machine has no graphics card to draw frames with.
pub const NO_RENDERER: &str = "this PC has nothing to draw the frames with";

#[derive(Default)]
struct State {
    cancelled: AtomicBool,
    /// How far along the export is, in hundredths.
    percent: AtomicU32,
    result: Mutex<Option<Result<Exported, String>>>,
}

/// An export being made. Dropping it cancels it.
pub struct Job {
    state: Arc<State>,
}

impl Job {
    /// Starts exporting `edit` as `options` say.
    pub fn start(edit: Edit, options: Options) -> Self {
        let state = Arc::new(State::default());
        let shared = state.clone();
        let work = move || {
            let result = match crate::renderer::shared() {
                Some(renderer) => recorder_render::export_with(
                    &renderer,
                    &edit,
                    &options,
                    &mut |progress| {
                        let percent = (progress.clamp(0., 1.) * 100.) as u32;
                        shared.percent.store(percent, Ordering::Relaxed);
                    },
                    &|| shared.cancelled.load(Ordering::Relaxed),
                )
                .map_err(|e| e.to_string()),
                None => Err(NO_RENDERER.to_string()),
            };
            *shared.result.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
        };
        if let Err(e) = std::thread::Builder::new()
            .name("export".into())
            .spawn(work)
        {
            let failed = Err(format!("the export could not start: {e}"));
            *state.result.lock().unwrap_or_else(PoisonError::into_inner) = Some(failed);
        }
        Self { state }
    }

    /// How far along the export is, from 0 to 100.
    pub fn percent(&self) -> u32 {
        self.state.percent.load(Ordering::Relaxed)
    }

    /// Gives the export up. Its result is then `Cancelled`, unless it was
    /// already whole.
    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::Relaxed);
    }

    /// How the export ended, once, when it has.
    pub fn take_result(&self) -> Option<Result<Exported, String>> {
        self.state
            .result
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}
