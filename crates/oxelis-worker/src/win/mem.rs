//! The worker's own memory numbers. The peak values do not depend on when the user looks: the
//! overlay closes on Esc and the process exits within moments, so a reading taken from Task Manager
//! after that is the state of a process that is shutting down, not the peak of the recognition.
use std::mem::{size_of, zeroed};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const MB: f64 = 1024.0 * 1024.0;

pub struct Usage {
    pub private_mb: f64,
    pub working_set_mb: f64,
    pub peak_private_mb: f64,
    pub peak_working_set_mb: f64,
}

pub fn usage() -> Option<Usage> {
    // SAFETY: the counters struct is zeroed, sized and owned here; the call only fills it in.
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        (ok != 0).then(|| Usage {
            private_mb: c.PrivateUsage as f64 / MB,
            working_set_mb: c.WorkingSetSize as f64 / MB,
            // PeakPagefileUsage is the peak of committed private memory
            peak_private_mb: c.PeakPagefileUsage as f64 / MB,
            peak_working_set_mb: c.PeakWorkingSetSize as f64 / MB,
        })
    }
}

pub fn report(label: &str) {
    match usage() {
        Some(u) => println!(
            "[worker mem] {label}: peak private {:.0} MB, peak working set {:.0} MB (now: private {:.0} MB, working set {:.0} MB)",
            u.peak_private_mb, u.peak_working_set_mb, u.private_mb, u.working_set_mb
        ),
        None => println!("[worker mem] {label}: unavailable"),
    }
}
