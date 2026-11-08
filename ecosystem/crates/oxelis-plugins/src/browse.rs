//! What the plugin manager window does, minus the window: which catalog entries match a search,
//! what is installed, which installed plugins have a newer version in the catalog, and the install
//! step (archive in, plugin on disk and switched off). Tested here; `oxelis-plugins.exe` only draws it.

use crate::catalog::{self, Entry};
use crate::manifest::{Manifest, Trust};
use crate::state::{Activation, State};
use std::path::{Path, PathBuf};

/// What a verified archive holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// `manifest.json`: a plugin of the plugin host, installed by this manager.
    Host,
    /// `plugin.txt`, `page.txt` or `theme.txt`: a package of the core app, handed to `oxelis-settings.exe --install`.
    Core,
}

/// Looks at the file names of a zip (at the top, or one folder down) without unpacking anything.
pub fn package_format(bytes: &[u8]) -> Result<Format, String> {
    let zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a zip archive: {e}"))?;
    let (mut host, mut core) = (false, false);
    for name in zip.file_names() {
        let parts: Vec<&str> = name.split('/').filter(|p| !p.is_empty()).collect();
        let leaf = match parts.as_slice() {
            [f] | [_, f] => *f,
            _ => continue,
        };
        host |= leaf == "manifest.json" && parts.len() == 1;
        core |= matches!(leaf, "plugin.txt" | "page.txt" | "theme.txt");
    }
    match (host, core) {
        (true, _) => Ok(Format::Host),
        (false, true) => Ok(Format::Core),
        _ => Err("the package holds no manifest.json, plugin.txt, page.txt or theme.txt".into()),
    }
}

/// Does `entry` match what was typed in the search box? Every word must appear in the name, id,
/// description, author or kinds (case does not matter). An empty search matches everything.
pub fn matches(entry: &Entry, query: &str) -> bool {
    let hay = format!("{} {} {} {} {}", entry.name, entry.id, entry.description, entry.author, entry.kinds.join(" ")).to_lowercase();
    query.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

/// `1.4 MB`, `812 KB`, `0 B`.
pub fn human_size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// One installed plugin as the Installed tab shows it.
#[derive(Clone, Debug)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    pub trust: Trust,
    pub activation: Activation,
    pub dir: PathBuf,
    pub manifest: Result<Manifest, String>,
}

pub fn installed(root: &Path) -> Vec<Installed> {
    let state = State::load(root);
    catalog_scan(root)
        .into_iter()
        .map(|f| {
            let folder = f.dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            match &f.manifest {
                Ok(m) => Installed { id: m.id.clone(), name: m.name.clone(), version: m.version.clone(), trust: f.trust, activation: state.activation(m, f.trust), dir: f.dir.clone(), manifest: f.manifest },
                Err(_) => Installed { id: folder.clone(), name: folder, version: String::new(), trust: f.trust, activation: Activation::Off, dir: f.dir.clone(), manifest: f.manifest },
            }
        })
        .collect()
}

fn catalog_scan(root: &Path) -> Vec<crate::store::Found> {
    crate::store::scan(root)
}

/// A newer version in the catalog for an installed plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub id: String,
    pub from: String,
    pub to: String,
}

/// Installed `(id, version)` pairs against the catalog: the entries with a higher version. A plugin
/// that is not in the catalog (a dev plugin, a hand-copied one) is never touched.
pub fn updates(installed: &[(String, String)], entries: &[Entry]) -> Vec<Update> {
    installed
        .iter()
        .filter_map(|(id, version)| {
            let e = entries.iter().find(|e| &e.id == id)?;
            catalog::is_newer(version, &e.version).then(|| Update { id: id.clone(), from: version.clone(), to: e.version.clone() })
        })
        .collect()
}

pub fn is_installed(root: &Path, id: &str) -> bool {
    ["official", "community", "dev"].iter().any(|t| root.join(t).join(id).join("manifest.json").is_file())
}

/// Puts a verified host-format archive on disk and records that it is switched off if it is new.
pub fn install_host_plugin(root: &Path, entry: &Entry, bytes: &[u8]) -> Result<PathBuf, String> {
    let was_installed = is_installed(root, &entry.id);
    let dir = catalog::install(root, entry, bytes)?;
    let text = std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| e.to_string())?;
    let manifest = Manifest::parse(&text)?;
    let trust = if entry.tier == catalog::Tier::Official { Trust::Official } else { Trust::Community };
    let mut state = State::load(root);
    state.on_install(&manifest, trust, was_installed);
    state.save(root)?;
    sync(root);
    Ok(dir)
}

/// Removes an installed plugin: its folder, its settings and its entry in the state file.
pub fn remove(root: &Path, item: &Installed) -> Result<(), String> {
    std::fs::remove_dir_all(&item.dir).map_err(|e| format!("{}: {e}", item.dir.display()))?;
    let _ = std::fs::remove_file(root.join("data").join(format!("{}.json", item.id)));
    // nothing may linger: a confirmation or a switch-off for a plugin that is gone would apply to a later install
    let mut state = State::load(root);
    state.forget(&item.id);
    state.save(root)?;
    sync(root);
    Ok(())
}

/// One line per installed plugin for programs that must not parse JSON (`<root>/installed.txt`):
/// `id<TAB>tier<TAB>version<TAB>state<TAB>name<TAB>author<TAB>description`, state = on | off | confirm.
/// Columns are only ever appended; description is the first sentence, at most ~120 characters.
pub fn mirror_text(root: &Path) -> String {
    let mut out = String::new();
    for it in installed(root) {
        let Ok(m) = &it.manifest else { continue };
        let tier = match it.trust {
            Trust::Official => "official",
            Trust::Community => "community",
            Trust::Dev => "dev",
        };
        let state = match it.activation {
            Activation::Active => "on",
            Activation::Off => "off",
            Activation::PermissionsChanged => "confirm",
        };
        let flat = |t: &str| -> String { t.chars().map(|c| if matches!(c, '\t' | '\r' | '\n') { ' ' } else { c }).collect() };
        out.push_str(&format!("{}\t{tier}\t{}\t{state}\t{}\t{}\t{}\n", m.id, m.version, flat(&m.name), flat(&m.author), blurb(&m.description)));
    }
    out
}

/// The first sentence of a description (cut at 120 characters), on one line.
fn blurb(text: &str) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = one.len();
    let b = one.as_bytes();
    for (i, c) in one.char_indices() {
        let stop = matches!(c, '。' | '！' | '？') || (matches!(c, '.' | '!' | '?') && b.get(i + 1).map_or(true, |&n| n == b' '));
        if stop {
            end = i + c.len_utf8();
            break;
        }
    }
    let first = &one[..end];
    if first.chars().count() > 120 { format!("{}…", first.chars().take(119).collect::<String>()) } else { first.to_string() }
}

/// After anything that changes what is installed or on: the `installed.txt` mirror, then the plugins
/// are applied (`runtime.txt`). Failures are not the caller's concern; `--sync` reports the mirror's.
pub fn sync(root: &Path) {
    let _ = write_mirror(root);
    let _ = crate::apply::apply(root);
}

/// Rewrites `<root>/installed.txt` (atomically). Call after anything that changes what is installed or on.
pub fn write_mirror(root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let path = root.join("installed.txt");
    let tmp = root.join("installed.txt.tmp");
    std::fs::write(&tmp, mirror_text(root)).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Why `set_enabled` did not do it.
#[derive(Debug, PartialEq, Eq)]
pub enum SetError {
    /// A community or development plugin is switched on only by the user, in the window, after seeing its permissions.
    NeedsConfirmation,
    Failed(String),
}

/// Switches an installed plugin on or off without a window. Switching off is always allowed; switching a
/// community or dev plugin on is refused unless it is already confirmed.
pub fn set_enabled(root: &Path, id: &str, on: bool) -> Result<(), SetError> {
    let it = installed(root).into_iter().find(|i| i.id == id).ok_or_else(|| SetError::Failed(format!("no installed plugin \"{id}\"")))?;
    let m = it.manifest.as_ref().map_err(|e| SetError::Failed(e.clone()))?;
    let mut state = State::load(root);
    if on {
        if it.trust != Trust::Official {
            return if it.activation == Activation::Active { Ok(()) } else { Err(SetError::NeedsConfirmation) };
        }
        state.enable(m, it.trust);
    } else {
        state.disable(m, it.trust);
    }
    state.save(root).map_err(SetError::Failed)?;
    sync(root);
    Ok(())
}

/// Removes an installed plugin by id (folder, settings, state entry).
pub fn remove_id(root: &Path, id: &str) -> Result<(), String> {
    let it = installed(root).into_iter().find(|i| i.id == id || i.dir.file_name().is_some_and(|n| n == id)).ok_or_else(|| format!("no installed plugin \"{id}\""))?;
    remove(root, &it)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_set_and_remove() {
        let root = std::env::temp_dir().join(format!("oxelis-mirror-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (tier, id, tab) in [("official", "off-a", "A\\tB"), ("community", "com-b", "C")] {
            let d = root.join(tier).join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("manifest.json"), format!(r#"{{"id":"{id}","name":"{tab}","version":"1.0.0","author":"x","description":"d","main":"main.js","provides":["theme"]}}"#)).unwrap();
        }
        write_mirror(&root).unwrap();
        let t = std::fs::read_to_string(root.join("installed.txt")).unwrap();
        assert!(t.contains("off-a\tofficial\t1.0.0\ton\tA B\tx\td\n"), "{t}");
        assert!(t.contains("com-b\tcommunity\t1.0.0\toff\tC\tx\td\n"), "{t}");
        assert_eq!(blurb("One. Two."), "One.");
        assert_eq!(blurb("a.b c"), "a.b c");
        assert_eq!(blurb(&"x".repeat(300)).chars().count(), 120);
        assert_eq!(set_enabled(&root, "com-b", true), Err(SetError::NeedsConfirmation));
        set_enabled(&root, "off-a", false).unwrap();
        assert!(std::fs::read_to_string(root.join("installed.txt")).unwrap().contains("off-a\tofficial\t1.0.0\toff"));
        set_enabled(&root, "off-a", true).unwrap();
        set_enabled(&root, "com-b", false).unwrap();
        remove_id(&root, "com-b").unwrap();
        assert!(!root.join("community").join("com-b").exists());
        assert!(!std::fs::read_to_string(root.join("installed.txt")).unwrap().contains("com-b"));
        assert!(remove_id(&root, "nope").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    use crate::catalog::{hex, Tier};
    use sha2::{Digest, Sha256};
    use std::io::Write;

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut w = zip::ZipWriter::new(&mut buf);
        for (n, c) in files {
            w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(c.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        buf.into_inner()
    }

    fn entry(id: &str, version: &str, tier: Tier, bytes: &[u8]) -> Entry {
        Entry {
            id: id.into(), name: format!("Name of {id}"), version: version.into(), author: "Ann".into(), description: "Translates things".into(), tier,
            kinds: vec!["translate".into()], net: vec![], credits: vec![], url: "https://github.com/x/y.zip".into(), sha256: hex(&Sha256::digest(bytes)), size: bytes.len(),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxelis-browse-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn pack(id: &str, version: &str) -> Vec<u8> {
        zip_of(&[("manifest.json", &format!(r#"{{"id":"{id}","version":"{version}"}}"#)), ("main.js", "module.exports = {};")])
    }

    #[test]
    fn everything_the_manager_installs_starts_off_and_an_update_keeps_the_choice() {
        let root = temp("install");
        for (id, tier) in [("off-one", Tier::Official), ("com-one", Tier::Community)] {
            let trust = if tier == Tier::Official { Trust::Official } else { Trust::Community };
            let v1 = pack(id, "1.0.0");
            install_host_plugin(&root, &entry(id, "1.0.0", tier, &v1), &v1).unwrap();
            let item = installed(&root).into_iter().find(|i| i.id == id).unwrap();
            assert_eq!((item.trust, item.activation.clone()), (trust, Activation::Off), "{id} starts off");
            // the user turns it on; the update to 1.1.0 must not turn it off
            let m = item.manifest.clone().unwrap();
            let mut s = State::load(&root);
            s.enable(&m, trust);
            s.save(&root).unwrap();
            let v2 = pack(id, "1.1.0");
            install_host_plugin(&root, &entry(id, "1.1.0", tier, &v2), &v2).unwrap();
            let item = installed(&root).into_iter().find(|i| i.id == id).unwrap();
            assert_eq!((item.version.as_str(), item.activation), ("1.1.0", Activation::Active), "{id} update keeps it on");
        }
        // removed, then installed again: new again, so off
        let item = installed(&root).into_iter().find(|i| i.id == "off-one").unwrap();
        remove(&root, &item).unwrap();
        assert!(!is_installed(&root, "off-one"));
        let v1 = pack("off-one", "1.0.0");
        install_host_plugin(&root, &entry("off-one", "1.0.0", Tier::Official, &v1), &v1).unwrap();
        assert_eq!(installed(&root).into_iter().find(|i| i.id == "off-one").unwrap().activation, Activation::Off);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn updates_are_found_by_version_and_only_for_catalog_plugins() {
        let b = pack("a", "1.0.0");
        let entries = vec![entry("a", "1.10.0", Tier::Official, &b), entry("b", "2.0.0", Tier::Community, &b), entry("c", "1.0.0", Tier::Community, &b)];
        let have = vec![("a".to_string(), "1.9.0".to_string()), ("b".to_string(), "2.0.0".to_string()), ("c".to_string(), "1.1.0".to_string()), ("dev-only".to_string(), "0.0.1".to_string())];
        assert_eq!(updates(&have, &entries), vec![Update { id: "a".into(), from: "1.9.0".into(), to: "1.10.0".into() }]);
    }

    #[test]
    fn package_formats_and_search_and_sizes() {
        assert_eq!(package_format(&pack("a", "1.0.0")), Ok(Format::Host));
        assert_eq!(package_format(&zip_of(&[("plugin.txt", "name = x")])), Ok(Format::Core));
        assert_eq!(package_format(&zip_of(&[("mytheme/theme.txt", "x")])), Ok(Format::Core));
        assert!(package_format(&zip_of(&[("readme.txt", "x")])).is_err());
        assert!(package_format(b"nope").is_err());
        let e = entry("deepl-x", "1.0.0", Tier::Official, b"x");
        assert!(matches(&e, "") && matches(&e, "TRANSLATE ann") && matches(&e, "deepl"));
        assert!(!matches(&e, "ocr"));
        assert_eq!((human_size(0), human_size(2048), human_size(1_572_864)), ("0 B".to_string(), "2 KB".to_string(), "1.5 MB".to_string()));
    }
}
