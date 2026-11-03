mod clip;
#[allow(dead_code)]
mod d2d;
mod http;
mod manager;
mod mcpcall;
mod mem;
mod ocr_win;
mod overlay;
mod pin;
mod ppocr;
mod textmask;
mod secret;
mod translate;
mod uihost;

use crate::bmp::write_bmp;
use oxelis_ipc::{FrameHeader, PixelFormat, HEADER_LEN};
use overlay::{EngineChoice, OcrOptions, Outcome};
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ,
};
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Args {
    frame: String,
    /// Where the selected region is written (development aid until OCR consumes it directly).
    out: PathBuf,
    /// Also write the whole frozen frame here (development aid).
    dump_frame: Option<PathBuf>,
    /// Recognize the selection with Windows OCR (`--no-ocr` turns it off).
    ocr: bool,
    /// "auto" (default: English + Chinese engines merged), "profile" (the user's Windows languages),
    /// or one BCP-47 tag such as "en-US" or "zh-Hans-CN".
    ocr_lang: Option<String>,
    /// `auto` (default), `ppocr` or `windows`.
    engine: EngineChoice,
    /// Folder with `models/ppocr/*` and `onnxruntime.dll` (default: next to the executable).
    models: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let (mut frame, mut out, mut dump_frame) = (None, None, None);
    let (mut ocr, mut ocr_lang) = (true, None);
    let (mut engine, mut models) = (EngineChoice::Auto, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--frame" => frame = it.next(),
            "--out" => out = it.next().map(PathBuf::from),
            "--dump-frame" => dump_frame = it.next().map(PathBuf::from),
            "--no-ocr" => ocr = false,
            "--ocr-lang" => ocr_lang = it.next(),
            "--engine" => {
                engine = match it.next().as_deref() {
                    Some("auto") => EngineChoice::Auto,
                    Some("ppocr") => EngineChoice::PpOcr,
                    Some("windows") => EngineChoice::Windows,
                    other => return Err(format!("--engine expects auto, ppocr or windows, got {other:?}")),
                }
            }
            "--models" => models = it.next().map(PathBuf::from),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Args {
        frame: frame.ok_or("missing --frame <mapping name>")?,
        out: out.unwrap_or_else(|| std::env::temp_dir().join("oxelis-selection.bmp")),
        dump_frame,
        ocr,
        ocr_lang,
        engine,
        models,
    })
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Chooses the interface language: `OXELIS_LANG`, else the Windows language, among the built-in
/// languages and the installed language packs.
fn init_language() {
    let configured = Some(oxelis_plugins::appconfig::load(&translate::plugins_root()).language).filter(|l| l != "auto" && !l.is_empty());
    let requested = std::env::var("OXELIS_LANG").ok().filter(|v| !v.trim().is_empty()).or(configured).unwrap_or_else(oxelis_i18n::system_language);
    let packs: Vec<oxelis_i18n::Pack> = oxelis_plugins::language_packs(&translate::plugins_root())
        .into_iter()
        .filter_map(|p| {
            // a catalog is text; a huge file is not one
            let text = std::fs::read(&p.file).ok().filter(|b| b.len() <= 1 << 20).and_then(|b| String::from_utf8(b).ok())?;
            Some(oxelis_i18n::Pack { code: p.code, text })
        })
        .collect();
    oxelis_i18n::init(&requested, &packs);
}

pub fn run() -> i32 {
    secret::install();
    init_language();
    if let Some(code) = mcpcall::dispatch() {
        return code;
    }
    // `oxelis-worker --plugins`: the plugin manager instead of the capture overlay
    if std::env::args().nth(1).as_deref() == Some("--plugins") {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let args: Vec<String> = std::env::args().collect();
        let page = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "installed".into());
        return match manager::run(&page) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("oxelis-worker: {e}");
                1
            }
        };
    }
    // `oxelis-worker --pin <file> <x> <y>`: a pinned picture
    if std::env::args().nth(1).as_deref() == Some("--pin") {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let a: Vec<String> = std::env::args().skip(2).collect();
        let (file, x, y) = match (a.first(), a.get(1).and_then(|v| v.parse::<i32>().ok()), a.get(2).and_then(|v| v.parse::<i32>().ok())) {
            (Some(f), Some(x), Some(y)) => (f.clone(), x, y),
            _ => {
                eprintln!("usage: oxelis-worker --pin <file> <x> <y>");
                return 2;
            }
        };
        return match pin::run(std::path::Path::new(&file), x, y) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("oxelis-worker: {e}");
                1
            }
        };
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("oxelis-worker: {e}");
            return 2;
        }
    };
    // Same coordinate space as the daemon's capture: physical pixels.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let result = select_region(&args);
    mem::report("at exit"); // peak values: independent of when the user pressed Esc
    match result {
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

fn select_region(args: &Args) -> Result<String, String> {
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
        let result = FrameHeader::decode_header(std::slice::from_raw_parts(base, HEADER_LEN))
            .map_err(|e| e.to_string())
            .and_then(|header| {
                let all = std::slice::from_raw_parts(base, header.total_len() as usize);
                let pixels = &all[HEADER_LEN..];
                if let Some(path) = &args.dump_frame {
                    let f = File::create(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
                    write_bmp(BufWriter::new(f), &header, pixels).map_err(|e| e.to_string())?;
                }
                handle(&header, pixels, args)
            });

        UnmapViewOfFile(view);
        CloseHandle(mapping);
        result
    }
}

fn handle(header: &FrameHeader, pixels: &[u8], args: &Args) -> Result<String, String> {
    match overlay::run(header, pixels, now_ms(), OcrOptions { enabled: args.ocr, engine: args.engine, models_dir: args.models.clone(), lang: args.ocr_lang.clone() }) {
        Outcome::Cancelled => Ok("cancelled".to_string()),
        Outcome::Failed(e) => Err(e),
        Outcome::Selected { rect, bgra, text } => {
            let sel = FrameHeader {
                format: PixelFormat::Bgra8TopDown,
                width: rect.w as u32,
                height: rect.h as u32,
                stride: rect.w as u32 * 4,
                origin_x: header.origin_x + rect.x,
                origin_y: header.origin_y + rect.y,
                captured_at_unix_ms: header.captured_at_unix_ms,
                pixel_len: bgra.len() as u64,
            };
            let f = File::create(&args.out).map_err(|e| format!("cannot create {}: {e}", args.out.display()))?;
            write_bmp(BufWriter::new(f), &sel, &bgra).map_err(|e| format!("cannot write BMP: {e}"))?;
            let mut msg = format!(
                "selected {}x{} at screen ({}, {}) -> {}",
                rect.w, rect.h, sel.origin_x, sel.origin_y, args.out.display()
            );
            if let Some(text) = text {
                msg.push_str("\nrecognized text:\n");
                msg.push_str(&text);
            }
            Ok(msg)
        }
    }
}
