//! Translation off the UI thread: picks the engine, translates the recognized text and posts the
//! side-by-side grid back to the overlay.

use super::http::WinHttp;
use super::overlay::post_translation;
use oxelis_translate::{translate_lines, EchoEngine, EdgeEngine, Engine, FallbackEngine, GoogleEngine, MyMemoryEngine};

/// Which engine and target language are used: `OXELIS_TRANSLATE_ENGINE` (`auto`, `google`, `edge`, `echo`;
/// default `auto`: Google, and MyMemory if that fails; `edge` is kept but its public endpoint answers 404 now) and `OXELIS_TRANSLATE_TO` (default `zh-CN`).
pub fn settings() -> (String, String) {
    let engine = std::env::var("OXELIS_TRANSLATE_ENGINE").unwrap_or_else(|_| "auto".to_string()).to_ascii_lowercase();
    let target = std::env::var("OXELIS_TRANSLATE_TO").unwrap_or_else(|_| "zh-CN".to_string());
    (engine, target)
}

fn engine_named(name: &str) -> Result<Box<dyn Engine + Send>, String> {
    match name {
        "auto" => Ok(Box::new(FallbackEngine::new(vec![Box::new(GoogleEngine::new(WinHttp)), Box::new(MyMemoryEngine::new(WinHttp))]))),
        "mymemory" => Ok(Box::new(MyMemoryEngine::new(WinHttp))),
        "edge" => Ok(Box::new(EdgeEngine::new(WinHttp))),
        "google" => Ok(Box::new(GoogleEngine::new(WinHttp))),
        "echo" => Ok(Box::new(EchoEngine)),
        other => Err(format!("unknown translation engine \"{other}\" (auto, google, mymemory, edge, echo)")),
    }
}

/// Starts translating `lines` (the displayed original, icons blanked) in the background.
pub fn spawn(hwnd: isize, lines: Vec<String>, max_cells: usize) {
    std::thread::spawn(move || {
        let (engine, target) = settings();
        let started = std::time::Instant::now();
        let result = engine_named(&engine).and_then(|mut e| {
            let out = translate_lines(&lines, &target, e.as_mut(), max_cells).map_err(|err| err.to_string())?;
            Ok((e.name().to_string(), out))
        });
        let used = result.as_ref().map(|(n, _)| n.as_str()).unwrap_or("-");
        println!("translate ({engine} -> {target}, used {used}) finished in {} ms: {}", started.elapsed().as_millis(), if result.is_ok() { "ok" } else { "failed" });
        if let Err(e) = &result {
            eprintln!("translation failed: {e}");
        }
        post_translation(hwnd, result);
    });
}
