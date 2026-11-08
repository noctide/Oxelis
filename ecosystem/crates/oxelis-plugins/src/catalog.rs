//! The signed plugin catalog (docs/design.md 30.13). The publisher signs `index.json` with an
//! Ed25519 key; the app carries the public key. An entry names the archive of a plugin and its
//! SHA-256, so what is installed is exactly what the publisher listed: a changed index, a changed
//! archive or a redirect to somewhere else all fail the check. Nothing here touches the network;
//! the caller downloads, this module decides whether to trust the bytes and unpacks them safely.

use crate::manifest::Manifest;
use ed25519_compact::{PublicKey, Signature};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The publisher's public key (hex), compiled in. Replace the file with your own key's `keygen` output.
pub const MEADOW_KEY: &str = include_str!("../meadow.pub");

/// Where the signed index lives.
pub const INDEX_URL: &str = "https://raw.githubusercontent.com/noctide/oxelis-meadow/main/index.json";

const DOMAIN: &[u8] = b"oxelis-index-v1\n";
/// Archives may not be larger than this, packed or unpacked.
pub const MAX_ARCHIVE: usize = 128 * 1024 * 1024;
const MAX_FILES: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// Maintained by the project: installed into `official/`.
    Official,
    /// Listed by the project, written by others: installed into `community/`, confirmed before it runs.
    Community,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub tier: Tier,
    /// What the plugin does (`translate`, `ocr`, `buttons`...) and which hosts it talks to, copied
    /// from its manifest so that people see it before installing.
    pub kinds: Vec<String>,
    pub net: Vec<String>,
    /// Others' work the plugin uses, copied from its manifest (signed with the rest).
    pub credits: Vec<crate::manifest::Credit>,
    pub url: String,
    pub sha256: String,
    pub size: usize,
}

fn signed_bytes(plugins: &Value) -> Vec<u8> {
    // serde_json keeps object keys sorted, so this text is the same on every machine
    let mut v = DOMAIN.to_vec();
    v.extend(serde_json::to_vec(plugins).unwrap_or_default());
    v
}

/// Signs a list of entries; returns the text of `index.json`.
pub fn sign_index(plugins: Vec<Value>, secret_hex: &str) -> Result<String, String> {
    let key = ed25519_compact::SecretKey::from_slice(&unhex(secret_hex).ok_or("secret key is not hex")?).map_err(|e| format!("secret key: {e}"))?;
    let plugins = Value::Array(plugins);
    let sig = key.sign(signed_bytes(&plugins), None);
    serde_json::to_string_pretty(&json!({ "format": 1, "plugins": plugins, "signature": hex(sig.as_ref()) })).map_err(|e| e.to_string())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    s.len().is_multiple_of(2).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Hosts an archive may be downloaded from (the signature covers the URL, this is a second lock).
pub fn allowed_url(url: &str) -> bool {
    let Some(host) = crate::runtime::https_host(url) else { return false };
    matches!(host.as_str(), "raw.githubusercontent.com" | "github.com" | "objects.githubusercontent.com" | "codeload.github.com")
}

fn list(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

/// Checks the signature of `text` with `public_key_hex` and reads the entries. Entries that are
/// malformed or point at a host that is not allowed are dropped, not trusted.
pub fn parse_index(text: &str, public_key_hex: &str) -> Result<Vec<Entry>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("index: {e}"))?;
    let plugins = v.get("plugins").filter(|p| p.is_array()).ok_or("index: no plugin list")?;
    let sig = v.get("signature").and_then(Value::as_str).and_then(unhex).ok_or("index: not signed")?;
    let key = PublicKey::from_slice(&unhex(public_key_hex).ok_or("public key is not hex")?).map_err(|e| format!("public key: {e}"))?;
    let sig = Signature::from_slice(&sig).map_err(|_| "index: bad signature format")?;
    key.verify(signed_bytes(plugins), &sig).map_err(|_| "index: the signature does not match (the index was changed, or it is not from the publisher)")?;
    Ok(entries(plugins, tier_of, &allowed_url))
}

/// Reads the entries of an index that is not signed (a custom registry). Everything in it is
/// Community, whatever it claims, and the archives may be anywhere on https.
pub fn parse_index_unsigned(text: &str) -> Result<Vec<Entry>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("index: {e}"))?;
    let plugins = v.get("plugins").filter(|p| p.is_array()).ok_or("index: no plugin list")?;
    Ok(entries(plugins, |_| Tier::Community, &|u| crate::runtime::https_host(u).is_some()))
}

fn tier_of(t: Option<&str>) -> Tier {
    if t == Some("official") {
        Tier::Official
    } else {
        Tier::Community
    }
}

fn entries(plugins: &Value, tier_of: impl Fn(Option<&str>) -> Tier, allow: &dyn Fn(&str) -> bool) -> Vec<Entry> {
    let mut out = Vec::new();
    for p in plugins.as_array().into_iter().flatten() {
        let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
        let (Some(id), Some(version), Some(url), Some(sha256)) = (s("id"), s("version"), s("url"), s("sha256")) else { continue };
        let tier = tier_of(s("tier").as_deref());
        let size = p.get("size").and_then(Value::as_u64).unwrap_or(0) as usize;
        if !allow(&url) || unhex(&sha256).is_none_or(|h| h.len() != 32) || size > MAX_ARCHIVE {
            continue;
        }
        out.push(Entry {
            name: s("name").unwrap_or_else(|| id.clone()),
            author: s("author").unwrap_or_default(),
            description: s("description").unwrap_or_default(),
            kinds: list(p, "kinds"),
            net: list(p, "net"),
            credits: p
                .get("credits")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| {
                    let f = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_string);
                    Some(crate::manifest::Credit { name: f("name")?, by: f("by")?, license: f("license")?, url: f("url")? })
                })
                .collect(),
            id,
            version,
            tier,
            url,
            sha256,
            size,
        });
    }
    out
}

/// Is `candidate` a higher version than `installed`? (`1.10.0` > `1.9.0`; unparsable: no.)
pub fn is_newer(installed: &str, candidate: &str) -> bool {
    let parse = |v: &str| v.split('.').map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<_>>>();
    matches!((parse(installed), parse(candidate)), (Some(a), Some(b)) if b > a)
}

/// The downloaded bytes are the archive the index lists.
pub fn verify_archive(entry: &Entry, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_ARCHIVE {
        return Err("the archive is too large".into());
    }
    if hex(&Sha256::digest(bytes)) != entry.sha256.to_ascii_lowercase() {
        return Err(format!("{}: the download does not match the signed checksum; nothing was installed", entry.id));
    }
    Ok(())
}

/// A name inside an archive that stays inside the plugin folder.
pub(crate) fn safe_name(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.starts_with('/') || name.starts_with('\\') || name.contains(':') || name.contains('\\') {
        return None;
    }
    let mut p = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            other => p.push(other),
        }
    }
    (!p.as_os_str().is_empty()).then_some(p)
}

/// Unpacks a verified archive into `<root>/<tier>/<id>/`, replacing an older install. The archive
/// is unpacked into a scratch folder first and its manifest must match the entry; only then does
/// it move into place, so a bad archive leaves the installed plugin untouched.
pub fn install(root: &Path, entry: &Entry, bytes: &[u8]) -> Result<PathBuf, String> {
    verify_archive(entry, bytes)?;
    let tier_dir = root.join(if entry.tier == Tier::Official { "official" } else { "community" });
    let scratch = root.join(format!(".installing-{}", entry.id));
    let _ = std::fs::remove_dir_all(&scratch);
    let result = unpack(bytes, &scratch).and_then(|_| {
        let text = std::fs::read_to_string(scratch.join("manifest.json")).map_err(|e| format!("manifest.json: {e}"))?;
        let m = Manifest::parse(&text)?;
        if m.id != entry.id || m.version != entry.version {
            return Err(format!("the archive holds {} {} but the index lists {} {}", m.id, m.version, entry.id, entry.version));
        }
        std::fs::create_dir_all(&tier_dir).map_err(|e| e.to_string())?;
        let target = tier_dir.join(&entry.id);
        // an old copy in the other folder would shadow the new one's trust: remove both
        for other in ["official", "community"] {
            let old = root.join(other).join(&entry.id);
            if old.is_dir() {
                std::fs::remove_dir_all(&old).map_err(|e| format!("{}: {e}", old.display()))?;
            }
        }
        std::fs::rename(&scratch, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        Ok(target)
    });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&scratch);
    }
    result
}

fn unpack(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a zip archive: {e}"))?;
    if zip.len() > MAX_FILES {
        return Err("the archive has too many files".into());
    }
    let mut total = 0usize;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().to_string();
        let rel = safe_name(&name).ok_or_else(|| format!("unsafe path in archive: {name:?}"))?;
        if f.is_symlink() {
            return Err(format!("{name:?} is a link; links are not allowed"));
        }
        let out = dest.join(&rel);
        if f.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // read at most what is left of the budget, so a zip bomb stops here
        let mut data = Vec::new();
        f.by_ref().take((MAX_ARCHIVE - total) as u64 + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
        total += data.len();
        if total > MAX_ARCHIVE {
            return Err("the archive unpacks to too much data".into());
        }
        std::fs::write(&out, data).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    Ok(())
}

/// Packs a plugin folder into a zip (used by the publisher tool).
pub fn pack(dir: &Path) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut files = Vec::new();
        fn walk(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
            for e in std::fs::read_dir(dir)? {
                let p = e?.path();
                if p.is_dir() {
                    walk(base, &p, out)?;
                } else {
                    out.push(p.strip_prefix(base).unwrap_or(&p).to_path_buf());
                }
            }
            Ok(())
        }
        walk(dir, dir, &mut files).map_err(|e| e.to_string())?;
        files.sort();
        for rel in files {
            w.start_file(rel.to_string_lossy().replace('\\', "/"), opts).map_err(|e| e.to_string())?;
            w.write_all(&std::fs::read(dir.join(&rel)).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        }
        w.finish().map_err(|e| e.to_string())?;
    }
    Ok(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn keys() -> (String, String) {
        let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new([7; 32]));
        (hex(kp.pk.as_ref()), hex(kp.sk.as_ref()))
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxelis-catalog-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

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

    fn entry_for(bytes: &[u8], id: &str, version: &str, tier: Tier) -> Entry {
        Entry {
            id: id.into(), name: id.into(), version: version.into(), author: String::new(), description: String::new(), tier,
            kinds: vec![], net: vec![], credits: vec![], url: "https://raw.githubusercontent.com/x/y.zip".into(), sha256: hex(&Sha256::digest(bytes)), size: bytes.len(),
        }
    }

    const MANIFEST: &str = r#"{"id":"hello","version":"1.2.0"}"#;

    #[test]
    fn a_signed_index_is_read_and_any_change_breaks_it() {
        let (pk, sk) = keys();
        let good = json!({ "id": "a-plugin", "version": "1.0.0", "tier": "official", "url": "https://raw.githubusercontent.com/o/r/a.zip", "sha256": "ab".repeat(32), "size": 10, "kinds": ["translate"], "net": ["api.x.com"] });
        let text = sign_index(vec![good], &sk).unwrap();
        let entries = parse_index(&text, &pk).unwrap();
        assert_eq!((entries[0].id.as_str(), entries[0].tier, entries[0].net.clone()), ("a-plugin", Tier::Official, vec!["api.x.com".to_string()]));
        // formatting does not matter, content does
        let compact: Value = serde_json::from_str(&text).unwrap();
        assert!(parse_index(&compact.to_string(), &pk).is_ok());
        assert!(parse_index(&text.replace("official", "community"), &pk).is_err(), "tier is signed");
        assert!(parse_index(&text.replace("api.x.com", "evil.com"), &pk).is_err());
        let (other_pk, _) = {
            let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new([9; 32]));
            (hex(kp.pk.as_ref()), ())
        };
        assert!(parse_index(&text, &other_pk).is_err(), "another publisher's key");
        let mut unsigned: Value = serde_json::from_str(&text).unwrap();
        unsigned.as_object_mut().unwrap().remove("signature");
        assert!(parse_index(&unsigned.to_string(), &pk).unwrap_err().contains("not signed"));
    }

    #[test]
    fn entries_with_bad_urls_or_hashes_are_dropped_even_when_signed() {
        let (pk, sk) = keys();
        let mk = |id: &str, url: &str, sha: &str| json!({ "id": id, "version": "1.0.0", "url": url, "sha256": sha, "size": 5 });
        let ok = "cd".repeat(32);
        let text = sign_index(
            vec![
                mk("fine", "https://github.com/o/r/releases/download/v1/a.zip", &ok),
                mk("http", "http://github.com/a.zip", &ok),
                mk("elsewhere", "https://evil.example.com/a.zip", &ok),
                mk("shorthash", "https://github.com/a.zip", "abcd"),
                json!({ "id": "huge", "version": "1.0.0", "url": "https://github.com/a.zip", "sha256": ok, "size": MAX_ARCHIVE + 1 }),
            ],
            &sk,
        )
        .unwrap();
        let ids: Vec<String> = parse_index(&text, &pk).unwrap().into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["fine"]);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("1.9.0", "1.10.0") && is_newer("0.1.0", "0.1.1") && is_newer("1.0", "1.0.1"));
        assert!(!is_newer("1.2.0", "1.2.0") && !is_newer("2.0.0", "1.9.9") && !is_newer("x", "1.0.0"));
    }

    #[test]
    fn a_verified_archive_installs_and_replaces_the_old_copy() {
        let root = temp("install");
        let bytes = zip_of(&[("manifest.json", MANIFEST), ("main.js", "module.exports = {};"), ("lib/util.js", "x")]);
        let e = entry_for(&bytes, "hello", "1.2.0", Tier::Community);
        let dir = install(&root, &e, &bytes).unwrap();
        assert_eq!(dir, root.join("community/hello"));
        assert!(dir.join("lib/util.js").is_file() && dir.join("main.js").is_file());
        // an update replaces the folder and leaves no scratch behind
        std::fs::write(dir.join("stale.txt"), "old").unwrap();
        install(&root, &e, &bytes).unwrap();
        assert!(!dir.join("stale.txt").exists());
        assert!(!root.join(".installing-hello").exists());
        // the same id installed as official removes the community copy: trust never doubles up
        let off = entry_for(&bytes, "hello", "1.2.0", Tier::Official);
        install(&root, &off, &bytes).unwrap();
        assert!(root.join("official/hello").is_dir() && !root.join("community/hello").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bad_archives_install_nothing() {
        let root = temp("bad");
        let good = zip_of(&[("manifest.json", MANIFEST), ("main.js", "")]);
        let e = entry_for(&good, "hello", "1.2.0", Tier::Community);
        // changed bytes
        let mut tampered = good.clone();
        let n = tampered.len() / 2;
        tampered[n] ^= 1;
        assert!(install(&root, &e, &tampered).unwrap_err().contains("checksum"));
        // the manifest says something else than the index
        let other = zip_of(&[("manifest.json", r#"{"id":"hello","version":"9.9.9"}"#)]);
        assert!(install(&root, &entry_for(&other, "hello", "1.2.0", Tier::Community), &other).unwrap_err().contains("index lists"));
        let wrong_id = zip_of(&[("manifest.json", r#"{"id":"someone-else","version":"1.2.0"}"#)]);
        assert!(install(&root, &entry_for(&wrong_id, "hello", "1.2.0", Tier::Community), &wrong_id).is_err());
        // a path that leaves the folder
        for evil in ["../evil.txt", "/abs.txt", "a/../../b.txt", "c:/x.txt", "a\\b.txt"] {
            let z = zip_of(&[("manifest.json", MANIFEST), (evil, "x")]);
            let err = install(&root, &entry_for(&z, "hello", "1.2.0", Tier::Community), &z).unwrap_err();
            assert!(err.contains("unsafe path"), "{evil}: {err}");
        }
        assert!(!root.join("community").join("hello").exists());
        assert!(!root.join("evil.txt").exists());
        // not a zip at all
        assert!(install(&root, &entry_for(b"hello", "hello", "1.2.0", Tier::Community), b"hello").unwrap_err().contains("zip"));
        // a bad install does not touch the one that works
        let dir = install(&root, &e, &good).unwrap();
        assert!(install(&root, &entry_for(&other, "hello", "1.2.0", Tier::Community), &other).is_err());
        assert!(dir.join("manifest.json").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pack_and_install_round_trip() {
        let src = temp("pack-src");
        std::fs::write(src.join("manifest.json"), MANIFEST).unwrap();
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/a.txt"), "A").unwrap();
        let bytes = pack(&src).unwrap();
        let root = temp("pack-root");
        let dir = install(&root, &entry_for(&bytes, "hello", "1.2.0", Tier::Community), &bytes).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("sub/a.txt")).unwrap(), "A");
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&root);
    }
}
