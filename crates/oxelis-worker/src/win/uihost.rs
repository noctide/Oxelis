//! Plugins in the editor (docs/design.md 30.11): the plugins that declare `provides` in their
//! manifest are started when the selection becomes editable. They add buttons and text panels,
//! change colours and the place of the toolbar, and see the OCR result before it is shown.
//! QuickJS is not `Send`, so the host lives on the overlay's thread and every call is made from
//! there; a plugin call is short or is stopped by the time limit.

use super::http::WinHttp;
use super::translate::plugins_root;
use crate::toolbar::Item;
use crate::uiext::{self, Contribution, LayoutPrefs, Request, Theme, When};
use oxelis_plugins::{read_settings, scan, Activation, Limits, Plugin, State};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// A text panel a plugin registered.
pub struct PanelDef {
    /// `plugin-id:panel-id`; also the id of its toolbar button.
    pub key: String,
    pub title: String,
    /// Below the toolbar instead of right of the selection.
    pub bottom: bool,
    plugin: usize,
    id: String,
}

enum Target {
    Button { plugin: usize, id: String },
    Panel,
}

pub struct UiHost {
    plugins: Vec<Plugin>,
    targets: Vec<(String, Target)>,
    contributions: Vec<Contribution>,
    pub panels: Vec<PanelDef>,
    pub hidden: Vec<String>,
    pub theme: Theme,
    pub layout: LayoutPrefs,
}

/// What the editor shows now, for `oxelis.app.*` and the arguments of handlers.
pub struct Context {
    pub selection: (i32, i32, i32, i32),
    pub lines: Option<Vec<String>>,
    pub translation: Option<Vec<String>>,
}

impl Context {
    fn value(&self) -> Value {
        let (x, y, w, h) = self.selection;
        json!({
            "text": self.lines.as_ref().map(|l| l.join("\n")),
            "lines": self.lines,
            "translation": self.translation.as_ref().map(|l| l.join("\n")),
            "selection": { "x": x, "y": y, "w": w, "h": h },
        })
    }

    fn args(&self) -> Value {
        let (x, y, w, h) = self.selection;
        json!({ "x": x, "y": y, "w": w, "h": h })
    }
}

impl UiHost {
    /// Starts the enabled plugins that declare what they add to the editor. Failures are reported
    /// on stderr and skip that plugin only.
    pub fn load() -> UiHost {
        Self::load_from(&plugins_root())
    }

    fn load_from(root: &Path) -> UiHost {
        let state = State::load(root);
        let mut host = UiHost {
            plugins: Vec::new(),
            targets: Vec::new(),
            contributions: Vec::new(),
            panels: Vec::new(),
            hidden: Vec::new(),
            theme: Theme::default(),
            layout: LayoutPrefs::default(),
        };
        for found in scan(root) {
            let Ok(manifest) = found.manifest.clone() else { continue };
            if !manifest.provides.iter().any(|p| matches!(p.as_str(), "buttons" | "panels" | "theme" | "layout" | "events")) || state.activation(&manifest, found.trust) != Activation::Active {
                continue;
            }
            let source = match found.read_source() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("plugin {}: {e}", manifest.id);
                    continue;
                }
            };
            let settings = read_settings(root, &manifest.id);
            let plugin = match Plugin::load_full(manifest.clone(), found.trust, &source, Arc::new(WinHttp), settings, Limits::default(), super::translate::ml_for(root, &found.dir, &manifest), found.strings(&oxelis_i18n::current())) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}");
                    continue;
                }
            };
            let index = host.plugins.len();
            for r in plugin.registrations() {
                let key = format!("{}:{}", manifest.id, r.id);
                let group = uiext::group_index(r.data.get("group").and_then(Value::as_str).unwrap_or("output"));
                let when = When::parse(r.data.get("when").and_then(Value::as_str));
                let glyph = r.data.get("icon").and_then(Value::as_str).unwrap_or("?").to_string();
                match r.kind.as_str() {
                    "button" => {
                        let tip = r.data.get("tip").and_then(Value::as_str).unwrap_or(&r.name).to_string();
                        host.contributions.push(Contribution { id: key.clone(), tip: format!("{tip} ({})", manifest.name), glyph, group, when });
                        host.targets.push((key, Target::Button { plugin: index, id: r.id.clone() }));
                    }
                    "panel" => {
                        host.contributions.push(Contribution { id: key.clone(), tip: format!("{} ({})", r.name, manifest.name), glyph, group, when });
                        host.targets.push((key.clone(), Target::Panel));
                        host.panels.push(PanelDef {
                            key,
                            title: r.name.clone(),
                            bottom: r.data.get("anchor").and_then(Value::as_str) == Some("bottom"),
                            plugin: index,
                            id: r.id.clone(),
                        });
                    }
                    "hide" => host.hidden.extend(r.data.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string))),
                    "theme" => host.theme = Theme::from_json(&r.data),
                    "layout" => host.layout = LayoutPrefs::from_json(&r.data),
                    _ => {}
                }
            }
            host.plugins.push(plugin);
        }
        host
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// The toolbar with the plugins' changes applied.
    pub fn toolbar(&self, builtins: Vec<Item>) -> Vec<Item> {
        uiext::build(builtins, &self.contributions, &self.hidden)
    }

    /// The plugins' buttons and panel switches as (id, glyph), for the strip on the result screen.
    pub fn strip(&self) -> Vec<(String, String)> {
        self.contributions.iter().filter(|c| c.when.in_result()).map(|c| (c.id.clone(), c.glyph.clone())).collect()
    }

    pub fn is_panel(&self, item_id: &str) -> bool {
        self.targets.iter().any(|(k, t)| k == item_id && matches!(t, Target::Panel))
    }

    pub fn owns(&self, item_id: &str) -> bool {
        self.targets.iter().any(|(k, _)| k == item_id)
    }

    /// A plugin's button was pressed.
    pub fn click(&self, item_id: &str, ctx: &Context) -> Vec<(String, Request)> {
        let Some((_, Target::Button { plugin, id })) = self.targets.iter().find(|(k, _)| k == item_id) else { return Vec::new() };
        let p = &self.plugins[*plugin];
        let mut out = Vec::new();
        if let Err(e) = p.set_context(&ctx.value()).and_then(|_| p.call("button", id, &ctx.args())) {
            out.push(self.failure(*plugin, &e));
        }
        out.extend(self.requests_of(*plugin));
        out
    }

    /// The lines of a panel (empty and logged when the plugin fails).
    pub fn render_panel(&self, index: usize, ctx: &Context) -> Vec<String> {
        let def = &self.panels[index];
        let p = &self.plugins[def.plugin];
        match p.set_context(&ctx.value()).and_then(|_| p.call("panel", &def.id, &ctx.args())) {
            Ok(v) => v.as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).take(60).collect(),
            Err(e) => vec![e.chars().take(120).collect()],
        }
    }

    /// Lets the plugins post-process freshly recognised lines (`source`: "fast" or "accurate").
    /// Returns the new lines when some plugin changed them.
    pub fn transform_ocr(&self, lines: &[String], source: &str, ctx: &Context) -> (Option<Vec<String>>, Vec<(String, Request)>) {
        let mut cur: Option<Vec<String>> = None;
        let mut requests = Vec::new();
        for (i, p) in self.plugins.iter().enumerate() {
            let now = cur.as_deref().unwrap_or(lines);
            let payload = json!({ "lines": now, "source": source });
            let out = p.set_context(&ctx.value()).and_then(|_| p.call("event", "ocr", &payload));
            match out {
                Ok(v) => {
                    if let Some(new) = v.get("lines").and_then(Value::as_array) {
                        let new: Vec<String> = new.iter().filter_map(|l| l.as_str().map(str::to_string)).collect();
                        cur = Some(new);
                    }
                }
                Err(e) => requests.push(self.failure(i, &e)),
            }
            requests.extend(self.requests_of(i));
        }
        (cur, requests)
    }

    /// Tells the plugins about something that happened (`selection`, `translated`, ...); nothing is returned.
    pub fn notify(&self, event: &str, payload: &Value, ctx: &Context) -> Vec<(String, Request)> {
        let mut requests = Vec::new();
        for (i, p) in self.plugins.iter().enumerate() {
            if let Err(e) = p.set_context(&ctx.value()).and_then(|_| p.call("event", event, payload)) {
                requests.push(self.failure(i, &e));
            }
            requests.extend(self.requests_of(i));
        }
        requests
    }

    /// A plugin call failed: the user sees it as a notice (and it goes to the console), so a click
    /// is never silent.
    fn failure(&self, index: usize, error: &str) -> (String, Request) {
        let p = &self.plugins[index];
        eprintln!("{error}");
        let short: String = error.lines().next().unwrap_or("").chars().take(160).collect();
        (p.manifest.id.clone(), Request::Notify(format!("{}: {short}", p.manifest.name)))
    }

    /// What plugin `index` asked for, minus what it has no permission for.
    fn requests_of(&self, index: usize) -> Vec<(String, Request)> {
        let p = &self.plugins[index];
        uiext::parse_requests(&p.take_requests())
            .into_iter()
            .filter(|r| match r {
                Request::Copy(_) if !p.manifest.permissions.clipboard => {
                    eprintln!("plugin {}: copying to the clipboard needs permissions.clipboard in its manifest", p.manifest.id);
                    false
                }
                _ => true,
            })
            .map(|r| (p.manifest.id.clone(), r))
            .collect()
    }
}
