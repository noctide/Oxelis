//! Start-with-Windows via HKCU\...\Run (per-user, needs no elevation).
use super::wide::wide;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "Oxelis";

fn open(access: u32) -> Option<HKEY> {
    let key = wide(RUN_KEY);
    let mut h: HKEY = null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, access, &mut h) };
    (rc == ERROR_SUCCESS).then_some(h)
}

pub fn is_enabled() -> bool {
    let Some(h) = open(KEY_QUERY_VALUE) else { return false };
    let name = wide(VALUE_NAME);
    let rc = unsafe { RegQueryValueExW(h, name.as_ptr(), null(), null_mut(), null_mut(), null_mut()) };
    unsafe { RegCloseKey(h) };
    rc == ERROR_SUCCESS
}

pub fn set_enabled(enabled: bool, hotkey_spec: Option<&str>) -> Result<(), String> {
    let h = open(KEY_SET_VALUE).ok_or("cannot open the Run registry key")?;
    let name = wide(VALUE_NAME);
    let rc = if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut line = format!("\"{}\"", exe.display());
        if let Some(spec) = hotkey_spec {
            line.push_str(&format!(" --hotkey {spec}"));
        }
        let cmd = wide(&line);
        unsafe {
            RegSetValueExW(h, name.as_ptr(), 0, REG_SZ, cmd.as_ptr() as *const u8, (cmd.len() * 2) as u32)
        }
    } else {
        unsafe { RegDeleteValueW(h, name.as_ptr()) }
    };
    unsafe { RegCloseKey(h) };
    // Deleting a value that is already gone is fine.
    if rc == ERROR_SUCCESS || (!enabled && rc == 2) {
        Ok(())
    } else {
        Err(format!("registry call failed (error {rc})"))
    }
}
