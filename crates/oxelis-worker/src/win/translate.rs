//! Translation off the UI thread. The app has no translation engine of its own: the engines are
//! registered by plugins (docs/design.md section 30). This module finds the installed plugins,
//! starts the ones that may run, picks a translator and posts the side-by-side grid to the overlay.

use super::http::WinHttp;
use super::overlay::post_translation;
use oxelis_plugins::{read_settings, scan, Activation, Limits, Plugin, PluginEngine, State, Trust};
use oxelis_translate::{translate_lines, EchoEngine, Engine};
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

/// The inference engine for a plugin that asked for `permissions.ml` (none for the others, so
/// the ONNX Runtime library is never loaded unless a plugin needs it).
pub fn ml_for(root: &Path, dir: &Path, manifest: &oxelis_plugins::Manifest) -> Option<(PathBuf, Arc<dyn oxelis_plugins::ml::Ml>)> {
    if !manifest.permissions.ml {
        return None;
    }
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
    Some((dir.to_path_buf(), Arc::new(oxelis_ml::LazyOrt::new(root.to_path_buf(), exe_dir))))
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
    let state = State::load(root);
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
        match state.activation(&manifest, found.trust) {
            Activation::Active => {}
            Activation::Off => {
                if found.trust != Trust::Official {
                    eprintln!("plugin {} ({:?}) is installed but not enabled: switch it on in the plugin manager (tray menu)", manifest.id, found.trust);
                }
                continue;
            }
            Activation::PermissionsChanged => {
                eprintln!("plugin {} asks for other permissions than you confirmed: confirm it again in the plugin manager", manifest.id);
                continue;
            }
        }
        let source = match found.read_source() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("plugin {}: {e}", manifest.id);
                continue;
            }
        };
        let settings = read_settings(root, &manifest.id);
        let needs_key = manifest.settings.iter().any(|s| s.secret && s.default.is_empty() && !settings.contains_key(&s.key));
        match Plugin::load_with_ml(manifest.clone(), found.trust, &source, Arc::new(WinHttp), settings, Limits::default(), ml_for(root, &found.dir, &manifest)) {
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

/// Runs `f` with the translation engine the user has (a plugin's translator, or the development
/// echo engine); the error says what to install when there is none.
pub fn with_engine<R>(f: impl FnOnce(&mut dyn Engine) -> Result<R, oxelis_translate::Error>) -> Result<(String, R), String> {
    let wanted = std::env::var("OXELIS_TRANSLATE_ENGINE").ok().map(|s| s.to_ascii_lowercase());
    if wanted.as_deref() == Some("echo") {
        // a development aid: marks the text instead of translating it, no plugin needed
        return f(&mut EchoEngine).map(|out| ("echo".to_string(), out)).map_err(|e| e.to_string());
    }
    let root = plugins_root();
    let (plugins, offers) = load_plugins(&root);
    let pick = match &wanted {
        Some(w) => offers.iter().find(|o| o.translator.eq_ignore_ascii_case(w) || o.label.to_ascii_lowercase().contains(w.as_str())),
        None => offers.first(),
    };
    match pick {
        None if offers.is_empty() => Err(format!(
            "没有翻译插件。\nOxelis 本身不带翻译引擎，要翻译请安装翻译插件：\n1. 从 https://github.com/noctide/oxelis-meadow 下载官方插件\n2. 放进 {}\n（托盘菜单「插件…」可以启用和设置）",
            root.join("official").display()
        )),
        None => Err(format!(
            "找不到翻译器 \"{}\"。已安装：{}",
            wanted.unwrap_or_default(),
            offers.iter().map(|o| o.translator.as_str()).collect::<Vec<_>>().join("、")
        )),
        Some(offer) => {
            let mut engine = PluginEngine { plugin: &plugins[offer.plugin], translator: offer.translator.clone() };
            f(&mut engine as &mut dyn Engine).map(|out| (offer.label.clone(), out)).map_err(|e| e.to_string())
        }
    }
}

/// Translates plain texts (no layout), for the MCP tools.
pub fn translate_texts(texts: &[String], target: &str) -> Result<(String, Vec<String>), String> {
    with_engine(|e| e.translate(texts, None, target))
}

/// Starts translating `lines` (the displayed original, icons blanked) in the background.
pub fn spawn(hwnd: isize, lines: Vec<String>, max_cells: usize) {
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let target = target_language();
        let result: Result<(String, Vec<String>), String> = with_engine(|e| translate_lines(&lines, &target, e, max_cells));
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
