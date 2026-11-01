//! A small blocking HTTP client on WinHTTP (part of Windows: no extra DLL, no TLS library in our
//! binary, and it follows the system proxy settings).

use oxelis_translate::Http;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

type Handle = *mut core::ffi::c_void;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Closes a WinHTTP handle when dropped.
struct Owned(Handle);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from a successful WinHTTP call and is closed once
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// `https://host[:port]/path?query` into (secure, host, port, path-and-query).
fn parse_url(url: &str) -> Result<(bool, String, u16, String), String> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("not an http(s) URL: {url}"));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| format!("bad port in {url}"))?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    Ok((secure, host.to_string(), port, path.to_string()))
}

fn last_error(what: &str) -> String {
    // SAFETY: plain thread-local error code read
    let code = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    format!("{what} failed (error {code})")
}

#[derive(Default, Clone, Copy)]
pub struct WinHttp;

impl Http for WinHttp {
    fn request(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let (status, body) = self.request_full(method, url, headers, body)?;
        if (200..300).contains(&status) {
            Ok(body)
        } else {
            Err(format!("HTTP {status}"))
        }
    }

    fn request_full(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<(u16, Vec<u8>), String> {
        let (secure, host, port, path) = parse_url(url)?;
        // SAFETY: every pointer handed to WinHTTP below points to a buffer that lives until the call
        // returns, and every handle is owned by an `Owned` that closes it.
        unsafe {
            let agent = wide("Oxelis");
            let session = Owned(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0));
            if session.0.is_null() {
                return Err(last_error("WinHttpOpen"));
            }
            WinHttpSetTimeouts(session.0, 5_000, 8_000, 10_000, 25_000);
            let host_w = wide(&host);
            let connection = Owned(WinHttpConnect(session.0, host_w.as_ptr(), port, 0));
            if connection.0.is_null() {
                return Err(last_error("WinHttpConnect"));
            }
            let verb = wide(method);
            let path_w = wide(&path);
            let request = Owned(WinHttpOpenRequest(
                connection.0,
                verb.as_ptr(),
                path_w.as_ptr(),
                null(),
                null(),
                null_mut(),
                if secure { WINHTTP_FLAG_SECURE } else { 0 },
            ));
            if request.0.is_null() {
                return Err(last_error("WinHttpOpenRequest"));
            }
            for (k, v) in headers {
                let line = wide(&format!("{k}: {v}"));
                if WinHttpAddRequestHeaders(request.0, line.as_ptr(), u32::MAX, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE) == 0 {
                    return Err(last_error("WinHttpAddRequestHeaders"));
                }
            }
            let (data, len) = match body {
                Some(b) => (b.as_ptr() as *const core::ffi::c_void, b.len() as u32),
                None => (null(), 0),
            };
            if WinHttpSendRequest(request.0, null(), 0, data, len, len, 0) == 0 {
                return Err(last_error("WinHttpSendRequest"));
            }
            if WinHttpReceiveResponse(request.0, null_mut()) == 0 {
                return Err(last_error("WinHttpReceiveResponse"));
            }
            let mut status: u32 = 0;
            let mut size = size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                &mut status as *mut u32 as *mut core::ffi::c_void,
                &mut size,
                null_mut(),
            ) == 0
            {
                return Err(last_error("WinHttpQueryHeaders"));
            }
            let mut out = Vec::new();
            loop {
                let mut available: u32 = 0;
                if WinHttpQueryDataAvailable(request.0, &mut available) == 0 {
                    return Err(last_error("WinHttpQueryDataAvailable"));
                }
                if available == 0 {
                    break;
                }
                let mut chunk = vec![0u8; available as usize];
                let mut read: u32 = 0;
                if WinHttpReadData(request.0, chunk.as_mut_ptr() as *mut core::ffi::c_void, available, &mut read) == 0 {
                    return Err(last_error("WinHttpReadData"));
                }
                chunk.truncate(read as usize);
                out.extend_from_slice(&chunk);
                if out.len() > 8 * 1024 * 1024 {
                    return Err("answer too large".into());
                }
            }
            Ok((status as u16, out))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_url;

    #[test]
    fn urls_are_taken_apart() {
        assert_eq!(parse_url("https://edge.microsoft.com/translate/auth").unwrap(), (true, "edge.microsoft.com".into(), 443, "/translate/auth".into()));
        assert_eq!(parse_url("http://localhost:8080/a?b=c").unwrap(), (false, "localhost".into(), 8080, "/a?b=c".into()));
        assert_eq!(parse_url("https://example.com").unwrap().3, "/");
        assert!(parse_url("ftp://x").is_err());
    }
}
