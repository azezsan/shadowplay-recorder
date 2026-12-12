//! Work at below normal priority (#63): an export must leave a game
//! smooth.
//!
//! Windows gives a new thread normal priority whatever its maker's is, and
//! FFmpeg's decoders and encoders start threads of their own. So lowering
//! the thread that exports is not enough: the threads the app has are
//! noted when the work begins, and those that appear while the work opens
//! its decoders and encoders are lowered as well.

use std::collections::HashSet;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThread, GetThreadPriority, OpenThread, SetThreadPriority,
    THREAD_PRIORITY, THREAD_PRIORITY_BELOW_NORMAL, THREAD_SET_INFORMATION,
};

pub struct Lowered {
    /// The priority the thread had, to give back.
    before: i32,
    /// The threads that were there already: not the work's.
    known: HashSet<u32>,
}

impl Lowered {
    pub fn begin() -> Self {
        // SAFETY: the pseudo handle of the calling thread is always valid.
        let before = unsafe {
            let thread = GetCurrentThread();
            let before = GetThreadPriority(thread);
            let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
            before
        };
        Self {
            before,
            known: threads(),
        }
    }

    pub fn lower_new_threads(&mut self) {
        for thread in threads() {
            if !self.known.insert(thread) {
                continue;
            }
            // SAFETY: the handle is this call's own and closed below. A
            // thread that ended meanwhile fails to open, which is fine.
            unsafe {
                if let Ok(handle) = OpenThread(THREAD_SET_INFORMATION, false, thread) {
                    let _ = SetThreadPriority(handle, THREAD_PRIORITY_BELOW_NORMAL);
                    let _ = CloseHandle(handle);
                }
            }
        }
    }
}

impl Drop for Lowered {
    fn drop(&mut self) {
        // SAFETY: as in `begin`.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.before));
        }
    }
}

pub fn is_below_normal() -> bool {
    // SAFETY: as in `Lowered::begin`.
    unsafe { GetThreadPriority(GetCurrentThread()) == THREAD_PRIORITY_BELOW_NORMAL.0 }
}

/// The ids of this process's threads.
fn threads() -> HashSet<u32> {
    let mut found = HashSet::new();
    // SAFETY: the snapshot handle is valid until closed, and `entry` has
    // its size set as the API requires.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return found;
        };
        let process = GetCurrentProcessId();
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        // The snapshot holds every process's threads.
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == process {
                found.insert(entry.th32ThreadID);
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn the_work_and_the_threads_it_starts_run_below_normal() {
        assert!(!is_below_normal());
        let mut lowered = Lowered::begin();
        assert!(is_below_normal());

        // A thread started by the work, as an encoder starts its own.
        let (ask, asked) = mpsc::channel::<()>();
        let (answer, answered) = mpsc::channel();
        let started = std::thread::spawn(move || {
            let _ = asked.recv();
            let _ = answer.send(is_below_normal());
        });
        // It is in the snapshot once it runs.
        std::thread::sleep(std::time::Duration::from_millis(50));
        lowered.lower_new_threads();
        ask.send(()).unwrap();
        assert!(answered.recv().unwrap());
        started.join().unwrap();

        drop(lowered);
        assert!(!is_below_normal());
    }
}
