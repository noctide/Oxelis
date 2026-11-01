//! `oxelis-worker --mcp-tools` and `--mcp-call <tool>`: what `oxelis-host.exe` runs for an AI
//! client. One short-lived process per call; the answer is one line of JSON on stdout.
//!
//! The tools work only while the `mcp-server` plugin is installed and enabled (it is the user's
//! switch, and its `allowed_tools` setting says which tools: pictures of the screen are off unless
//! the user adds `screenshot`).

use super::translate::{plugins_root, translate_texts};
use crate::mcp::{self, Region};
use oxelis_plugins::{read_settings, scan, Activation, State};
use serde_json::{json, Value};
use std::io::Read;

#[path = "../../../oxelis-daemon/src/win/capture.rs"]
mod capture;

pub const PLUGIN_ID: &str = "mcp-server";

/// The tools allowed now; `Err` says how to switch MCP on.
fn policy() -> Result<Vec<&'static str>, String> {
    let root = plugins_root();
    let state = State::load(&root);
    let active = scan(&root).into_iter().find_map(|f| {
        let m = f.manifest.ok()?;
        (m.id == PLUGIN_ID && state.activation(&m, f.trust) == Activation::Active).then_some(m)
    });
    let Some(m) = active else {
        return Err("Oxelis MCP is off. The user must install and enable the \"mcp-server\" plugin in Oxelis (tray menu, Plugins) before an AI assistant may read the screen.".into());
    };
    let settings = read_settings(&root, &m.id);
    Ok(mcp::allowed_tools(settings.get("allowed_tools").map(String::as_str)))
}

/// Entry point: `Some(exit code)` when the arguments were an MCP mode.
pub fn dispatch() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--mcp-tools") => {
            let tools = policy().map(|allowed| mcp::definitions(&allowed)).unwrap_or_default();
            println!("{}", Value::Array(tools));
            Some(0)
        }
        Some("--mcp-call") => {
            let name = args.get(1).cloned().unwrap_or_default();
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            let arguments: Value = serde_json::from_str(&input).unwrap_or_else(|_| json!({}));
            // SAFETY: plain call; physical pixels like the capture the overlay shows
            unsafe {
                windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            }
            let result = policy().and_then(|allowed| {
                if allowed.contains(&name.as_str()) {
                    call(&name, &arguments)
                } else {
                    Err(format!("the tool {name:?} is not allowed (see the allowed_tools setting of the mcp-server plugin)"))
                }
            });
            println!("{}", result.unwrap_or_else(|e| mcp::error_result(&e)));
            Some(0)
        }
        _ => None,
    }
}

fn call(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        mcp::TRANSLATE => {
            let texts: Vec<String> = args
                .get("texts")
                .and_then(Value::as_array)
                .ok_or("texts must be a list of strings")?
                .iter()
                .map(|t| t.as_str().map(str::to_string).ok_or("texts must be a list of strings"))
                .collect::<Result<_, _>>()?;
            if texts.is_empty() || texts.len() > 200 {
                return Err("give between 1 and 200 texts".into());
            }
            let target = args.get("target").and_then(Value::as_str).unwrap_or("zh-CN");
            let (used, out) = translate_texts(&texts, target)?;
            Ok(mcp::text_result(&json!({ "translator": used, "translations": out }).to_string()))
        }
        mcp::READ_TEXT | mcp::SCREENSHOT => {
            let frame = capture::capture_virtual_screen()?;
            let screen = Region { x: frame.x, y: frame.y, w: frame.width as i32, h: frame.height as i32 };
            let r = mcp::region(args, screen)?;
            let stride = frame.width as usize * 4;
            let rect = crate::select::Rect { x: r.x - frame.x, y: r.y - frame.y, w: r.w, h: r.h };
            let pixels = crate::select::crop(&frame.bgra, stride, rect);
            if name == mcp::SCREENSHOT {
                let (small, w, h) = mcp::downscale(&pixels, r.w as usize, r.h as usize, 1280);
                return Ok(mcp::image_result(&crate::png::encode_bgra(w as u32, h as u32, &small)));
            }
            let lines = recognize(&pixels, r.w as usize, r.h as usize)?;
            let text = lines.join("\n").replace(crate::ocr::ICON, "[icon]");
            match args.get("translate_to").and_then(Value::as_str) {
                None => Ok(mcp::text_result(&text)),
                Some(target) => {
                    let (used, out) = translate_texts(&lines, target)?;
                    Ok(mcp::text_result(&json!({ "text": text, "translator": used, "translation": out.join("\n") }).to_string()))
                }
            }
        }
        other => Err(format!("unknown tool {other:?}")),
    }
}

/// The accurate engine when an OCR model pack is installed, Windows OCR otherwise.
fn recognize(bgra: &[u8], w: usize, h: usize) -> Result<Vec<String>, String> {
    use crate::ocr::{layout, layout_marked, mark_icons, LayoutMode, Word};
    if let Some(assets) = super::ppocr::find_assets(None) {
        let mut engine = oxelis_ppocr::Engine::new(&assets.models, &assets.ort_lib, oxelis_ppocr::Config::default()).map_err(|e| e.to_string())?;
        let boxes = engine.recognize(bgra, w, h).map_err(|e| e.to_string())?;
        let mut words: Vec<Word> = boxes.iter().map(|b| Word { text: b.text.clone(), x: b.x, y: b.y, w: b.w, h: b.h, score: b.score }).collect();
        mark_icons(&mut words);
        return Ok(layout_marked(&words, LayoutMode::Lines).0);
    }
    let words = super::ocr_win::recognize_for(bgra, w, h, None)?;
    Ok(layout(&words, LayoutMode::Words))
}
