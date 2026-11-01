//! Translation off the UI thread. The app has no translation engine of its own: the engines are
//! registered by plugins (docs/design.md section 30). This module finds the installed plugins,
//! starts the ones that may run, picks a translator and posts the side-by-side grid to the overlay.

use super::http::WinHttp;
use super::overlay::post_translation;
use oxelis_plugins::{scan, Limits, Plugin, PluginEngine, Trust};
use oxelis_translate::{translate_lines, EchoEngine, Engine};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Target language: `OXELIS_TRANSLATE_TO` (default `zh-CN`).
pub fn target_language() -> String {
    std::env::var("OXELIS_TRANSLATE_TO").unwrap_or_else(|_| "zh-CN".to_string())
}

/// The plugins folder: `OXELIS_PLUGINS`, else `plugins` next to the executable, else
/// `%APPDATA%\Oxelis\plugins`.
pub fn plugins_root() -> PathBuf {
    if let Some(p) = std::env::var_os("OXELIS_PLUGINS") {
        return PathBuf::from(p);
    }
    if let Some(next_to_exe) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("plugins"))) {
        if next_to_exe.is_dir() {
            return next_to_exe;
        }
    }
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Oxelis").join("plugins")).unwrap_or_else(|| PathBuf::from("plugins"))
}

/// Ids of the community and dev plugins the user has switched on: `<root>/enabled.txt`, one id per
/// line. (A settings page with a permission prompt replaces this file; until then, adding an id
/// here is the confirmation. Official plugins need no entry.)
fn enabled_ids(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("enabled.txt"))
        .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect())
        .unwrap_or_default()
}

/// The user's settings of a plugin: `<root>/data/<id>.json`, an object of strings.
fn plugin_settings(root: &Path, id: &str) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(root.join("data").join(format!("{id}.json"))) else { return HashMap::new() };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text) else {
        eprintln!("plugin settings of {id}: data/{id}.json is not a JSON object; ignored");
        return HashMap::new();
    };
    map.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect()
}

/// A translator some plugin registered.
struct Offer {
    plugin: usize,
    translator: String,
    /// "Plugin name / translator", for the panel.
    label: String,
    /// The plugin has a secret setting (an API key) that nobody filled in yet: it is offered last.
    needs_key: bool,
}

fn load_plugins(root: &Path) -> (Vec<Plugin>, Vec<Offer>) {
    let enabled = enabled_ids(root);
    let mut plugins = Vec::new();
    let mut offers = Vec::new();
    for found in scan(root) {
        let manifest = match &found.manifest {
            Ok(m) => m.clone(),
            Err(e) => {
                eprintln!("plugin {}: {e}", found.dir.display());
                continue;
            }
        };
        if found.trust != Trust::Official && !enabled.contains(&manifest.id) {
            eprintln!("plugin {} ({:?}) is installed but not enabled: add its id to {}", manifest.id, found.trust, root.join("enabled.txt").display());
            continue;
        }
        let source = match found.read_source() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("plugin {}: {e}", manifest.id);
                continue;
            }
        };
        let settings = plugin_settings(root, &manifest.id);
        if found.trust != Trust::Official {
            eprintln!("starting {:?} plugin {} with permissions {:?}", found.trust, manifest.id, manifest.permissions);
        }
        let needs_key = manifest.settings.iter().any(|s| s.secret && s.default.is_empty() && !settings.contains_key(&s.key));
        match Plugin::load(manifest.clone(), found.trust, &source, Arc::new(WinHttp), settings, Limits::default()) {
            Ok(plugin) => {
                for r in plugin.registrations().into_iter().filter(|r| r.kind == "translate") {
                    offers.push(Offer { plugin: plugins.len(), translator: r.id.clone(), label: format!("{} / {}", manifest.name, r.name), needs_key });
                }
                plugins.push(plugin);
            }
            Err(e) => eprintln!("{e}"),
        }
    }
    // translators that work out of the box come first (the order stays by plugin name otherwise)
    offers.sort_by_key(|o| o.needs_key);
    (plugins, offers)
}

/// Starts translating `lines` (the displayed original, icons blanked) in the background.
pub fn spawn(hwnd: isize, lines: Vec<String>, max_cells: usize) {
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let target = target_language();
        let wanted = std::env::var("OXELIS_TRANSLATE_ENGINE").ok().map(|s| s.to_ascii_lowercase());
        let result: Result<(String, Vec<String>), String> = if wanted.as_deref() == Some("echo") {
            // a development aid: marks the text instead of translating it, no plugin needed
            translate_lines(&lines, &target, &mut EchoEngine, max_cells).map(|out| ("echo".to_string(), out)).map_err(|e| e.to_string())
        } else {
            let root = plugins_root();
            let (plugins, offers) = load_plugins(&root);
            let pick = match &wanted {
                Some(w) => offers.iter().find(|o| o.translator.eq_ignore_ascii_case(w) || o.label.to_ascii_lowercase().contains(w.as_str())),
                None => offers.first(),
            };
            match pick {
                None if offers.is_empty() => Err(format!(
                    "没有翻译插件。Oxelis 本身不带翻译引擎：把翻译插件的文件夹放进 {} 即可（官方插件放 official，其他放 community 并在 enabled.txt 里写上它的 id）",
                    root.join("official").display()
                )),
                None => Err(format!(
                    "找不到翻译器 \"{}\"。已安装：{}",
                    wanted.unwrap_or_default(),
                    offers.iter().map(|o| o.translator.as_str()).collect::<Vec<_>>().join("、")
                )),
                Some(offer) => {
                    let mut engine = PluginEngine { plugin: &plugins[offer.plugin], translator: offer.translator.clone() };
                    translate_lines(&lines, &target, &mut engine as &mut dyn Engine, max_cells)
                        .map(|out| (offer.label.clone(), out))
                        .map_err(|e| e.to_string())
                }
            }
        };
        println!(
            "translate (-> {target}, used {}) finished in {} ms: {}",
            result.as_ref().map(|(n, _)| n.as_str()).unwrap_or("-"),
            started.elapsed().as_millis(),
            if result.is_ok() { "ok" } else { "failed" }
        );
        if let Err(e) = &result {
            eprintln!("translation failed: {e}");
        }
        post_translation(hwnd, result);
    });
}
