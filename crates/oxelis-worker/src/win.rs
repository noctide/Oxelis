use crate::bmp::write_bmp;
use oxelis_ipc::{FrameHeader, HEADER_LEN};
use std::ffi::c_void;
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Args {
    frame: String,
    out: PathBuf,
}

fn parse_args() -> Result<Args, String> {
    let mut frame = None;
    let mut out = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--frame" => frame = it.next(),
            "--out" => out = it.next().map(PathBuf::from),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let frame = frame.ok_or("missing --frame <mapping name>")?;
    let out = out.unwrap_or_else(|| std::env::temp_dir().join("oxelis-frozen.bmp"));
    Ok(Args { frame, out })
}

pub fn run() -> i32 {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("oxelis-worker: {e}");
            return 2;
        }
    };
    match dump_frame(&args) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("oxelis-worker: {e}");
            1
        }
    }
}

fn dump_frame(args: &Args) -> Result<String, String> {
    unsafe {
        let name = wide(&args.frame);
        let mapping = OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr());
        if mapping.is_null() {
            return Err(format!("OpenFileMappingW failed (error {})", GetLastError()));
        }
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            let err = GetLastError();
            CloseHandle(mapping);
            return Err(format!("MapViewOfFile failed (error {err})"));
        }
        let base = view.Value as *const u8;

        // Learn the geometry from the fixed-size prefix, then view the whole section.
        let prefix = std::slice::from_raw_parts(base, HEADER_LEN);
        let result = FrameHeader::decode_header(prefix)
            .map_err(|e| e.to_string())
            .and_then(|header| {
                let total = header.total_len() as usize;
                let all = std::slice::from_raw_parts(base as *const c_void as *const u8, total);
                let pixels = &all[HEADER_LEN..];
                let file = File::create(&args.out)
                    .map_err(|e| format!("cannot create {}: {e}", args.out.display()))?;
                write_bmp(BufWriter::new(file), &header, pixels)
                    .map_err(|e| format!("cannot write BMP: {e}"))?;
                Ok(format!(
                    "frame {}x{} at ({}, {}) -> {}",
                    header.width,
                    header.height,
                    header.origin_x,
                    header.origin_y,
                    args.out.display()
                ))
            });

        UnmapViewOfFile(view);
        CloseHandle(mapping);
        result
    }
}
