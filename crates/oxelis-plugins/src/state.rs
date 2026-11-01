//! What the user decided about the plugins, and the settings he typed in. Plain files next to the
//! plugins, written atomically:
//!
//! * `<root>/state.json`: `{ "enabled": { "<id>": "<permission fingerprint>" }, "disabled": ["<id>"] }`
//! * `<root>/data/<id>.json`: the plugin's settings, an object of strings.
//!
//! A community or dev plugin runs only when the user confirmed *exactly the permissions it has
//! now*: the fingerprint of its permissions is stored with the confirmation, so an update that asks
//! for more (a new host) must be confirmed again. Official plugins run unless the user switched
//! them off.

use crate::manifest::{Manifest, Permissions, Trust};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// A short text that changes whenever the permissions of a plugin change.
pub fn fingerprint(p: &Permissions) -> String {
    let mut net = p.net.clone();
    net.sort();
    let mut from_settings = p.net_from_settings.clone();
    from_settings.sort();
    format!("net={};settings={};clipboard={}", net.join(","), from_settings.join(","), p.clipboard as u8)
}

/// Why a plugin does or does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activation {
    Active,
    /// The user switched it off (official plugins) or never switched it on (community, dev).
    Off,
    /// Its permissions are not the ones the user confirmed: it must be confirmed again.
    PermissionsChanged,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    enabled: BTreeMap<String, String>,
    disabled: BTreeSet<String>,
}

fn write_atomically(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp: PathBuf = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

impl State {
    /// Reads `<root>/state.json`; a missing or damaged file is an empty state (nothing confirmed).
    pub fn load(root: &Path) -> State {
        let Ok(text) = std::fs::read_to_string(root.join("state.json")) else { return State::default() };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { return State::default() };
        State {
            enabled: v["enabled"].as_object().map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect()).unwrap_or_default(),
            disabled: v["disabled"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let v = json!({ "enabled": self.enabled, "disabled": self.disabled });
        write_atomically(&root.join("state.json"), &serde_json::to_string_pretty(&v).unwrap_or_default())
    }

    pub fn activation(&self, manifest: &Manifest, trust: Trust) -> Activation {
        match trust {
            Trust::Official => {
                if self.disabled.contains(&manifest.id) {
                    Activation::Off
                } else {
                    Activation::Active
                }
            }
            Trust::Community | Trust::Dev => match self.enabled.get(&manifest.id) {
                None => Activation::Off,
                Some(f) if *f == fingerprint(&manifest.permissions) => Activation::Active,
                Some(_) => Activation::PermissionsChanged,
            },
        }
    }

    /// The user agrees: official plugins are taken off the disabled list; the others are recorded
    /// with the permissions they have now.
    pub fn enable(&mut self, manifest: &Manifest, trust: Trust) {
        self.disabled.remove(&manifest.id);
        if trust != Trust::Official {
            self.enabled.insert(manifest.id.clone(), fingerprint(&manifest.permissions));
        }
    }

    pub fn disable(&mut self, manifest: &Manifest, trust: Trust) {
        if trust == Trust::Official {
            self.disabled.insert(manifest.id.clone());
        } else {
            self.enabled.remove(&manifest.id);
        }
    }
}

fn settings_path(root: &Path, id: &str) -> PathBuf {
    root.join("data").join(format!("{id}.json"))
}

/// The user's settings of a plugin (strings only); missing or damaged: empty.
pub fn read_settings(root: &Path, id: &str) -> std::collections::HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(settings_path(root, id)) else { return Default::default() };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect(),
        _ => Default::default(),
    }
}

/// Stores `values` for the declared `keys` of a plugin and leaves every other key of the file
/// alone. An empty value removes the key.
pub fn write_settings(root: &Path, id: &str, keys: &[String], values: &std::collections::HashMap<String, String>) -> Result<(), String> {
    let path = settings_path(root, id);
    let mut map: Map<String, Value> = match std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for key in keys {
        match values.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            Some(v) => {
                map.insert(key.clone(), Value::String(v.to_string()));
            }
            None => {
                map.remove(key);
            }
        }
    }
    write_atomically(&path, &serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxelis-state-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn manifest(net: &str) -> Manifest {
        Manifest::parse(&format!(r#"{{"id":"p1","version":"1.0.0","permissions":{{"net":[{net}]}}}}"#)).unwrap()
    }

    #[test]
    fn official_plugins_run_until_switched_off() {
        let m = manifest(r#""a.com""#);
        let mut s = State::default();
        assert_eq!(s.activation(&m, Trust::Official), Activation::Active);
        s.disable(&m, Trust::Official);
        assert_eq!(s.activation(&m, Trust::Official), Activation::Off);
        s.enable(&m, Trust::Official);
        assert_eq!(s.activation(&m, Trust::Official), Activation::Active);
    }

    #[test]
    fn community_plugins_need_a_confirmation_of_exactly_their_permissions() {
        let m = manifest(r#""a.com""#);
        let mut s = State::default();
        assert_eq!(s.activation(&m, Trust::Community), Activation::Off);
        s.enable(&m, Trust::Community);
        assert_eq!(s.activation(&m, Trust::Community), Activation::Active);
        // an update that asks for one more host must be confirmed again
        let updated = manifest(r#""a.com","b.com""#);
        assert_eq!(s.activation(&updated, Trust::Community), Activation::PermissionsChanged);
        // the order of the hosts does not matter
        assert_eq!(s.activation(&manifest(r#""a.com""#), Trust::Dev), Activation::Active);
        s.disable(&m, Trust::Community);
        assert_eq!(s.activation(&m, Trust::Community), Activation::Off);
    }

    #[test]
    fn the_state_survives_a_restart_and_a_damaged_file_means_nothing_is_confirmed() {
        let root = temp("state");
        let m = manifest(r#""a.com""#);
        let mut s = State::default();
        s.enable(&m, Trust::Community);
        s.disable(&Manifest::parse(r#"{"id":"off1","version":"1.0.0"}"#).unwrap(), Trust::Official);
        s.save(&root).unwrap();
        assert_eq!(State::load(&root), s);
        std::fs::write(root.join("state.json"), "{ not json").unwrap();
        assert_eq!(State::load(&root), State::default());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_are_merged_not_replaced() {
        let root = temp("settings");
        let keys = vec!["api_key".to_string(), "plan".to_string()];
        write_settings(&root, "p1", &keys, &HashMap::from([("api_key".to_string(), " secret ".to_string()), ("plan".to_string(), "pro".to_string())])).unwrap();
        // a key the manifest does not declare (written by hand) is kept
        let path = root.join("data").join("p1.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v["extra"] = json!("keep me");
        std::fs::write(&path, v.to_string()).unwrap();
        // clearing a field removes the key
        write_settings(&root, "p1", &keys, &HashMap::from([("api_key".to_string(), "".to_string()), ("plan".to_string(), "free".to_string())])).unwrap();
        let read = read_settings(&root, "p1");
        assert_eq!(read.get("plan").map(String::as_str), Some("free"));
        assert!(!read.contains_key("api_key"));
        assert_eq!(read.get("extra").map(String::as_str), Some("keep me"));
        assert!(read_settings(&root, "nobody").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
