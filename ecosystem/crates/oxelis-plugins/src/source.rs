//! Installing a plugin from somewhere other than the signed catalog: a GitHub repository, a zip
//! address, a folder or zip file on this computer, or an entry of a custom registry. Nothing in
//! here touches the network; the manager downloads and passes the bytes in. None of these sources
//! is verified: a package is checked for safety (paths, links, size, manifest), shown to the user
//! with its permissions, and installed switched off into `community/`, with a note of where it came from.

use crate::catalog::{safe_name, MAX_ARCHIVE};
use crate::manifest::Manifest;
use crate::state::State;
use crate::manifest::Trust;
use std::path::{Path, PathBuf};

/// Unverified packages are held to a smaller size than catalog ones.
pub const MAX_PACKAGE: usize = 64 * 1024 * 1024;
const MAX_FILES: usize = 2000;
/// The note beside an installed plugin that says where it came from.
pub const ORIGIN_FILE: &str = ".oxelis-source";

/// What the user typed in the "Add plugin" box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A plugin id of the catalog in use.
    Catalog(String),
    GitHub { owner: String, repo: String, branch: Option<String>, subdir: Option<String> },
    /// A direct https address of a zip.
    Url(String),
    /// A folder, or a `.zip` / `.oxplugin` file.
    Local(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bad {
    Empty,
    /// An address that is not https, not GitHub and not a zip.
    Unsupported,
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn id_like(s: &str) -> bool {
    s.len() >= 2 && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'_'))
}

/// Reads `owner/repo`, `github.com/owner/repo`, `https://github.com/owner/repo[.git][/tree/<branch>[/<subdir>]]`.
pub fn parse_github(text: &str) -> Option<Source> {
    let t = text.trim();
    let rest = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let rest = rest.strip_prefix("github.com/").unwrap_or(rest);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest).trim_end_matches('/');
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?.trim_end_matches(".git");
    if !name_ok(owner) || !name_ok(repo) {
        return None;
    }
    let (mut branch, mut subdir) = (None, None);
    match parts.next() {
        None => {}
        Some("tree") => {
            let b = parts.next()?;
            if !name_ok(b) {
                return None;
            }
            branch = Some(b.to_string());
            let sub: Vec<&str> = parts.collect();
            if !sub.is_empty() {
                if sub.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
                    return None;
                }
                subdir = Some(sub.join("/"));
            }
        }
        Some(_) => return None,
    }
    Some(Source::GitHub { owner: owner.to_string(), repo: repo.to_string(), branch, subdir })
}

/// Decides what kind of source `input` is. An existing local path wins; then web addresses; then
/// `owner/repo`; then a plain id.
pub fn parse_input(input: &str) -> Result<Source, Bad> {
    let t = input.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    if t.is_empty() {
        return Err(Bad::Empty);
    }
    if Path::new(t).exists() {
        return Ok(Source::Local(PathBuf::from(t)));
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        if let Some(g) = parse_github_host(t) {
            return Ok(g);
        }
        let path = lower.split(['?', '#']).next().unwrap_or("");
        if lower.starts_with("https://") && (path.ends_with(".zip") || path.ends_with(".oxplugin")) {
            return Ok(Source::Url(t.to_string()));
        }
        return Err(Bad::Unsupported);
    }
    if lower.starts_with("github.com/") || lower.starts_with("www.github.com/") {
        return parse_github(t).ok_or(Bad::Unsupported);
    }
    let looks_path = t.contains('\\') || t.as_bytes().get(1) == Some(&b':') || t.starts_with('.') || t.starts_with('/') || t.starts_with('~');
    if looks_path {
        return Ok(Source::Local(PathBuf::from(t)));
    }
    if id_like(t) {
        return Ok(Source::Catalog(t.to_string()));
    }
    if t.matches('/').count() == 1 {
        if let Some(g) = parse_github(t) {
            return Ok(g);
        }
    }
    Err(Bad::Unsupported)
}

/// Web addresses of GitHub only (not other hosts that happen to end in `/owner/repo`).
fn parse_github_host(url: &str) -> Option<Source> {
    let host = crate::runtime::https_host(&url.replacen("http://", "https://", 1))?;
    matches!(host.as_str(), "github.com" | "www.github.com").then(|| parse_github(url)).flatten()
}

/// Download addresses to try, in order. A branch that is given is the only one tried.
pub fn download_urls(source: &Source) -> Vec<String> {
    match source {
        Source::GitHub { owner, repo, branch, .. } => match branch {
            Some(b) => vec![format!("https://codeload.github.com/{owner}/{repo}/zip/refs/heads/{b}")],
            None => ["main", "master"].iter().map(|b| format!("https://codeload.github.com/{owner}/{repo}/zip/refs/heads/{b}")).collect(),
        },
        Source::Url(u) => vec![u.clone()],
        _ => vec![],
    }
}

/// Is `url` somewhere this manager may download a package from for `source`?
/// GitHub sources: GitHub's hosts only. Direct addresses and custom registries: any https.
pub fn download_allowed(source: &Source, url: &str) -> bool {
    let Some(host) = crate::runtime::https_host(url) else { return false };
    match source {
        Source::GitHub { .. } => matches!(host.as_str(), "github.com" | "codeload.github.com" | "raw.githubusercontent.com" | "objects.githubusercontent.com"),
        _ => true,
    }
}

/// How a source is written in the note beside the plugin: `github owner/repo@branch/subdir`.
pub fn origin_of(source: &Source) -> String {
    match source {
        Source::GitHub { owner, repo, branch, subdir } => {
            let mut s = format!("github {owner}/{repo}");
            if let Some(b) = branch {
                s.push('@');
                s.push_str(b);
            }
            if let Some(d) = subdir {
                s.push('/');
                s.push_str(d);
            }
            s
        }
        Source::Url(u) => format!("url {u}"),
        Source::Local(p) => format!("local {}", p.display()),
        Source::Catalog(id) => format!("registry {id}"),
    }
}

/// The note written when installing, or `None` for the signed catalog.
pub fn read_origin(dir: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(dir.join(ORIGIN_FILE)).ok()?;
    let line = text.lines().next()?.trim();
    let (kind, value) = line.split_once(' ')?;
    Some((kind.to_string(), value.trim().to_string()))
}

/// What went wrong turning bytes or a folder into a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NotFound,
    NoManifest,
    Network(String),
    TooLarge,
    /// Unsafe or damaged content (the reason is for the log, not for people).
    Invalid(String),
}

/// A plugin read and checked but not yet on disk.
#[derive(Clone, Debug)]
pub struct Package {
    pub manifest: Manifest,
    /// Paths relative to the plugin folder, with `/`.
    pub files: Vec<(String, Vec<u8>)>,
}

impl Package {
    fn build(files: Vec<(String, Vec<u8>)>) -> Result<Package, Problem> {
        let m = files.iter().find(|(n, _)| n == "manifest.json").ok_or(Problem::NoManifest)?;
        let text = String::from_utf8(m.1.clone()).map_err(|_| Problem::Invalid("manifest.json is not text".into()))?;
        let manifest = Manifest::parse(&text).map_err(Problem::Invalid)?;
        Ok(Package { manifest, files })
    }

    /// Reads a zip. The plugin is the folder holding `manifest.json`: at the top, one folder down
    /// (the way GitHub packs a repository) or under `subdir`.
    pub fn from_zip(bytes: &[u8], subdir: Option<&str>) -> Result<Package, Problem> {
        use std::io::Read;
        if bytes.len() > MAX_PACKAGE {
            return Err(Problem::TooLarge);
        }
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| Problem::Invalid(format!("not a zip archive: {e}")))?;
        if zip.len() > MAX_FILES {
            return Err(Problem::TooLarge);
        }
        let mut names = Vec::new();
        for i in 0..zip.len() {
            let f = zip.by_index(i).map_err(|e| Problem::Invalid(e.to_string()))?;
            let raw = f.name().to_string();
            let rel = safe_name(&raw).ok_or_else(|| Problem::Invalid(format!("unsafe path in archive: {raw:?}")))?;
            if f.is_symlink() {
                return Err(Problem::Invalid(format!("{raw:?} is a link")));
            }
            names.push((i, rel.to_string_lossy().replace('\\', "/"), f.is_dir()));
        }
        let sub = subdir.map(|s| s.trim_matches('/')).filter(|s| !s.is_empty());
        if let Some(s) = sub {
            if safe_name(s).is_none() {
                return Err(Problem::Invalid("unsafe subfolder".into()));
            }
        }
        // the folder (prefix) that holds manifest.json
        let tail = match sub {
            Some(s) => format!("{s}/manifest.json"),
            None => "manifest.json".to_string(),
        };
        let prefix = names
            .iter()
            .filter(|(_, n, d)| !d && (*n == tail || (n.ends_with(&format!("/{tail}")) && n.matches('/').count() == tail.matches('/').count() + 1)))
            .map(|(_, n, _)| n[..n.len() - "manifest.json".len()].to_string())
            .min_by_key(|p| p.len())
            .ok_or(Problem::NoManifest)?;
        let (mut files, mut total) = (Vec::new(), 0usize);
        for (i, name, is_dir) in names {
            let Some(rest) = name.strip_prefix(&prefix) else { continue };
            if is_dir || rest.is_empty() {
                continue;
            }
            let mut f = zip.by_index(i).map_err(|e| Problem::Invalid(e.to_string()))?;
            let mut data = Vec::new();
            f.by_ref().take((MAX_PACKAGE - total.min(MAX_PACKAGE)) as u64 + 1).read_to_end(&mut data).map_err(|e| Problem::Invalid(e.to_string()))?;
            total += data.len();
            if total > MAX_PACKAGE {
                return Err(Problem::TooLarge);
            }
            files.push((rest.to_string(), data));
        }
        Package::build(files)
    }

    /// Reads a folder: no links anywhere, nothing outside it, no `.git`.
    pub fn from_dir(dir: &Path) -> Result<Package, Problem> {
        fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>, total: &mut usize) -> Result<(), Problem> {
            let rd = std::fs::read_dir(dir).map_err(|e| Problem::Invalid(format!("{}: {e}", dir.display())))?;
            for e in rd {
                let e = e.map_err(|e| Problem::Invalid(e.to_string()))?;
                let path = e.path();
                let meta = std::fs::symlink_metadata(&path).map_err(|e| Problem::Invalid(e.to_string()))?;
                if meta.file_type().is_symlink() {
                    return Err(Problem::Invalid(format!("{} is a link", path.display())));
                }
                if meta.is_dir() {
                    if e.file_name() == ".git" {
                        continue;
                    }
                    walk(base, &path, out, total)?;
                } else {
                    *total += meta.len() as usize;
                    if *total > MAX_PACKAGE || out.len() >= MAX_FILES {
                        return Err(Problem::TooLarge);
                    }
                    let rel = path.strip_prefix(base).map_err(|_| Problem::Invalid("path outside the folder".into()))?;
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    if safe_name(&rel).is_none() {
                        return Err(Problem::Invalid(format!("unsafe path {rel:?}")));
                    }
                    out.push((rel, std::fs::read(&path).map_err(|e| Problem::Invalid(e.to_string()))?));
                }
            }
            Ok(())
        }
        if !dir.is_dir() {
            return Err(Problem::NotFound);
        }
        let (mut files, mut total) = (Vec::new(), 0);
        walk(dir, dir, &mut files, &mut total)?;
        Package::build(files)
    }

    /// A zip file (`.zip`, `.oxplugin`) or a folder on this computer.
    pub fn from_path(path: &Path) -> Result<Package, Problem> {
        if path.is_dir() {
            return Package::from_dir(path);
        }
        if !path.is_file() {
            return Err(Problem::NotFound);
        }
        let len = std::fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
        if len > MAX_PACKAGE {
            return Err(Problem::TooLarge);
        }
        Package::from_zip(&std::fs::read(path).map_err(|e| Problem::Invalid(e.to_string()))?, None)
    }
}

/// Puts a package into `<root>/community/<id>`, replacing an older copy, and records where it came
/// from. A new plugin starts switched off; an update keeps the on/off choice and the settings. A
/// plugin that is already installed as an official one is never replaced from an unverified source.
pub fn install_package(root: &Path, pkg: &Package, origin: &str) -> Result<PathBuf, String> {
    let id = &pkg.manifest.id;
    if ["official", "dev"].iter().any(|t| root.join(t).join(id).exists()) {
        return Err(format!("{id} is already installed as an official or development plugin"));
    }
    let community = root.join("community");
    let target = community.join(id);
    let was_installed = target.join("manifest.json").is_file();
    let scratch = root.join(format!(".installing-{id}"));
    let _ = std::fs::remove_dir_all(&scratch);
    let result = (|| -> Result<(), String> {
        for (name, data) in &pkg.files {
            let rel = safe_name(name).ok_or_else(|| format!("unsafe path {name:?}"))?;
            let out = scratch.join(rel);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&out, data).map_err(|e| format!("{}: {e}", out.display()))?;
        }
        std::fs::write(scratch.join(ORIGIN_FILE), format!("{origin}\n")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&community).map_err(|e| e.to_string())?;
        if target.is_dir() {
            std::fs::remove_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        std::fs::rename(&scratch, &target).map_err(|e| format!("{}: {e}", target.display()))
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    let mut state = State::load(root);
    state.on_install(&pkg.manifest, Trust::Community, was_installed);
    state.save(root)?;
    crate::browse::sync(root);
    Ok(target)
}

/// A custom registry address must be https.
pub fn valid_registry(url: &str) -> bool {
    let u = url.trim();
    u.len() < 1000 && !u.contains(char::is_whitespace) && crate::runtime::https_host(u).is_some()
}

/// The manager's own settings (not the core's): which catalog to browse.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManagerSettings {
    /// Empty: the official, signed catalog.
    pub registry: String,
    /// Browse the custom registry instead of the official one.
    pub use_custom: bool,
}

fn settings_path(root: &Path) -> PathBuf {
    root.join("manager.json")
}

impl ManagerSettings {
    pub fn load(root: &Path) -> ManagerSettings {
        let v: serde_json::Value = std::fs::read_to_string(settings_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let registry = v.get("registry").and_then(|x| x.as_str()).filter(|u| valid_registry(u)).unwrap_or("").to_string();
        let use_custom = v.get("use_custom").and_then(|x| x.as_bool()).unwrap_or(false) && !registry.is_empty();
        ManagerSettings { registry, use_custom }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        let v = serde_json::json!({ "registry": self.registry, "use_custom": self.use_custom });
        std::fs::write(settings_path(root), serde_json::to_string_pretty(&v).unwrap_or_default()).map_err(|e| e.to_string())
    }
}

/// Largest catalog index accepted (kept here so that both kinds of registry share it).
pub const MAX_INDEX: usize = 4 * 1024 * 1024;
const _: () = assert!(MAX_PACKAGE <= MAX_ARCHIVE);

#[cfg(test)]
mod tests {
    use super::*;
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

    const MANIFEST: &str = r#"{"id":"demo","version":"1.0.0","name":"Demo"}"#;

    fn gh(owner: &str, repo: &str, branch: Option<&str>, subdir: Option<&str>) -> Source {
        Source::GitHub { owner: owner.into(), repo: repo.into(), branch: branch.map(Into::into), subdir: subdir.map(Into::into) }
    }

    #[test]
    fn input_kinds_are_recognised() {
        assert_eq!(parse_input("  "), Err(Bad::Empty));
        assert_eq!(parse_input("text-tools"), Ok(Source::Catalog("text-tools".into())));
        assert_eq!(parse_input("noctide/oxelis-demo"), Ok(gh("noctide", "oxelis-demo", None, None)));
        assert_eq!(parse_input("https://github.com/noctide/demo"), Ok(gh("noctide", "demo", None, None)));
        assert_eq!(parse_input("https://github.com/noctide/demo.git"), Ok(gh("noctide", "demo", None, None)));
        assert_eq!(parse_input("github.com/noctide/demo/"), Ok(gh("noctide", "demo", None, None)));
        assert_eq!(parse_input("https://example.com/p/demo.zip"), Ok(Source::Url("https://example.com/p/demo.zip".into())));
        assert_eq!(parse_input("http://example.com/p/demo.zip"), Err(Bad::Unsupported));
        assert_eq!(parse_input("https://example.com/page"), Err(Bad::Unsupported));
        assert_eq!(parse_input(r"C:\plugins\demo"), Ok(Source::Local(PathBuf::from(r"C:\plugins\demo"))));
        assert_eq!(parse_input(r#""D:\x\demo.zip""#), Ok(Source::Local(PathBuf::from(r"D:\x\demo.zip"))));
        assert_eq!(parse_input("not a thing!"), Err(Bad::Unsupported));
        // an existing folder beats a catalog id of the same name
        let d = std::env::temp_dir().join(format!("oxsrc-{}-plain", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(parse_input(d.to_str().unwrap()), Ok(Source::Local(d.clone())));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn github_addresses_with_branch_and_subfolder() {
        assert_eq!(parse_github("https://github.com/vercel-labs/skills/tree/main"), Some(gh("vercel-labs", "skills", Some("main"), None)));
        assert_eq!(parse_github("https://github.com/a/b/tree/dev/plugins/x"), Some(gh("a", "b", Some("dev"), Some("plugins/x"))));
        assert_eq!(parse_github("https://github.com/a/b?tab=readme#top"), Some(gh("a", "b", None, None)));
        assert_eq!(parse_github("https://github.com/a/b/issues/3"), None);
        assert_eq!(parse_github("https://github.com/a/b/tree/main/../x"), None);
        assert_eq!(parse_github("https://github.com/a"), None);
        // another host is not GitHub
        assert_eq!(parse_input("https://evil.example/a/b"), Err(Bad::Unsupported));
        assert_eq!(parse_input("https://evil.example/github.com/a/b"), Err(Bad::Unsupported));
    }

    #[test]
    fn download_addresses_and_hosts() {
        let s = gh("a", "b", None, None);
        assert_eq!(download_urls(&s), vec!["https://codeload.github.com/a/b/zip/refs/heads/main", "https://codeload.github.com/a/b/zip/refs/heads/master"]);
        assert_eq!(download_urls(&gh("a", "b", Some("dev"), None)), vec!["https://codeload.github.com/a/b/zip/refs/heads/dev"]);
        assert!(download_allowed(&s, "https://codeload.github.com/a/b/zip/refs/heads/main"));
        assert!(!download_allowed(&s, "https://evil.example/a.zip"));
        assert!(!download_allowed(&s, "http://github.com/a.zip"));
        assert!(download_allowed(&Source::Url("https://example.com/a.zip".into()), "https://example.com/a.zip"));
        assert!(!download_allowed(&Source::Url("http://example.com/a.zip".into()), "http://example.com/a.zip"));
        assert!(valid_registry("https://example.com/index.json") && !valid_registry("http://example.com/index.json") && !valid_registry("https://a b"));
    }

    #[test]
    fn zip_layouts_root_one_folder_and_subfolder() {
        let root = zip_of(&[("manifest.json", MANIFEST), ("main.js", "1")]);
        assert_eq!(Package::from_zip(&root, None).unwrap().files.len(), 2);
        let github = zip_of(&[("repo-main/manifest.json", MANIFEST), ("repo-main/main.js", "1"), ("repo-main/README.md", "x")]);
        let p = Package::from_zip(&github, None).unwrap();
        assert_eq!(p.manifest.id, "demo");
        assert!(p.files.iter().any(|(n, _)| n == "main.js"));
        let mono = zip_of(&[("repo-main/README.md", "x"), ("repo-main/plugins/demo/manifest.json", MANIFEST), ("repo-main/plugins/demo/main.js", "1"), ("repo-main/plugins/other/manifest.json", r#"{"id":"other","version":"1.0"}"#)]);
        let p = Package::from_zip(&mono, Some("plugins/demo")).unwrap();
        assert_eq!((p.manifest.id.as_str(), p.files.len()), ("demo", 2));
        assert_eq!(Package::from_zip(&mono, None).unwrap_err(), Problem::NoManifest);
        assert_eq!(Package::from_zip(&zip_of(&[("readme.txt", "x")]), None).unwrap_err(), Problem::NoManifest);
        assert!(matches!(Package::from_zip(&zip_of(&[("manifest.json", "{not json")]), None), Err(Problem::Invalid(_))));
        assert!(matches!(Package::from_zip(b"nope", None), Err(Problem::Invalid(_))));
    }

    #[test]
    fn paths_that_escape_are_rejected() {
        for bad in ["../evil.txt", "a/../../evil.txt", "/abs.txt", r"..\evil.txt", "c:/evil.txt"] {
            let z = zip_of(&[("manifest.json", MANIFEST), (bad, "x")]);
            assert!(matches!(Package::from_zip(&z, None), Err(Problem::Invalid(_))), "{bad}");
        }
        assert!(matches!(Package::from_zip(&zip_of(&[("manifest.json", MANIFEST)]), Some("../x")), Err(Problem::Invalid(_))));
    }

    #[test]
    fn folders_are_read_and_installed_off_with_their_origin() {
        let base = std::env::temp_dir().join(format!("oxsrc-{}-dir", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (src, root) = (base.join("src"), base.join("root"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(src.join(".git")).unwrap();
        std::fs::write(src.join("manifest.json"), MANIFEST).unwrap();
        std::fs::write(src.join("sub").join("a.js"), "1").unwrap();
        std::fs::write(src.join(".git").join("HEAD"), "x").unwrap();
        let pkg = Package::from_path(&src).unwrap();
        assert_eq!(pkg.files.len(), 2, "no .git");
        let dir = install_package(&root, &pkg, &origin_of(&gh("a", "b", Some("main"), Some("p")))).unwrap();
        assert!(dir.ends_with("community/demo") || dir.ends_with(r"community\demo"));
        assert!(dir.join("sub").join("a.js").is_file());
        assert_eq!(read_origin(&dir), Some(("github".into(), "a/b@main/p".into())));
        let item = crate::browse::installed(&root).into_iter().find(|i| i.id == "demo").unwrap();
        assert_eq!((item.trust, item.activation), (Trust::Community, crate::state::Activation::Off));
        // an official plugin of the same id is never replaced
        std::fs::create_dir_all(root.join("official").join("demo")).unwrap();
        assert!(install_package(&root, &pkg, "local x").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_with_a_manifest_missing_is_not_a_plugin_and_a_missing_path_is_not_found() {
        let d = std::env::temp_dir().join(format!("oxsrc-{}-empty", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(Package::from_path(&d).unwrap_err(), Problem::NoManifest);
        assert_eq!(Package::from_path(&d.join("nope")).unwrap_err(), Problem::NotFound);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn manager_settings_round_trip_and_reject_http() {
        let root = std::env::temp_dir().join(format!("oxsrc-{}-set", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(ManagerSettings::load(&root), ManagerSettings::default());
        ManagerSettings { registry: "https://example.com/index.json".into(), use_custom: true }.save(&root).unwrap();
        assert_eq!(ManagerSettings::load(&root).registry, "https://example.com/index.json");
        std::fs::write(root.join("manager.json"), r#"{"registry":"http://x.com/i.json","use_custom":true}"#).unwrap();
        assert_eq!(ManagerSettings::load(&root), ManagerSettings::default());
        let _ = std::fs::remove_dir_all(&root);
    }
}
