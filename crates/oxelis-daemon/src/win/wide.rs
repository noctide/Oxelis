/// UTF-16, NUL-terminated, for Win32 `...W` functions.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copies `s` into a fixed buffer (e.g. `NOTIFYICONDATAW::szTip`), truncating and NUL-terminating.
pub fn fill<const N: usize>(dst: &mut [u16; N], s: &str) {
    let mut i = 0;
    for u in s.encode_utf16().take(N - 1) {
        dst[i] = u;
        i += 1;
    }
    dst[i] = 0;
}
