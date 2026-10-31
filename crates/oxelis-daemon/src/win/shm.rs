//! Named shared-memory section carrying one frame to a worker (no temp files, no copies on disk).
use super::wide::wide;
use std::ptr::{copy_nonoverlapping, null};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE, PAGE_READWRITE,
};

/// Keeps the section alive. Closing the last handle frees the memory, so the daemon holds this
/// until the worker has exited.
pub struct SharedFrame {
    handle: HANDLE,
}

// The handle is only closed on drop; it is safe to move to the thread that waits for the worker.
unsafe impl Send for SharedFrame {}

impl SharedFrame {
    pub fn create(name: &str, header: &[u8], pixels: &[u8]) -> Result<Self, String> {
        let total = header.len() + pixels.len();
        let wname = wide(name);
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                null(),
                PAGE_READWRITE,
                (total as u64 >> 32) as u32,
                total as u32,
                wname.as_ptr(),
            );
            if handle.is_null() {
                return Err(format!("CreateFileMappingW failed (error {})", GetLastError()));
            }
            let view = MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, total);
            if view.Value.is_null() {
                let err = GetLastError();
                CloseHandle(handle);
                return Err(format!("MapViewOfFile failed (error {err})"));
            }
            let dst = view.Value as *mut u8;
            copy_nonoverlapping(header.as_ptr(), dst, header.len());
            copy_nonoverlapping(pixels.as_ptr(), dst.add(header.len()), pixels.len());
            UnmapViewOfFile(view);
            Ok(Self { handle })
        }
    }
}

impl Drop for SharedFrame {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}
