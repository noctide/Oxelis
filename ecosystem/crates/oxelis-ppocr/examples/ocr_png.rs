//! Runs the engine on PNG files and prints one JSON array per image (used to check the Rust
//! pipeline against the Python reference implementation).
//!
//!   cargo run --release -p oxelis-ppocr --example ocr_png -- \
//!       <det.onnx> <rec.onnx> <dict.txt> <libonnxruntime> <image.png>...
// the product's own text layout (engine independent), reused so the example shows what the app shows
#[path = "../../../../crates/oxelis-worker/src/ocr.rs"]
#[allow(dead_code)]
mod ocr;

use oxelis_ppocr::{Config, Engine, ModelPaths};
use std::path::PathBuf;
use std::time::Instant;

/// PNG -> BGRA.
fn load(path: &str) -> (Vec<u8>, usize, usize) {
    let mut dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).expect("open png")));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().expect("png header");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut out = Vec::with_capacity(w * h * 4);
    match info.color_type {
        png::ColorType::Rgb => src.chunks_exact(3).for_each(|p| out.extend_from_slice(&[p[2], p[1], p[0], 255])),
        png::ColorType::Rgba => src.chunks_exact(4).for_each(|p| out.extend_from_slice(&[p[2], p[1], p[0], p[3]])),
        png::ColorType::Grayscale => src.iter().for_each(|&g| out.extend_from_slice(&[g, g, g, 255])),
        png::ColorType::GrayscaleAlpha => src.chunks_exact(2).for_each(|p| out.extend_from_slice(&[p[0], p[0], p[0], p[1]])),
        png::ColorType::Indexed => unreachable!("EXPAND turns indexed images into RGB"),
    }
    (out, w, h)
}

fn json_escape(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            '\n' => vec!['\\', 'n'],
            c if (c as u32) < 0x20 => vec![' '],
            c => vec![c],
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 5 {
        eprintln!("usage: ocr_png <det.onnx> <rec.onnx> <dict.txt> <onnxruntime lib> <image.png>...");
        std::process::exit(2);
    }
    let models = ModelPaths { det: PathBuf::from(&args[0]), rec: PathBuf::from(&args[1]), dict: PathBuf::from(&args[2]) };
    let t = Instant::now();
    // PPOCR_MIN_SCORE=0 shows every recognized line, including the ones the score filter drops
    let mut cfg = Config::default();
    if let Some(v) = std::env::var("PPOCR_MIN_SCORE").ok().and_then(|v| v.parse().ok()) {
        cfg.text_score = v;
    }
    // knobs for the memory/speed experiments
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
    if let Some(v) = std::env::var("PPOCR_MERGE").ok().and_then(|v| v.parse::<f32>().ok()) {
        cfg.merge_gap = v;
    }
    if let Some(v) = std::env::var("PPOCR_RETRY").ok().and_then(|v| v.parse::<f32>().ok()) {
        cfg.retry_below = v;
    }
    if std::env::var("PPOCR_EXTEND").as_deref() == Ok("0") {
        cfg.extend_boxes = false;
    }
    if std::env::var("PPOCR_SLASH").as_deref() == Ok("0") {
        cfg.fix_slashes = false;
    }
    if let Some(v) = env("PPOCR_WORKERS") {
        cfg.rec_workers = v.max(1);
    }
    if let Some(v) = env("PPOCR_THREADS") {
        cfg.threads = v;
    }
    if let Some(v) = env("PPOCR_BATCH") {
        cfg.rec_batch = v;
    }
    if let Some(v) = std::env::var("PPOCR_MAX_RATIO").ok().and_then(|v| v.parse::<f32>().ok()) {
        cfg.max_line_ratio = v;
    }
    if let Some(v) = env("PPOCR_PAD") {
        cfg.det_pad = v;
    }
    if let Some(v) = env("PPOCR_ARENA") {
        cfg.arena = v != 0;
    }
    let mut engine = Engine::new(&models, &PathBuf::from(&args[3]), cfg).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    eprintln!("engine loaded in {} ms", t.elapsed().as_millis());
    for path in &args[4..] {
        let (bgra, w, h) = load(path);
        let t = Instant::now();
        let boxes = engine.recognize(&bgra, w, h).unwrap_or_else(|e| {
            eprintln!("{path}: {e}");
            std::process::exit(1)
        });
        let l = engine.last;
        eprintln!("{path}: {} boxes in {} ms (detect {} + read {} + gaps {})", boxes.len(), t.elapsed().as_millis(), l.detect, l.read, l.gaps);
        let items: Vec<String> = boxes
            .iter()
            .map(|b| {
                format!(
                    "{{\"x0\":{},\"y0\":{},\"x1\":{},\"y1\":{},\"text\":\"{}\",\"score\":{}}}",
                    b.x, b.y, b.x + b.w, b.y + b.h, json_escape(&b.text), b.score
                )
            })
            .collect();
        if std::env::var("PPOCR_LAYOUT").is_ok() {
            let words: Vec<ocr::Word> = boxes.iter().map(|b| ocr::Word { text: b.text.clone(), x: b.x, y: b.y, w: b.w, h: b.h, score: b.score }).collect();
            eprintln!("--- layout of {path}");
            for l in ocr::layout_marked(&words, ocr::LayoutMode::Lines).0 {
                eprintln!("|{l}");
            }
        }
        println!("{{\"image\":\"{}\",\"items\":[{}]}}", json_escape(path), items.join(","));
    }
}
