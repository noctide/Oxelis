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
    /// The plugin's own texts for `language` (what `oxelis.t` serves): `locales/en.lang` first, then
    /// the catalog of the best matching language on top of it. Files are limited to 256 KB; a plugin
    /// without a `locales` folder has no texts.
    pub fn strings(&self, language: &str) -> std::collections::HashMap<String, String> {
        let dir = self.dir.join("locales");
        let Ok(entries) = std::fs::read_dir(&dir) else { return Default::default() };
        let mut codes: Vec<String> = entries.filter_map(|e| e.ok()).filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".lang")).map(str::to_string)).collect();
        codes.sort();
        let read = |code: &str| -> oxelis_i18n::Catalog {
            std::fs::read(dir.join(format!("{code}.lang"))).ok().filter(|b| b.len() <= 256 * 1024).and_then(|b| String::from_utf8(b).ok()).map(|t| oxelis_i18n::Catalog::parse(&t)).unwrap_or_default()
        };
        let mut out = std::collections::HashMap::new();
        let mut put = |c: &oxelis_i18n::Catalog| {
            for k in c.keys() {
                if let Some(v) = c.get(k) {
                    out.insert(k.to_string(), v.to_string());
                }
            }
        };
        if codes.iter().any(|c| c == "en") {
            put(&read("en"));
        }
        let refs: Vec<&str> = codes.iter().map(String::as_str).collect();
        if let Some(code) = oxelis_i18n::choose(language, &refs).filter(|c| c != "en") {
            put(&read(&code));
        }
        out
    }

    /// The script of the plugin.
    pub fn read_source(&self) -> Result<String, String> {
        let m = self.manifest.as_ref().map_err(|e| e.clone())?;
        match std::fs::read_to_string(self.dir.join(&m.main)) {
            Ok(s) => Ok(s),
            // a model pack or a language pack needs no script
            Err(e) if (m.ocr.is_some() || m.language.is_some()) && e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(format!("{}: {e}", m.main)),
        }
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

/// The files of an OCR model pack that is installed, enabled and complete.
#[derive(Debug, PartialEq, Eq)]
pub struct OcrFiles {
    pub plugin: String,
    pub engine: String,
    pub det: PathBuf,
    pub rec: PathBuf,
    pub dict: PathBuf,
    pub runtime: Option<PathBuf>,
}

/// Model packs the user can use now, in plugin-folder order (official first). A pack that is off,
/// asks for new permissions or lacks a file is skipped.
pub fn ocr_packs(root: &Path) -> Vec<OcrFiles> {
    let state = crate::state::State::load(root);
    scan(root)
        .into_iter()
        .filter_map(|f| {
            let m = f.manifest.as_ref().ok()?;
            let pack = m.ocr.as_ref()?;
            if state.activation(m, f.trust) != crate::state::Activation::Active {
                return None;
            }
            let files = OcrFiles {
                plugin: m.id.clone(),
                engine: pack.engine.clone(),
                det: f.dir.join(&pack.det),
                rec: f.dir.join(&pack.rec),
                dict: f.dir.join(&pack.dict),
                runtime: pack.runtime.as_ref().map(|r| f.dir.join(r)),
            };
            let complete = [&files.det, &files.rec, &files.dict].iter().all(|p| p.is_file()) && files.runtime.as_ref().is_none_or(|r| r.is_file());
            complete.then_some(files)
        })
        .collect()
}

/// A language pack that is installed and enabled.
#[derive(Debug, PartialEq, Eq)]
pub struct LanguageFiles {
    pub plugin: String,
    pub code: String,
    pub name: String,
    pub file: PathBuf,
}

/// Language packs the user has, in plugin-folder order. A pack that is off, asks for new
/// permissions or lacks its catalog file is skipped. Language packs ask for no permissions, so a
/// community pack is enabled in the plugin manager like any other plugin.
pub fn language_packs(root: &Path) -> Vec<LanguageFiles> {
    let state = crate::state::State::load(root);
    scan(root)
        .into_iter()
        .filter_map(|f| {
            let m = f.manifest.as_ref().ok()?;
            let l = m.language.as_ref()?;
            if state.activation(m, f.trust) != crate::state::Activation::Active {
                return None;
            }
            let file = f.dir.join(&l.strings);
            file.is_file().then(|| LanguageFiles { plugin: m.id.clone(), code: l.code.clone(), name: l.name.clone(), file })
        })
        .collect()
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
    fn model_packs_are_found_when_enabled_and_complete() {
        let root = temp("packs");
        let make = |kind: &str, id: &str, files: &[&str]| {
            let dir = root.join(kind).join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("manifest.json"),
                format!(r#"{{"id":"{id}","version":"1.0.0","ocr":{{"engine":"ppocr","det":"det.onnx","rec":"rec.onnx","dict":"dict.txt","runtime":"ort.dll"}}}}"#),
            )
            .unwrap();
            for f in files {
                std::fs::write(dir.join(f), "x").unwrap();
            }
        };
        make("official", "ocr-full", &["det.onnx", "rec.onnx", "dict.txt", "ort.dll"]);
        make("official", "ocr-partial", &["det.onnx", "rec.onnx", "dict.txt"]);
        make("community", "ocr-community", &["det.onnx", "rec.onnx", "dict.txt", "ort.dll"]);
        let packs = ocr_packs(&root);
        // no main.js anywhere: packs need no script; the community one is off until confirmed
        assert_eq!(packs.iter().map(|p| p.plugin.as_str()).collect::<Vec<_>>(), ["ocr-full"]);
        assert_eq!(packs[0].runtime, Some(root.join("official/ocr-full/ort.dll")));
        assert_eq!(scan(&root)[0].read_source().unwrap(), "");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_plugin_gets_its_texts_in_the_users_language_with_english_underneath() {
        let root = temp("strings");
        let dir = root.join("official/p-one");
        std::fs::create_dir_all(dir.join("locales")).unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"id":"p-one","version":"1.0.0"}"#).unwrap();
        std::fs::write(dir.join("locales/en.lang"), "a = English A\nb = English B\n").unwrap();
        std::fs::write(dir.join("locales/zh-CN.lang"), "a = 中文 A\n").unwrap();
        let found = &scan(&root)[0];
        let zh = found.strings("zh-CN");
        assert_eq!((zh["a"].as_str(), zh["b"].as_str()), ("中文 A", "English B"), "a missing key falls back to English");
        assert_eq!(found.strings("en-GB")["a"], "English A");
        assert_eq!(found.strings("fr")["a"], "English A", "an unknown language gets English");
        assert!(found.strings("zh-TW").get("a").is_some_and(|v| v == "English A"), "traditional Chinese is not served by the simplified catalog");
        // no locales folder: no texts
        let bare = root.join("official/p-two");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::write(bare.join("manifest.json"), r#"{"id":"p-two","version":"1.0.0"}"#).unwrap();
        assert!(scan(&root)[1].strings("en").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn language_packs_are_found_when_enabled_and_complete() {
        let root = temp("langs");
        let make = |kind: &str, id: &str, code: &str, with_file: bool| {
            let dir = root.join(kind).join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("manifest.json"), format!(r#"{{"id":"{id}","version":"1.0.0","language":{{"code":"{code}","name":"N","strings":"s.lang"}}}}"#)).unwrap();
            if with_file {
                std::fs::write(dir.join("s.lang"), "a.b = c\n").unwrap();
            }
        };
        make("official", "lang-ja", "ja", true);
        make("official", "lang-broken", "de", false);
        make("community", "lang-fr", "fr", true);
        let packs = language_packs(&root);
        assert_eq!(packs.iter().map(|p| p.code.as_str()).collect::<Vec<_>>(), ["ja"], "the community pack waits for confirmation, the broken one has no file");
        assert_eq!(scan(&root)[0].read_source().unwrap(), "", "a language pack needs no script");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_plugins_folder_is_no_error() {
        assert!(scan(&std::env::temp_dir().join("oxelis-no-such-folder-xyz")).is_empty());
    }
}
