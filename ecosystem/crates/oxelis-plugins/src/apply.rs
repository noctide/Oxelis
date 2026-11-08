//! Applying the enabled plugins: every plugin that is on is loaded in its own sandbox, in the order of
//! its id, and what it registered as a theme or a layout is written to `<root>/runtime.txt`, a plain
//! `key=value` file the core app reads without a JSON parser:
//!
//! ```text
//! accent=#ffb300
//! bar=#2a1f0d
//! bar_position=top
//! ```
//!
//! Only keys that have a valid value are written; a later plugin overrides an earlier one key by key;
//! nothing contributed means an empty file. A plugin that fails does not stop the others; the reason
//! goes to `<root>/plugind.log` (the last lines only). `oxelis-plugind --apply` is this, as a program.

use crate::manifest::Trust;
use crate::state::{read_settings, Activation, State};
use crate::{store, Limits, Plugin};
use oxelis_translate::Http;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// A theme or layout plugin has no business on the network.
struct NoNet;

impl Http for NoNet {
    fn request(&self, _: &str, _: &str, _: &[(String, String)], _: Option<&[u8]>) -> Result<Vec<u8>, String> {
        Err("no network while applying plugins".into())
    }
}

const LOG_LINES: usize = 100;

/// `#rrggbb` (any case) as `#rrggbb` in lower case; anything else is None.
fn color(v: &serde_json::Value) -> Option<String> {
    let t = v.as_str()?;
    let hex = t.strip_prefix('#')?;
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| t.to_ascii_lowercase())
}

/// What the enabled plugins under `root` contribute: the `key=value` pairs and the problems met.
pub fn compute(root: &Path) -> (Vec<(String, String)>, Vec<String>) {
    let state = State::load(root);
    let mut found = store::scan(root);
    found.sort_by(|a, b| {
        let id = |f: &store::Found| f.manifest.as_ref().map(|m| m.id.clone()).unwrap_or_default();
        id(a).cmp(&id(b))
    });
    let limits = Limits { memory_bytes: 32 * 1024 * 1024, call_timeout: Duration::from_secs(3) };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut problems = Vec::new();
    let mut set = |key: &str, value: String| {
        out.retain(|(k, _)| k != key);
        out.push((key.to_string(), value));
    };
    for f in &found {
        let Ok(m) = &f.manifest else { continue };
        if state.activation(m, f.trust) != Activation::Active {
            continue;
        }
        let source = match f.read_source() {
            Ok(s) if s.trim().is_empty() => continue,
            Ok(s) => s,
            Err(e) => {
                problems.push(format!("{}: {e}", m.id));
                continue;
            }
        };
        let trust: Trust = f.trust;
        let http: Arc<dyn Http + Send + Sync> = Arc::new(NoNet);
        let settings: HashMap<String, String> = read_settings(root, &m.id);
        // a plugin that panics or fails is skipped; the others go on
        let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Plugin::load(m.clone(), trust, &source, http, settings, limits)));
        let plugin = match loaded {
            Ok(Ok(p)) => p,
            Ok(Err(e)) => {
                problems.push(format!("{}: {}", m.id, e.replace('\n', " ")));
                continue;
            }
            Err(_) => {
                problems.push(format!("{}: the plugin crashed", m.id));
                continue;
            }
        };
        for r in plugin.registrations() {
            match r.kind.as_str() {
                "theme" => {
                    for key in ["accent", "bar"] {
                        match color(&r.data[key]) {
                            Some(c) => set(key, c),
                            None if !r.data[key].is_null() => problems.push(format!("{}: theme.{key} is not #rrggbb, ignored", m.id)),
                            None => {}
                        }
                    }
                }
                "layout" => match r.data["barPosition"].as_str() {
                    Some(p @ ("top" | "bottom")) => set("bar_position", p.to_string()),
                    Some(_) => problems.push(format!("{}: layout.barPosition is not top or bottom, ignored", m.id)),
                    None => {}
                },
                _ => {}
            }
        }
    }
    let order = ["accent", "bar", "bar_position"];
    out.sort_by_key(|(k, _)| order.iter().position(|o| o == k).unwrap_or(order.len()));
    (out, problems)
}

fn write_atomically(path: &Path, text: &str) -> Result<(), String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_log(root: &Path, problems: &[String]) {
    if problems.is_empty() {
        return;
    }
    let path = root.join("plugind.log");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut lines: Vec<String> = old.lines().map(str::to_string).collect();
    lines.extend(problems.iter().map(|p| format!("[{stamp}] {}", p.replace(['\r', '\n'], " "))));
    let keep = lines.len().saturating_sub(LOG_LINES);
    let _ = write_atomically(&path, &(lines[keep..].join("\n") + "\n"));
}

/// Loads the enabled plugins and rewrites `<root>/runtime.txt`.
pub fn apply(root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let (pairs, problems) = compute(root);
    let text: String = pairs.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    write_atomically(&root.join("runtime.txt"), &text)?;
    write_log(root, &problems);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(root: &Path, tier: &str, id: &str, js: &str) {
        let d = root.join(tier).join(id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("manifest.json"), format!(r#"{{"id":"{id}","name":"{id}","version":"1.0.0","author":"x","description":"d","main":"main.js","provides":["theme"]}}"#)).unwrap();
        std::fs::write(d.join("main.js"), js).unwrap();
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("oxelis-apply-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    const AMBER: &str = "module.exports = { onload(oxelis) { oxelis.theme.set({ accent: '#ffb300', bar: '#2a1f0d' }); oxelis.layout.set({ barPosition: 'top' }); } };";

    #[test]
    fn amber_gives_its_colours_and_a_disabled_one_gives_nothing() {
        let root = temp("amber");
        plugin(&root, "official", "theme-amber", AMBER);
        apply(&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("runtime.txt")).unwrap(), "accent=#ffb300\nbar=#2a1f0d\nbar_position=top\n");
        let mut state = State::load(&root);
        let found = store::scan(&root);
        state.disable(found[0].manifest.as_ref().unwrap(), Trust::Official);
        state.save(&root).unwrap();
        apply(&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("runtime.txt")).unwrap(), "");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn community_runs_only_when_confirmed_and_bad_values_are_dropped() {
        let root = temp("bad");
        plugin(&root, "community", "zz-bad", "module.exports = { onload(o) { o.theme.set({ accent: 'red', bar: '#12345' }); o.layout.set({ barPosition: 'left' }); } };");
        plugin(&root, "community", "aa-ok", "module.exports = { onload(o) { o.theme.set({ accent: '#ABCDEF' }); } };");
        plugin(&root, "official", "mm-broken", "this is not javascript (");
        apply(&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("runtime.txt")).unwrap(), "", "unconfirmed community plugins do not run");
        let mut state = State::load(&root);
        for f in store::scan(&root).iter().filter(|f| f.trust == Trust::Community) {
            state.enable(f.manifest.as_ref().unwrap(), Trust::Community);
        }
        state.save(&root).unwrap();
        apply(&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("runtime.txt")).unwrap(), "accent=#abcdef\n");
        let log = std::fs::read_to_string(root.join("plugind.log")).unwrap();
        assert!(log.contains("mm-broken") && log.contains("zz-bad: theme.accent"), "{log}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_later_plugin_overrides_an_earlier_one() {
        let root = temp("order");
        plugin(&root, "official", "a-first", "module.exports = { onload(o) { o.theme.set({ accent: '#111111', bar: '#222222' }); } };");
        plugin(&root, "official", "b-second", "module.exports = { onload(o) { o.theme.set({ accent: '#333333' }); } };");
        apply(&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("runtime.txt")).unwrap(), "accent=#333333\nbar=#222222\n");
        let _ = std::fs::remove_dir_all(&root);
    }
}
