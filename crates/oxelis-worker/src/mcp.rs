//! The tools Oxelis offers to AI assistants over MCP (docs/design.md 30.14): their definitions,
//! which of them the user allows, and the pure helpers (screen region, downscaling, base64). The
//! windows part, `win/mcpcall.rs`, captures, recognises and translates.

use serde_json::{json, Value};

pub const READ_TEXT: &str = "read_screen_text";
pub const TRANSLATE: &str = "translate_text";
pub const SCREENSHOT: &str = "screenshot";

/// What is allowed when the user has not chosen: text only, never pictures of the screen.
pub const DEFAULT_ALLOWED: &str = "read_screen_text,translate_text";

/// The tools named in the plugin's `allowed_tools` setting (comma separated), known ones only.
pub fn allowed_tools(setting: Option<&str>) -> Vec<&'static str> {
    let wanted = setting.unwrap_or(DEFAULT_ALLOWED);
    [READ_TEXT, TRANSLATE, SCREENSHOT].into_iter().filter(|t| wanted.split(',').any(|w| w.trim() == *t)).collect()
}

/// The allowed tools from the plugin's switches (`tool_read_text`, `tool_translate`,
/// `tool_screenshot`); an older plugin's `allowed_tools` list still counts when no switch was set.
pub fn allowed_from_settings<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Vec<&'static str> {
    let switches = [("tool_read_text", READ_TEXT, true), ("tool_translate", TRANSLATE, true), ("tool_screenshot", SCREENSHOT, false)];
    if switches.iter().all(|(k, _, _)| get(k).is_none()) && get("allowed_tools").is_some() {
        return allowed_tools(get("allowed_tools"));
    }
    switches.into_iter().filter(|(k, _, default)| get(k).map_or(*default, |v| v == "true")).map(|(_, name, _)| name).collect()
}

/// MCP definitions of the allowed tools.
pub fn definitions(allowed: &[&str]) -> Vec<Value> {
    let region = json!({
        "x": { "type": "integer", "description": "Left edge of the region, in screen pixels (default: left edge of the whole desktop)." },
        "y": { "type": "integer", "description": "Top edge of the region, in screen pixels." },
        "width": { "type": "integer", "description": "Width in pixels (default: to the right edge)." },
        "height": { "type": "integer", "description": "Height in pixels (default: to the bottom edge)." },
    });
    let mut read_props = region.as_object().cloned().unwrap_or_default();
    read_props.insert("translate_to".into(), json!({ "type": "string", "description": "Also translate the text into this language code, e.g. zh-CN or en. Needs a translation plugin." }));
    let all = [
        json!({
            "name": READ_TEXT,
            "description": "Read the text visible on the user's screen (or a region of it) with OCR. Keeps the layout: menus, columns and code are returned line by line.",
            "inputSchema": { "type": "object", "properties": read_props },
        }),
        json!({
            "name": TRANSLATE,
            "description": "Translate texts with the translation plugin the user has set up in Oxelis.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "texts": { "type": "array", "items": { "type": "string" }, "description": "The texts to translate." },
                    "target": { "type": "string", "description": "Target language code, default zh-CN." },
                },
                "required": ["texts"],
            },
        }),
        json!({
            "name": SCREENSHOT,
            "description": "A picture of the screen or a region of it (PNG, reduced to at most 1280 pixels wide).",
            "inputSchema": { "type": "object", "properties": region },
        }),
    ];
    all.into_iter().filter(|d| allowed.iter().any(|a| d["name"] == *a)).collect()
}

/// A rectangle on the virtual desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// The region asked for in `args`, cut to the `screen`. Missing parts mean "up to the edge".
pub fn region(args: &Value, screen: Region) -> Result<Region, String> {
    let int = |k: &str| args.get(k).and_then(Value::as_i64).map(|v| v.clamp(-1_000_000, 1_000_000) as i32);
    let x = int("x").unwrap_or(screen.x);
    let y = int("y").unwrap_or(screen.y);
    let w = int("width").unwrap_or(i32::MAX / 2);
    let h = int("height").unwrap_or(i32::MAX / 2);
    if w <= 0 || h <= 0 {
        return Err("width and height must be positive".into());
    }
    let left = x.max(screen.x);
    let top = y.max(screen.y);
    let right = x.saturating_add(w).min(screen.x + screen.w);
    let bottom = y.saturating_add(h).min(screen.y + screen.h);
    if right <= left || bottom <= top {
        return Err(format!("the region is outside the screen ({}x{} at {},{})", screen.w, screen.h, screen.x, screen.y));
    }
    Ok(Region { x: left, y: top, w: right - left, h: bottom - top })
}

/// Box-filter reduction of a BGRA picture to at most `max_w` pixels wide; returns it with its size.
pub fn downscale(bgra: &[u8], w: usize, h: usize, max_w: usize) -> (Vec<u8>, usize, usize) {
    if w <= max_w {
        return (bgra.to_vec(), w, h);
    }
    let (nw, nh) = (max_w, (h * max_w / w).max(1));
    let mut out = vec![255u8; nw * nh * 4];
    for ny in 0..nh {
        let (y0, y1) = (ny * h / nh, ((ny + 1) * h / nh).max(ny * h / nh + 1).min(h));
        for nx in 0..nw {
            let (x0, x1) = (nx * w / nw, ((nx + 1) * w / nw).max(nx * w / nw + 1).min(w));
            let mut sum = [0u32; 3];
            let mut n = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = (y * w + x) * 4;
                    for c in 0..3 {
                        sum[c] += bgra[p + c] as u32;
                    }
                    n += 1;
                }
            }
            let o = (ny * nw + nx) * 4;
            for c in 0..3 {
                out[o + c] = (sum[c] / n.max(1)) as u8;
            }
        }
    }
    (out, nw, nh)
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// Text longer than this is cut (an AI client does not need a whole book).
const MAX_TEXT: usize = 60_000;

pub fn text_result(text: &str) -> Value {
    let cut: String = text.chars().take(MAX_TEXT).collect();
    let note = if cut.len() < text.len() { "\n[cut: too long]" } else { "" };
    json!({ "content": [{ "type": "text", "text": format!("{cut}{note}") }] })
}

pub fn image_result(png: &[u8]) -> Value {
    json!({ "content": [{ "type": "image", "data": base64(png), "mimeType": "image/png" }] })
}

pub fn error_result(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Region = Region { x: -1920, y: 0, w: 3840, h: 1080 };

    #[test]
    fn only_known_allowed_tools_are_offered_and_pictures_are_off_by_default() {
        assert_eq!(allowed_tools(None), [READ_TEXT, TRANSLATE]);
        assert_eq!(allowed_tools(Some("screenshot, read_screen_text")), [READ_TEXT, SCREENSHOT]);
        assert!(allowed_tools(Some("rm_rf,,")).is_empty());
        let names: Vec<Value> = definitions(&allowed_tools(None)).iter().map(|d| d["name"].clone()).collect();
        assert_eq!(names, [json!(READ_TEXT), json!(TRANSLATE)]);
        assert_eq!(definitions(&[SCREENSHOT]).len(), 1);
        assert!(definitions(&[]).is_empty());
        for d in definitions(&[READ_TEXT, TRANSLATE, SCREENSHOT]) {
            assert!(d["description"].as_str().unwrap().len() > 20 && d["inputSchema"]["type"] == "object");
        }
    }

    #[test]
    fn regions_default_to_the_screen_and_are_cut_to_it() {
        assert_eq!(region(&json!({}), SCREEN).unwrap(), SCREEN);
        assert_eq!(region(&json!({ "x": 10, "y": 20, "width": 100, "height": 50 }), SCREEN).unwrap(), Region { x: 10, y: 20, w: 100, h: 50 });
        // partly outside: the part that is inside
        assert_eq!(region(&json!({ "x": 1900, "y": 1000, "width": 500, "height": 500 }), SCREEN).unwrap(), Region { x: 1900, y: 1000, w: 20, h: 80 });
        assert_eq!(region(&json!({ "x": -3000, "width": 1500 }), SCREEN).unwrap(), Region { x: -1920, y: 0, w: 420, h: 1080 });
        assert!(region(&json!({ "x": 5000 }), SCREEN).unwrap_err().contains("outside"));
        assert!(region(&json!({ "width": 0 }), SCREEN).is_err());
        assert!(region(&json!({ "height": -5 }), SCREEN).is_err());
        // absurd numbers do not overflow
        assert!(region(&json!({ "x": i64::MAX, "width": i64::MAX }), SCREEN).is_err());
    }

    #[test]
    fn downscaling_keeps_the_picture_and_never_enlarges() {
        let small = vec![9u8; 4 * 4 * 4];
        assert_eq!(downscale(&small, 4, 4, 100), (small.clone(), 4, 4));
        // 4x2 → 2x1: each output pixel is the mean of a 2x2 block
        let mut px = vec![0u8; 4 * 2 * 4];
        for (i, v) in [0u8, 100, 200, 40].iter().enumerate() {
            for y in 0..2 {
                for x in 0..2 {
                    let o = (y * 4 + i / 2 * 2 + x) * 4;
                    px[o] = *v;
                }
            }
        }
        px[0] = 0; // one dark pixel in the first block: mean (0 + 100 * 3) / 4
        let (out, w, h) = downscale(&px, 4, 2, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!((out[0], out[4]), (75, 40));
        assert_eq!(out[3], 255, "alpha stays opaque");
        let (_, w, h) = downscale(&vec![0u8; 2560 * 1440 * 4], 2560, 1440, 1280);
        assert_eq!((w, h), (1280, 720));
    }

    #[test]
    fn base64_matches_the_standard() {
        for (input, want) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(input.as_bytes()), want);
        }
    }

    #[test]
    fn results_have_the_mcp_shape() {
        assert_eq!(text_result("hi")["content"][0]["text"], "hi");
        let long = text_result(&"x".repeat(MAX_TEXT + 10));
        assert!(long["content"][0]["text"].as_str().unwrap().ends_with("[cut: too long]"));
        let img = image_result(&[1, 2, 3]);
        assert_eq!((img["content"][0]["type"].as_str(), img["content"][0]["mimeType"].as_str(), img["content"][0]["data"].as_str()), (Some("image"), Some("image/png"), Some("AQID")));
        assert_eq!(error_result("no")["isError"], true);
    }

    #[test]
    fn the_switches_decide_and_pictures_stay_off_until_switched_on() {
        let none = |_: &str| None;
        assert_eq!(allowed_from_settings(none), [READ_TEXT, TRANSLATE]);
        let shots = |k: &str| (k == "tool_screenshot").then_some("true");
        assert_eq!(allowed_from_settings(shots), [READ_TEXT, TRANSLATE, SCREENSHOT]);
        let off = |k: &str| (k == "tool_translate").then_some("false");
        assert_eq!(allowed_from_settings(off), [READ_TEXT]);
        // the old comma list still works when no switch has been touched
        let old = |k: &str| (k == "allowed_tools").then_some("screenshot");
        assert_eq!(allowed_from_settings(old), [SCREENSHOT]);
    }
}
