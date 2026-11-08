//! What the user decided about the plugins, and the settings he typed in. Plain files next to the
//! plugins, written atomically:
//!
//! * `<root>/state.json`: `{ "enabled": { "<id>": "<permission fingerprint>" }, "disabled": ["<id>"] }`
//! * `<root>/data/<id>.json`: the plugin's settings, an object of strings.
//!
//! A community or dev plugin runs only when the user confirmed *exactly the permissions it has
//! now*: the fingerprint of its permissions is stored with the confirmation, so an update that asks
//! for more (a new host) must be confirmed again. Official plugins already in place run unless the
//! user switched them off; but whatever the manager installs starts off (`on_install`).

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
    // `ml` is added only when asked for, so confirmations made before it existed stay valid
    format!("net={};settings={};clipboard={}{}", net.join(","), from_settings.join(","), p.clipboard as u8, if p.ml { ";ml=1" } else { "" })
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

    /// Called when the manager has put a plugin on disk. A plugin that was not there before starts
    /// switched OFF, official ones too: the user turns it on after seeing what it is. An update of
    /// a plugin that is already installed keeps the user's choice (a community plugin whose
    /// permissions grew falls back to `PermissionsChanged` by its fingerprint).
    pub fn on_install(&mut self, manifest: &Manifest, trust: Trust, was_installed: bool) {
        if !was_installed {
            self.disable(manifest, trust);
        }
    }

    /// Drops everything remembered about `id` (the plugin was removed).
    pub fn forget(&mut self, id: &str) {
        self.enabled.remove(id);
        self.disabled.remove(id);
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

/// Encrypts and decrypts secrets for the current user. The Windows build installs DPAPI
/// (`CryptProtectData`); the key never leaves the system, and a copy of the file on another
/// account or machine cannot be read.
#[derive(Clone, Copy)]
pub struct Protector {
    pub protect: fn(&[u8]) -> Option<Vec<u8>>,
    pub unprotect: fn(&[u8]) -> Option<Vec<u8>>,
}

static PROTECTOR: std::sync::OnceLock<Protector> = std::sync::OnceLock::new();

/// Installs the protector used by `read_settings` and `write_settings` (once per process).
pub fn install_protector(p: Protector) {
    let _ = PROTECTOR.set(p);
}

const SEALED: &str = "dpapi:";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    s.len().is_multiple_of(2).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// The user's settings of a plugin (strings only); missing or damaged: empty. Sealed secrets are
/// opened; one that cannot be opened (another account) is left out, as if never entered.
pub fn read_settings(root: &Path, id: &str) -> std::collections::HashMap<String, String> {
    read_settings_with(root, id, PROTECTOR.get())
}

fn read_settings_with(root: &Path, id: &str, protector: Option<&Protector>) -> std::collections::HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(settings_path(root, id)) else { return Default::default() };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else { return Default::default() };
    map.into_iter()
        .filter_map(|(k, v)| {
            let v = v.as_str()?;
            match v.strip_prefix(SEALED) {
                None => Some((k, v.to_string())),
                Some(sealed) => {
                    let plain = protector.and_then(|p| (p.unprotect)(&unhex(sealed)?)).and_then(|b| String::from_utf8(b).ok());
                    if plain.is_none() {
                        eprintln!("plugin {id}: the stored value of {k:?} cannot be opened on this account; enter it again");
                    }
                    plain.map(|p| (k, p))
                }
            }
        })
        .collect()
}

/// Stores `values` for the declared `keys` of a plugin and leaves every other key of the file
/// alone. An empty value removes the key. Keys in `secret` are sealed with the installed protector
/// (where there is none, as on a test machine, they are stored as they are); if sealing fails
/// nothing is written, so a secret is never silently stored in the clear.
pub fn write_settings(root: &Path, id: &str, keys: &[String], secret: &[String], values: &std::collections::HashMap<String, String>) -> Result<(), String> {
    write_settings_with(root, id, keys, secret, values, PROTECTOR.get())
}

fn write_settings_with(
    root: &Path,
    id: &str,
    keys: &[String],
    secret: &[String],
    values: &std::collections::HashMap<String, String>,
    protector: Option<&Protector>,
) -> Result<(), String> {
    let path = settings_path(root, id);
    let mut map: Map<String, Value> = match std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for key in keys {
        match values.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            Some(v) => {
                let stored = match (protector, secret.contains(key)) {
                    (Some(p), true) => format!("{SEALED}{}", hex(&(p.protect)(v.as_bytes()).ok_or_else(|| format!("cannot encrypt {key:?} for this account; nothing was saved"))?)),
                    _ => v.to_string(),
                };
                map.insert(key.clone(), Value::String(stored));
            }
            None => {
                map.remove(key);
            }
        }
    }
    write_atomically(&path, &serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_default())
}

/// The declared `keys` whose entered value did not come back when the settings were read again
/// (an empty entry means "no value" and is not expected back). Used to avoid telling the user
/// that something was saved when it was not.
pub fn unsaved_keys(keys: &[String], entered: &std::collections::HashMap<String, String>, read_back: &std::collections::HashMap<String, String>) -> Vec<String> {
    keys.iter()
        .filter(|k| {
            let want = entered.get(*k).map(|v| v.trim()).unwrap_or("");
            match (want.is_empty(), read_back.get(*k)) {
                (true, None) => false,
                (true, Some(_)) => true,
                (false, Some(got)) => got != want,
                (false, None) => true,
            }
        })
        .cloned()
        .collect()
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

    fn xor_protector() -> Protector {
        Protector { protect: |b| Some(b.iter().map(|x| x ^ 0x5a).collect()), unprotect: |b| Some(b.iter().map(|x| x ^ 0x5a).collect()) }
    }

    #[test]
    fn a_setting_that_did_not_come_back_is_reported() {
        let keys = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let entered = HashMap::from([("a".to_string(), " 1 ".to_string()), ("b".to_string(), "2".to_string()), ("c".to_string(), "".to_string())]);
        let ok = HashMap::from([("a".to_string(), "1".to_string()), ("b".to_string(), "2".to_string())]);
        assert!(unsaved_keys(&keys, &entered, &ok).is_empty());
        let lost = HashMap::from([("a".to_string(), "1".to_string())]);
        assert_eq!(unsaved_keys(&keys, &entered, &lost), vec!["b"]);
        let stale = HashMap::from([("a".to_string(), "1".to_string()), ("b".to_string(), "2".to_string()), ("c".to_string(), "old".to_string())]);
        assert_eq!(unsaved_keys(&keys, &entered, &stale), vec!["c"], "an emptied value must be gone");
    }

    #[test]
    fn secrets_are_sealed_on_disk_and_open_again_on_reading() {
        let root = temp("seal");
        let p = xor_protector();
        let keys = vec!["api_key".to_string(), "model".to_string()];
        let values = HashMap::from([("api_key".to_string(), "sk-secret".to_string()), ("model".to_string(), "gpt".to_string())]);
        write_settings_with(&root, "x", &keys, &["api_key".to_string()], &values, Some(&p)).unwrap();
        let on_disk = std::fs::read_to_string(settings_path(&root, "x")).unwrap();
        assert!(!on_disk.contains("sk-secret") && on_disk.contains("dpapi:"), "{on_disk}");
        assert!(on_disk.contains("\"gpt\""), "other settings stay readable: {on_disk}");
        let back = read_settings_with(&root, "x", Some(&p));
        assert_eq!((back["api_key"].as_str(), back["model"].as_str()), ("sk-secret", "gpt"));
        // an old file with the key in the clear is still read
        std::fs::write(settings_path(&root, "x"), r#"{"api_key":"old-plain"}"#).unwrap();
        assert_eq!(read_settings_with(&root, "x", Some(&p))["api_key"], "old-plain");
        // a sealed value that cannot be opened (no protector, or the wrong account) counts as not entered
        write_settings_with(&root, "x", &keys, &["api_key".to_string()], &values, Some(&p)).unwrap();
        assert!(!read_settings_with(&root, "x", None).contains_key("api_key"));
        let other = Protector { protect: |b| Some(b.to_vec()), unprotect: |_| None };
        assert!(!read_settings_with(&root, "x", Some(&other)).contains_key("api_key"));
        // sealing that fails writes nothing
        let broken = Protector { protect: |_| None, unprotect: |_| None };
        let before = std::fs::read_to_string(settings_path(&root, "x")).unwrap();
        assert!(write_settings_with(&root, "x", &keys, &["api_key".to_string()], &values, Some(&broken)).is_err());
        assert_eq!(std::fs::read_to_string(settings_path(&root, "x")).unwrap(), before);
        let _ = std::fs::remove_dir_all(&root);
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
    fn a_new_install_starts_off_even_when_official_and_an_update_keeps_the_choice() {
        let m = manifest(r#""a.com""#);
        for trust in [Trust::Official, Trust::Community] {
            let mut s = State::default();
            s.on_install(&m, trust, false);
            assert_eq!(s.activation(&m, trust), Activation::Off, "{trust:?} starts off");
            s.enable(&m, trust);
            assert_eq!(s.activation(&m, trust), Activation::Active);
            // installing the new version over the old one does not switch it off again
            s.on_install(&m, trust, true);
            assert_eq!(s.activation(&m, trust), Activation::Active, "{trust:?} update keeps it on");
        }
        // a plugin removed and installed again is new again
        let mut s = State::default();
        s.enable(&m, Trust::Official);
        s.on_install(&m, Trust::Official, false);
        assert_eq!(s.activation(&m, Trust::Official), Activation::Off);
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
        write_settings(&root, "p1", &keys, &[], &HashMap::from([("api_key".to_string(), " secret ".to_string()), ("plan".to_string(), "pro".to_string())])).unwrap();
        // a key the manifest does not declare (written by hand) is kept
        let path = root.join("data").join("p1.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v["extra"] = json!("keep me");
        std::fs::write(&path, v.to_string()).unwrap();
        // clearing a field removes the key
        write_settings(&root, "p1", &keys, &[], &HashMap::from([("api_key".to_string(), "".to_string()), ("plan".to_string(), "free".to_string())])).unwrap();
        let read = read_settings(&root, "p1");
        assert_eq!(read.get("plan").map(String::as_str), Some("free"));
        assert!(!read.contains_key("api_key"));
        assert_eq!(read.get("extra").map(String::as_str), Some("keep me"));
        assert!(read_settings(&root, "nobody").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
