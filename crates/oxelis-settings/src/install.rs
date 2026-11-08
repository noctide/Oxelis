//! Installing, listing, switching off and removing extension folders under `<config>/plugins`
//! (docs/design.md, "Extension manager"). Unpacking is done by the caller (Windows' own `tar.exe`);
//! `adopt` takes the unpacked files and puts them in place. Nothing here runs plugin code.

use oxelis_ipc::config::DISABLED_MARK;
use std::path::{Path, PathBuf};

/// A folder with one of these files is an extension.
const MARKS: [&str; 3] = ["plugin.txt", "page.txt", "theme.txt"];
const MAX_LISTED: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub folder: String,
    pub title: String,
    pub enabled: bool,
    /// Installed by the plugin manager: switched and removed through it, not by files.
    pub managed: bool,
    /// Not official: a community or development plugin of the manager.
    pub community: bool,
    /// `v1.0 · author`, and a sentence about it, from the manager's mirror.
    pub meta: String,
    pub about: String,
}

fn is_extension(dir: &Path) -> bool {
    MARKS.iter().any(|m| dir.join(m).is_file())
}

/// A folder name that stays inside the plugins folder.
pub fn folder_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.starts_with('.') && !name.contains(['/', '\\', ':'])
}

/// The name for a folder made from an archive's file name.
fn safe_name(stem: &str) -> String {
    let s: String = stem.chars().map(|c| if c.is_alphanumeric() || "-_. ".contains(c) { c } else { '-' }).collect();
    s.trim_matches(|c| c == '.' || c == ' ').to_string()
}

/// What the user sees: the `name` of plugin.txt, else the title of page.txt, else the folder name.
fn title_of(dir: &Path, folder: &str) -> String {
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    for l in read("plugin.txt").lines() {
        if let Some((k, v)) = l.split_once('=') {
            if k.trim() == "name" && !v.trim().is_empty() {
                return v.trim().to_string();
            }
        }
    }
    for l in read("page.txt").lines() {
        if let Some(t) = l.trim().trim_start_matches('\u{feff}').strip_prefix("page") {
            if let Some(t) = t.trim_start().strip_prefix('|') {
                if !t.trim().is_empty() {
                    return t.trim().to_string();
                }
            }
        }
    }
    folder.to_string()
}

/// The extensions under `root`, in folder order.
pub fn list(root: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = read.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.into_iter()
        .filter_map(|d| {
            let folder = d.file_name()?.to_string_lossy().into_owned();
            (folder_ok(&folder) && is_extension(&d)).then(|| Entry { title: title_of(&d, &folder), enabled: oxelis_ipc::config::plugin_enabled(&d), managed: false, community: false, meta: String::new(), about: String::new(), folder })
        })
        .chain(managed(root))
        .take(MAX_LISTED)
        .collect()
}

fn meta(version: &str, author: &str) -> String {
    match (version.is_empty(), author.is_empty()) {
        (_, true) => format!("v{version}"),
        _ => format!("v{version} · {author}"),
    }
}

/// The plugins of the manager, from its `installed.txt` mirror: `id<TAB>tier<TAB>version<TAB>state<TAB>name`.
fn managed(root: &Path) -> Vec<Entry> {
    let text = std::fs::read_to_string(root.join("installed.txt")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() >= 5 && folder_ok(f[0])).then(|| Entry { folder: f[0].into(), title: f[4].into(), enabled: f[3] == "on", managed: true, community: f[1] != "official", meta: meta(f[2], f.get(5).unwrap_or(&"")), about: f.get(6).unwrap_or(&"").to_string() })
        })
        .collect()
}

pub fn set_enabled(root: &Path, folder: &str, on: bool) -> std::io::Result<()> {
    if !folder_ok(folder) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mark = root.join(folder).join(DISABLED_MARK);
    if on {
        match std::fs::remove_file(mark) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        std::fs::write(mark, "")
    }
}

pub fn remove(root: &Path, folder: &str) -> std::io::Result<()> {
    if !folder_ok(folder) || !is_extension(&root.join(folder)) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    std::fs::remove_dir_all(root.join(folder))
}

/// A link could lead out of the folder, so an unpacked extension may not contain one.
fn has_link(dir: &Path) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else { return false };
    read.flatten().any(|e| match e.file_type() {
        Ok(t) if t.is_symlink() => true,
        Ok(t) if t.is_dir() => has_link(&e.path()),
        Ok(_) => false,
        Err(_) => true,
    })
}

/// Puts the extension unpacked in `unpacked` into `root` and returns its folder name. The files may
/// be at the top or in one folder (then that folder's name is used, else `fallback`). An extension of
/// the same name is replaced; the user's `settings.txt` and the on/off state are kept. A new
/// extension starts switched off: the user turns it on after looking at it.
pub fn adopt(unpacked: &Path, root: &Path, fallback: &str) -> Result<String, String> {
    if has_link(unpacked) {
        return Err("the package contains links".into());
    }
    let (source, name) = if is_extension(unpacked) {
        (unpacked.to_path_buf(), safe_name(fallback))
    } else {
        let dirs: Vec<PathBuf> = std::fs::read_dir(unpacked).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        match dirs.as_slice() {
            [d] if is_extension(d) => (d.clone(), safe_name(&d.file_name().unwrap_or_default().to_string_lossy())),
            _ => return Err("no plugin.txt, page.txt or theme.txt in the package".into()),
        }
    };
    if !folder_ok(&name) {
        return Err("the extension has no usable name".into());
    }
    let dest = root.join(&name);
    let mark = source.join(DISABLED_MARK);
    if dest.exists() {
        let _ = std::fs::copy(dest.join("settings.txt"), source.join("settings.txt"));
        let _ = std::fs::remove_file(&mark);
        if dest.join(DISABLED_MARK).exists() {
            let _ = std::fs::write(&mark, "");
        }
        std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
    } else {
        let _ = std::fs::write(&mark, "");
    }
    std::fs::rename(&source, &dest).map_err(|e| e.to_string())?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxelis-install-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_stay_inside_the_plugins_folder() {
        assert!(folder_ok("ppocr"));
        for bad in ["", "..", ".hidden", "a/b", "a\\b", "c:x"] {
            assert!(!folder_ok(bad), "{bad}");
        }
        assert_eq!(safe_name("my plugin v1.2"), "my plugin v1.2");
        assert_eq!(safe_name("..\\evil/x"), "-evil-x");
        assert_eq!(safe_name(" . "), "");
    }

    #[test]
    fn an_extension_is_taken_from_the_top_or_from_one_folder() {
        let root = temp("root");
        let top = temp("top");
        std::fs::write(top.join("plugin.txt"), "name = T\ncommand = t.exe").unwrap();
        assert_eq!(adopt(&top, &root, "from-file").unwrap(), "from-file");
        let nested = temp("nested");
        std::fs::create_dir_all(nested.join("inner")).unwrap();
        std::fs::write(nested.join("inner").join("page.txt"), "page | Inner").unwrap();
        assert_eq!(adopt(&nested, &root, "ignored").unwrap(), "inner");
        let empty = temp("empty");
        std::fs::write(empty.join("readme.txt"), "x").unwrap();
        assert!(adopt(&empty, &root, "x").unwrap_err().contains("no plugin.txt"));
        let names: Vec<String> = list(&root).into_iter().map(|e| e.title).collect();
        assert_eq!(names, ["T", "Inner"]);
        assert!(list(&root).iter().all(|e| !e.enabled), "a new extension starts switched off");
        for d in [root, top, nested, empty] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_new_version_replaces_the_old_and_keeps_the_settings() {
        let root = temp("upd-root");
        std::fs::create_dir_all(root.join("p")).unwrap();
        std::fs::write(root.join("p").join("plugin.txt"), "name = Old\ncommand = a").unwrap();
        std::fs::write(root.join("p").join("old-only.txt"), "x").unwrap();
        std::fs::write(root.join("p").join("settings.txt"), "k = v").unwrap();
        let new = temp("upd-new");
        std::fs::write(new.join("plugin.txt"), "name = New\ncommand = a").unwrap();
        adopt(&new, &root, "p").unwrap();
        assert_eq!(list(&root)[0].title, "New");
        assert!(list(&root)[0].enabled, "an update keeps the state: it was on");
        set_enabled(&root, "p", false).unwrap();
        let again = temp("upd-again");
        std::fs::write(again.join("plugin.txt"), "name = Newer
command = a").unwrap();
        adopt(&again, &root, "p").unwrap();
        assert!(!list(&root)[0].enabled, "an update keeps the state: it was off");
        let _ = std::fs::remove_dir_all(again);
        assert!(!root.join("p").join("old-only.txt").exists());
        assert_eq!(std::fs::read_to_string(root.join("p").join("settings.txt")).unwrap(), "k = v");
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(new);
    }

    #[test]
    fn lists_the_managers_mirror() {
        let root = temp("mirror");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("installed.txt"), "text-tools	official	1.0	on	Text tools
../bad	official	1	on	x
short
").unwrap();
        let l = list(&root);
        assert_eq!(l, [Entry { folder: "text-tools".into(), title: "Text tools".into(), enabled: true, managed: true, community: false, meta: "v1.0".into(), about: String::new() }]);
    }

    #[test]
    fn switching_off_and_removing() {
        let root = temp("sw");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a").join("theme.txt"), "radius = 4").unwrap();
        std::fs::create_dir_all(root.join("notes")).unwrap(); // not an extension
        assert_eq!(list(&root), [Entry { folder: "a".into(), title: "a".into(), enabled: true, managed: false, community: false, meta: String::new(), about: String::new() }]);
        set_enabled(&root, "a", false).unwrap();
        assert!(!list(&root)[0].enabled);
        assert!(!oxelis_ipc::config::plugin_enabled(&root.join("a")));
        set_enabled(&root, "a", true).unwrap();
        set_enabled(&root, "a", true).unwrap(); // already on
        assert!(list(&root)[0].enabled);
        assert!(set_enabled(&root, "..", false).is_err());
        assert!(remove(&root, "notes").is_err(), "only extensions are removed");
        remove(&root, "a").unwrap();
        assert!(list(&root).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
