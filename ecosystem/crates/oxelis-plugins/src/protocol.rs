//! The protocol between the core and plugins (design 32.5). The core never runs plugin code: it reads
//! the static `toolbar` field of a manifest to draw buttons, and when one is clicked it sends a
//! [`Request`] to `oxelis-plugind` and executes the [`Instruction`]s that come back.
//!
//! Everything is JSON, one value per line, so the same encoding works over a pipe and in tests.

use serde_json::{json, Map, Value};
use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub enum ExtError {
    Json(String),
    Missing(&'static str),
    Invalid(&'static str),
    Unknown(String),
}

impl fmt::Display for ExtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(e) => write!(f, "invalid JSON: {e}"),
            Self::Missing(k) => write!(f, "missing field `{k}`"),
            Self::Invalid(k) => write!(f, "invalid field `{k}`"),
            Self::Unknown(k) => write!(f, "unknown instruction `{k}`"),
        }
    }
}

impl std::error::Error for ExtError {}

/// What the core has to hand over when a button is clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    /// Nothing: the plugin acts on its own.
    None,
    /// The recognised lines of the selection (the core runs OCR first).
    Ocr,
    /// The selected pixels, read-only through shared memory. The manifest must declare the permission.
    Image,
}

impl Needs {
    fn parse(s: &str) -> Option<Needs> {
        Some(match s {
            "none" => Needs::None,
            "ocr" => Needs::Ocr,
            "image" => Needs::Image,
            _ => return None,
        })
    }
}

/// One button a plugin adds to the toolbar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolbarEntry {
    pub id: String,
    /// Which cluster of buttons it sits in (`recognize`, `share`, ...); the core knows the groups.
    pub group: String,
    /// Icon name from the core's set; empty for a text-only button.
    pub icon: String,
    pub tip: String,
    /// Shown directly on the bar instead of in the overflow menu.
    pub primary: bool,
    /// Single-character shortcut while the overlay is up; empty for none.
    pub key: String,
    pub needs: Vec<Needs>,
}

const MAX_ENTRIES: usize = 8;
const MAX_TEXT: usize = 64;

fn text(o: &Map<String, Value>, k: &'static str) -> Result<String, ExtError> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) if s.chars().count() <= MAX_TEXT => Ok(s.clone()),
        _ => Err(ExtError::Invalid(k)),
    }
}

/// Reads the `toolbar` field of a manifest. A manifest without the field has no buttons. A bad
/// entry makes the whole field an error, so a plugin cannot half-load.
pub fn parse_toolbar(manifest: &str) -> Result<Vec<ToolbarEntry>, ExtError> {
    let v: Value = serde_json::from_str(manifest).map_err(|e| ExtError::Json(e.to_string()))?;
    toolbar_from_value(&v)
}

pub fn toolbar_from_value(manifest: &Value) -> Result<Vec<ToolbarEntry>, ExtError> {
    let Some(list) = manifest.get("toolbar") else { return Ok(vec![]) };
    let list = list.as_array().ok_or(ExtError::Invalid("toolbar"))?;
    if list.len() > MAX_ENTRIES {
        return Err(ExtError::Invalid("toolbar"));
    }
    let mut out: Vec<ToolbarEntry> = vec![];
    for e in list {
        let o = e.as_object().ok_or(ExtError::Invalid("toolbar"))?;
        let id = text(o, "id")?;
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') || out.iter().any(|x| x.id == id) {
            return Err(ExtError::Invalid("id"));
        }
        let tip = text(o, "tip")?;
        if tip.is_empty() {
            return Err(ExtError::Missing("tip"));
        }
        let key = text(o, "key")?;
        if key.chars().count() > 1 {
            return Err(ExtError::Invalid("key"));
        }
        let needs = match o.get("needs") {
            None => vec![Needs::None],
            Some(Value::Array(a)) => a.iter().map(|n| n.as_str().and_then(Needs::parse).ok_or(ExtError::Invalid("needs"))).collect::<Result<_, _>>()?,
            _ => return Err(ExtError::Invalid("needs")),
        };
        let group = text(o, "group")?;
        out.push(ToolbarEntry {
            id,
            group: if group.is_empty() { "recognize".to_string() } else { group },
            icon: text(o, "icon")?,
            tip,
            primary: o.get("primary").and_then(Value::as_bool).unwrap_or(false),
            key: key.to_ascii_uppercase(),
            needs,
        });
    }
    Ok(out)
}

/// A rectangle in physical pixels of the frozen screen, `[x, y, w, h]`.
pub type Rect = [i32; 4];

/// One recognised line and where it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub rect: Rect,
}

/// Sent to `oxelis-plugind` when a plugin's button is clicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub plugin: String,
    /// The toolbar entry `id` that was clicked.
    pub action: String,
    pub selection: Rect,
    pub lines: Vec<Line>,
    /// Name of the shared-memory section holding the selected pixels, when the plugin asked for them.
    pub image: Option<String>,
}

fn rect_from(v: Option<&Value>, k: &'static str) -> Result<Rect, ExtError> {
    let a = v.and_then(Value::as_array).ok_or(ExtError::Missing(k))?;
    if a.len() != 4 {
        return Err(ExtError::Invalid(k));
    }
    let mut r = [0; 4];
    for (i, n) in a.iter().enumerate() {
        r[i] = n.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or(ExtError::Invalid(k))?;
    }
    Ok(r)
}

fn string_from(v: &Value, k: &'static str) -> Result<String, ExtError> {
    v.get(k).and_then(Value::as_str).map(str::to_string).ok_or(ExtError::Missing(k))
}

fn lines_json(lines: &[Line]) -> Vec<Value> {
    lines.iter().map(|l| json!({"text": l.text, "box": l.rect})).collect()
}

impl Request {
    pub fn encode(&self) -> String {
        let mut v = json!({"plugin": self.plugin, "action": self.action, "selection": self.selection, "lines": lines_json(&self.lines)});
        if let Some(name) = &self.image {
            v["image"] = json!(name);
        }
        v.to_string()
    }

    pub fn decode(s: &str) -> Result<Request, ExtError> {
        let v: Value = serde_json::from_str(s).map_err(|e| ExtError::Json(e.to_string()))?;
        let mut lines = vec![];
        for l in v.get("lines").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            lines.push(Line { text: string_from(l, "text")?, rect: rect_from(l.get("box"), "box")? });
        }
        Ok(Request {
            plugin: string_from(&v, "plugin")?,
            action: string_from(&v, "action")?,
            selection: rect_from(v.get("selection"), "selection")?,
            lines,
            image: v.get("image").and_then(Value::as_str).map(str::to_string),
        })
    }
}

/// Text placed over a cell of the selection (a translated block, drawn where the original was).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub rect: Rect,
    pub text: String,
}

/// What a plugin asks the core to do. The core executes them in order; an instruction it does not
/// know is an error, never a silent skip.
#[derive(Clone, Debug, PartialEq)]
pub enum Instruction {
    /// Show text in the small panel beside the selection.
    PanelText { title: String, text: String },
    /// Optional rich panel (WebView2), only if the plugin asks for it and the runtime exists.
    PanelHtml { html: String },
    /// Draw `cells` over the selection, in place.
    OverlayGrid { cells: Vec<Cell> },
    /// Replace the recognised text (a model-pack OCR correcting the system one).
    OcrReplace { lines: Vec<Line> },
    Notify { text: String },
    Copy { text: String },
    /// Start something from the core's allow-list by name; the core checks the name and the plugin's grant.
    Run { name: String, args: Vec<String> },
    /// Show or hide the busy indicator on the button.
    Busy { on: bool },
    /// 0.0..=1.0 on the busy indicator.
    Progress { fraction: f32 },
}

impl Instruction {
    pub fn to_value(&self) -> Value {
        match self {
            Instruction::PanelText { title, text } => json!({"do": "panel.text", "title": title, "text": text}),
            Instruction::PanelHtml { html } => json!({"do": "panel.html", "html": html}),
            Instruction::OverlayGrid { cells } => {
                json!({"do": "overlay.grid", "cells": cells.iter().map(|c| json!({"box": c.rect, "text": c.text})).collect::<Vec<_>>()})
            }
            Instruction::OcrReplace { lines } => json!({"do": "ocr.replace", "lines": lines_json(lines)}),
            Instruction::Notify { text } => json!({"do": "notify", "text": text}),
            Instruction::Copy { text } => json!({"do": "copy", "text": text}),
            Instruction::Run { name, args } => json!({"do": "run", "name": name, "args": args}),
            Instruction::Busy { on } => json!({"do": "busy", "on": on}),
            Instruction::Progress { fraction } => json!({"do": "progress", "fraction": fraction}),
        }
    }

    pub fn from_value(v: &Value) -> Result<Instruction, ExtError> {
        let what = v.get("do").and_then(Value::as_str).ok_or(ExtError::Missing("do"))?;
        let boxed = |k: &'static str| -> Result<Vec<(Rect, String)>, ExtError> {
            v.get(k)
                .and_then(Value::as_array)
                .ok_or(ExtError::Missing(k))?
                .iter()
                .map(|c| Ok((rect_from(c.get("box"), "box")?, string_from(c, "text")?)))
                .collect()
        };
        Ok(match what {
            "panel.text" => Instruction::PanelText { title: v.get("title").and_then(Value::as_str).unwrap_or("").to_string(), text: string_from(v, "text")? },
            "panel.html" => Instruction::PanelHtml { html: string_from(v, "html")? },
            "overlay.grid" => Instruction::OverlayGrid { cells: boxed("cells")?.into_iter().map(|(rect, text)| Cell { rect, text }).collect() },
            "ocr.replace" => Instruction::OcrReplace { lines: boxed("lines")?.into_iter().map(|(rect, text)| Line { text, rect }).collect() },
            "notify" => Instruction::Notify { text: string_from(v, "text")? },
            "copy" => Instruction::Copy { text: string_from(v, "text")? },
            "run" => Instruction::Run {
                name: string_from(v, "name")?,
                args: v.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default(),
            },
            "busy" => Instruction::Busy { on: v.get("on").and_then(Value::as_bool).ok_or(ExtError::Missing("on"))? },
            "progress" => Instruction::Progress { fraction: v.get("fraction").and_then(Value::as_f64).ok_or(ExtError::Missing("fraction"))?.clamp(0.0, 1.0) as f32 },
            other => return Err(ExtError::Unknown(other.to_string())),
        })
    }
}

/// The answer to one [`Request`]: instructions to execute, or an error to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Response {
    Ok(Vec<Instruction>),
    Err(String),
}

impl Response {
    pub fn encode(&self) -> String {
        match self {
            Response::Ok(list) => json!({"ok": list.iter().map(Instruction::to_value).collect::<Vec<_>>()}).to_string(),
            Response::Err(e) => json!({"error": e}).to_string(),
        }
    }

    pub fn decode(s: &str) -> Result<Response, ExtError> {
        let v: Value = serde_json::from_str(s).map_err(|e| ExtError::Json(e.to_string()))?;
        if let Some(e) = v.get("error").and_then(Value::as_str) {
            return Ok(Response::Err(e.to_string()));
        }
        let list = v.get("ok").and_then(Value::as_array).ok_or(ExtError::Missing("ok"))?;
        Ok(Response::Ok(list.iter().map(Instruction::from_value).collect::<Result<_, _>>()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{"id":"translate","toolbar":[{"id":"translate","group":"recognize","icon":"","tip":"翻译","primary":true,"key":"t","needs":["ocr"]}]}"#;

    #[test]
    fn toolbar_is_read_without_running_anything() {
        let t = parse_toolbar(MANIFEST).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].id, "translate");
        assert_eq!(t[0].tip, "翻译");
        assert!(t[0].primary);
        assert_eq!(t[0].key, "T");
        assert_eq!(t[0].needs, vec![Needs::Ocr]);
    }

    #[test]
    fn a_manifest_without_toolbar_has_no_buttons() {
        assert_eq!(parse_toolbar(r#"{"id":"x"}"#).unwrap(), vec![]);
    }

    #[test]
    fn defaults_apply() {
        let t = parse_toolbar(r#"{"toolbar":[{"id":"a","tip":"A"}]}"#).unwrap();
        assert_eq!((t[0].group.as_str(), t[0].primary, t[0].needs.clone()), ("recognize", false, vec![Needs::None]));
    }

    #[test]
    fn bad_entries_reject_the_whole_field() {
        for bad in [
            r#"{"toolbar":{}}"#,
            r#"{"toolbar":[{"id":"","tip":"x"}]}"#,
            r#"{"toolbar":[{"id":"a b","tip":"x"}]}"#,
            r#"{"toolbar":[{"id":"a"}]}"#,
            r#"{"toolbar":[{"id":"a","tip":"x","key":"ab"}]}"#,
            r#"{"toolbar":[{"id":"a","tip":"x","needs":["root"]}]}"#,
            r#"{"toolbar":[{"id":"a","tip":"x"},{"id":"a","tip":"y"}]}"#,
        ] {
            assert!(parse_toolbar(bad).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..9).map(|i| format!(r#"{{"id":"b{i}","tip":"x"}}"#)).collect();
        assert!(parse_toolbar(&format!(r#"{{"toolbar":[{}]}}"#, many.join(","))).is_err());
        assert!(parse_toolbar("not json").is_err());
    }

    #[test]
    fn request_round_trips() {
        let r = Request {
            plugin: "translate".into(),
            action: "translate".into(),
            selection: [-100, 20, 300, 200],
            lines: vec![Line { text: "Hello \"world\"\n你好".into(), rect: [1, 2, 3, 4] }],
            image: Some("oxelis-img-1".into()),
        };
        assert_eq!(Request::decode(&r.encode()).unwrap(), r);
        let bare = Request { image: None, lines: vec![], ..r };
        assert_eq!(Request::decode(&bare.encode()).unwrap(), bare);
    }

    #[test]
    fn request_rejects_malformed_boxes() {
        assert!(Request::decode(r#"{"plugin":"p","action":"a","selection":[1,2,3]}"#).is_err());
        assert!(Request::decode(r#"{"plugin":"p","action":"a","selection":[1,2,3,99999999999]}"#).is_err());
        assert!(Request::decode(r#"{"action":"a","selection":[1,2,3,4]}"#).is_err());
    }

    #[test]
    fn every_instruction_round_trips() {
        let all = vec![
            Instruction::PanelText { title: "T".into(), text: "译文".into() },
            Instruction::PanelHtml { html: "<b>x</b>".into() },
            Instruction::OverlayGrid { cells: vec![Cell { rect: [0, 0, 10, 10], text: "a".into() }] },
            Instruction::OcrReplace { lines: vec![Line { text: "b".into(), rect: [1, 1, 2, 2] }] },
            Instruction::Notify { text: "n".into() },
            Instruction::Copy { text: "c".into() },
            Instruction::Run { name: "open_url".into(), args: vec!["https://x".into()] },
            Instruction::Busy { on: true },
            Instruction::Progress { fraction: 0.5 },
        ];
        assert_eq!(Response::decode(&Response::Ok(all.clone()).encode()).unwrap(), Response::Ok(all));
        assert_eq!(Response::decode(&Response::Err("boom".into()).encode()).unwrap(), Response::Err("boom".into()));
    }

    #[test]
    fn unknown_instruction_is_an_error_not_a_skip() {
        assert_eq!(Response::decode(r#"{"ok":[{"do":"format.disk"}]}"#), Err(ExtError::Unknown("format.disk".into())));
    }

    #[test]
    fn progress_is_clamped() {
        let v = json!({"do": "progress", "fraction": 7.0});
        assert_eq!(Instruction::from_value(&v).unwrap(), Instruction::Progress { fraction: 1.0 });
    }
}
