//! Finding the installed plugins: `plugins/official/<id>/`, `plugins/community/<id>/` and
//! `plugins/dev/<id>/`, each with a `manifest.json` and the script it names.

use crate::manifest::{Manifest, Trust};
use std::path::{Path, PathBuf};

/// A plugin folder, parsed (or the reason it could not be).
#[derive(Debug)]
pub struct Found {
    pub trust: Trust,
    pub dir: PathBuf,
    pub manifest: Result<Manifest, String>,
}

impl Found {
    /// The script of the plugin.
    pub fn read_source(&self) -> Result<String, String> {
        let m = self.manifest.as_ref().map_err(|e| e.clone())?;
        std::fs::read_to_string(self.dir.join(&m.main)).map_err(|e| format!("{}: {e}", m.main))
    }
}

/// Looks in the three folders under `root`; a missing folder is no error.
pub fn scan(root: &Path) -> Vec<Found> {
    let mut found = Vec::new();
    for (name, trust) in [("official", Trust::Official), ("community", Trust::Community), ("dev", Trust::Dev)] {
        let Ok(entries) = std::fs::read_dir(root.join(name)) else { continue };
        let mut dirs: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            let manifest = std::fs::read_to_string(dir.join("manifest.json"))
                .map_err(|e| format!("manifest.json: {e}"))
                .and_then(|text| Manifest::parse(&text))
                .and_then(|m| {
                    // the folder name is the id: two plugins cannot share one
                    let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                    if folder == m.id {
                        Ok(m)
                    } else {
                        Err(format!("folder {folder:?} does not match the plugin id {:?}", m.id))
                    }
                });
            found.push(Found { trust, dir, manifest });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxelis-plugins-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn plugins_are_found_by_folder_and_trust_comes_from_the_folder() {
        let root = temp("scan");
        for (kind, id) in [("official", "a-one"), ("community", "b-two"), ("dev", "c-three")] {
            let dir = root.join(kind).join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.json"), format!(r#"{{"id":"{id}","version":"1.0.0"}}"#)).unwrap();
            std::fs::write(dir.join("main.js"), "module.exports = {};").unwrap();
        }
        // a community plugin cannot call itself official: its folder decides
        let bad = root.join("community").join("zz-wrong-name");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("manifest.json"), r#"{"id":"other","version":"1.0.0"}"#).unwrap();
        let found = scan(&root);
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].trust, Trust::Official);
        assert_eq!(found[1].trust, Trust::Community);
        assert!(found[2].manifest.as_ref().unwrap_err().contains("does not match"), "{:?}", found[2].manifest);
        assert_eq!(found[3].trust, Trust::Dev);
        assert_eq!(found[0].read_source().unwrap(), "module.exports = {};");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_plugins_folder_is_no_error() {
        assert!(scan(&std::env::temp_dir().join("oxelis-no-such-folder-xyz")).is_empty());
    }
}
