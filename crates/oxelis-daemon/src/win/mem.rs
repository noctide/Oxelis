//! Self-reported memory figures, so that the resident footprint can be measured directly.
//! Task Manager's "Processes" tab folds the console host into the app's number; this does not.
use std::mem::{size_of, zeroed};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};

const MB: f64 = 1024.0 * 1024.0;

pub struct Usage {
    /// Committed private bytes: what this process really owns.
    pub private_mb: f64,
    /// Resident pages right now (includes shared DLL pages).
    pub working_set_mb: f64,
}

pub fn usage() -> Option<Usage> {
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            c.cb,
        );
        (ok != 0).then(|| Usage {
            private_mb: c.PrivateUsage as f64 / MB,
            working_set_mb: c.WorkingSetSize as f64 / MB,
        })
    }
}

/// Asks Windows to drop resident pages we are not using (they fault back in on demand).
/// Lowers the working set only; private bytes are unaffected.
pub fn trim() {
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn report(label: &str) {
    match usage() {
        Some(u) => println!("[mem] {label}: private {:.1} MB, working set {:.1} MB", u.private_mb, u.working_set_mb),
        None => println!("[mem] {label}: unavailable"),
    }
}
