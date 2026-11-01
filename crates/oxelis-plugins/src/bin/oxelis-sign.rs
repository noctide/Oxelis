//! The publisher's tool: makes the signing key and builds the signed catalog of a plugin repository.
//!
//!   oxelis-sign keygen <secret-file>          writes the secret key (keep it private), prints the public key
//!   oxelis-sign verify <index.json>            checks an index against the key compiled into the app
//!   oxelis-sign index <repo> <base-url> <secret-file>
//!       packs every folder of <repo>/official and <repo>/community that has a manifest.json into
//!       <repo>/dist/<id>-<version>.zip and writes the signed <repo>/index.json
//!
//! <base-url> is where dist/ will be served, e.g.
//!   https://raw.githubusercontent.com/noctide/oxelis-meadow/main/dist

use oxelis_plugins::catalog::{hex, pack, sign_index, Tier};
use oxelis_plugins::Manifest;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", file] => keygen(Path::new(file)),
        ["index", repo, base, key] => index(Path::new(repo), base.trim_end_matches('/'), Path::new(key)),
        ["verify", file] => std::fs::read_to_string(file).map_err(|e| e.to_string()).and_then(|t| oxelis_plugins::catalog::parse_index(&t, oxelis_plugins::catalog::MEADOW_KEY.trim())).map(|e| {
            for x in &e {
                println!("{} {} ({:?}) {}", x.id, x.version, x.tier, x.url);
            }
            println!("signature ok, {} plugins", e.len());
        }),
        _ => Err("usage: oxelis-sign keygen <secret-file> | index <repo> <base-url> <secret-file> | verify <index.json>".into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn keygen(file: &Path) -> Result<(), String> {
    if file.exists() {
        return Err(format!("{} exists; refusing to overwrite a key", file.display()));
    }
    let kp = ed25519_compact::KeyPair::generate();
    std::fs::write(file, hex(kp.sk.as_ref())).map_err(|e| e.to_string())?;
    println!("secret key written to {} (keep it private, back it up)", file.display());
    println!("public key (put it in crates/oxelis-plugins/meadow.pub):\n{}", hex(kp.pk.as_ref()));
    Ok(())
}

fn index(repo: &Path, base: &str, key_file: &Path) -> Result<(), String> {
    let secret = std::fs::read_to_string(key_file).map_err(|e| format!("{}: {e}", key_file.display()))?;
    let dist = repo.join("dist");
    std::fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    for (folder, tier) in [("official", Tier::Official), ("community", Tier::Community)] {
        let Ok(rd) = std::fs::read_dir(repo.join(folder)) else { continue };
        let mut dirs: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.join("manifest.json").is_file()).collect();
        dirs.sort();
        for dir in dirs {
            let m = Manifest::parse(&std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", dir.display()))?;
            // model packs are too big for a repository: they are installed from their own release
            if m.ocr.is_some() {
                println!("skipping {} (model pack: publish its archive as a release asset)", m.id);
                continue;
            }
            // others' work must be named: the publisher tool will not list a plugin without credits
            if m.lacks_credits() {
                return Err(format!("{}: the plugin uses a service, model or program of others but its manifest has no \"credits\" (name, by, license, url)", m.id));
            }
            let bytes = pack(&dir)?;
            let name = format!("{}-{}.zip", m.id, m.version);
            std::fs::write(dist.join(&name), &bytes).map_err(|e| e.to_string())?;
            let mut kinds: Vec<String> = m.provides.clone();
            if !m.provides.contains(&"translate".to_string()) && m.id.starts_with("translate") {
                kinds.push("translate".into());
            }
            entries.push(json!({
                "id": m.id, "name": m.name, "version": m.version, "author": m.author, "description": m.description,
                "tier": if tier == Tier::Official { "official" } else { "community" },
                "kinds": kinds, "net": m.permissions.net,
                "credits": m.credits.iter().map(|c| json!({ "name": c.name, "by": c.by, "license": c.license, "url": c.url })).collect::<Vec<_>>(),
                "url": format!("{base}/{name}"), "sha256": hex(&Sha256::digest(&bytes)), "size": bytes.len(),
            }));
            println!("packed {name} ({} bytes)", bytes.len());
        }
    }
    let text = sign_index(entries, secret.trim())?;
    std::fs::write(repo.join("index.json"), text).map_err(|e| e.to_string())?;
    println!("wrote {}", repo.join("index.json").display());
    Ok(())
}
