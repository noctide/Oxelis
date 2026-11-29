//! `manifest.json` of a plugin and the permissions it asks for.

use serde_json::Value;

/// Where a plugin comes from decides how far it is trusted. The host assigns it from the folder
/// the plugin was found in; a plugin cannot claim it for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Maintained by the Oxelis project, in `plugins/official/`.
    Official,
    /// Written by someone else, in `plugins/community/`: permissions are shown and confirmed one by one.
    Community,
    /// A folder under development, in `plugins/dev/`: treated like community, with a visible mark.
    Dev,
}

/// What a plugin may do beyond computing. Everything is off unless the manifest asks for it and
/// the user agrees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    /// Hosts the plugin may talk to over HTTPS: `api.deepl.com` or `*.openai.azure.com`.
    pub net: Vec<String>,
    /// Names of settings whose value is a URL the plugin may talk to (an API address the user
    /// types in, for a plugin that works with any OpenAI-compatible server). The user sees the
    /// address when entering it; the host adds its host name to `net` when the plugin starts.
    pub net_from_settings: Vec<String>,
    pub clipboard: bool,
    /// May load and run ONNX models shipped in the plugin folder (`oxelis.ml`).
    pub ml: bool,
}

impl Permissions {
    /// May the plugin contact `host`? Exact names, or `*.suffix` for subdomains (not the bare suffix).
    pub fn net_allows(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        self.net.iter().any(|p| match p.strip_prefix("*.") {
            Some(suffix) => host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}")),
            None => *p == host,
        })
    }
}

/// What a setting is edited with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    /// One line of text.
    Text,
    /// One line of text shown as dots, stored encrypted.
    Secret,
    /// Several lines of text.
    Textarea,
    /// A switch; the value is `true` or `false`.
    Toggle,
    /// One of a list (`options`).
    Select,
    /// A number between `min` and `max`, dragged.
    Slider,
    /// A number typed in.
    Number,
    /// A colour, `#RRGGBB`.
    Color,
    /// A button that does something to the plugin's own settings (`action`: `reset`).
    Button,
    /// A heading that starts a group of settings; holds no value.
    Heading,
    /// A paragraph of explanation; holds no value.
    Note,
}

impl SettingKind {
    fn parse(name: &str) -> Option<SettingKind> {
        Some(match name {
            "text" => SettingKind::Text,
            "secret" => SettingKind::Secret,
            "textarea" => SettingKind::Textarea,
            "toggle" => SettingKind::Toggle,
            "select" => SettingKind::Select,
            "slider" => SettingKind::Slider,
            "number" => SettingKind::Number,
            "color" => SettingKind::Color,
            "button" => SettingKind::Button,
            "heading" => SettingKind::Heading,
            "note" => SettingKind::Note,
            _ => return None,
        })
    }

    /// Does the setting hold a value that is stored?
    pub fn stores(self) -> bool {
        !matches!(self, SettingKind::Button | SettingKind::Heading | SettingKind::Note)
    }
}

/// A setting the plugin shows on its settings page; the host stores the value (secrets protected).
#[derive(Clone, Debug, PartialEq)]
pub struct SettingDef {
    pub key: String,
    pub kind: SettingKind,
    pub label: String,
    /// A line of explanation under the label.
    pub desc: String,
    pub placeholder: String,
    pub secret: bool,
    pub default: String,
    /// For a select: (value, label).
    pub options: Vec<(String, String)>,
    /// For a slider or a number.
    pub min: f64,
    pub max: f64,
    pub step: f64,
    /// Shown only while another setting has this value: (key, value).
    pub show_if: Option<(String, String)>,
    /// For a button.
    pub action: String,
}

impl SettingDef {
    /// The value to use for `key`'s setting when the user has not set one.
    pub fn effective(&self, stored: Option<&String>) -> String {
        stored.cloned().filter(|v| !v.is_empty()).unwrap_or_else(|| self.default.clone())
    }
}

/// An interface language a plugin brings (a language pack): its code, its own name and the
/// catalog file (docs/design.md 30.20).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguagePack {
    /// BCP 47 code, e.g. `ja`, `pt-BR`, `zh-TW`.
    pub code: String,
    /// The language's name in that language, e.g. `日本語`.
    pub name: String,
    /// Catalog file inside the plugin folder.
    pub strings: String,
}

/// Somebody else's work a plugin uses (a model, a service, a program). The name is written exactly
/// as its owner writes it; the app shows these lines wherever the plugin is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credit {
    /// The work's own name, unchanged: `PaddleOCR`, `MTranServer`, `ONNX Runtime`.
    pub name: String,
    /// Who made it.
    pub by: String,
    /// Its license as the owner states it, or a plain note when it could not be checked.
    pub license: String,
    pub url: String,
}

/// Files of a model pack: a plugin that brings an OCR engine's models. The engine code that reads
/// them is a generic runner in the app (`engine`: the model family it speaks); the models, the
/// dictionary and the runtime library are the plugin's, so the app ships without any of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrPack {
    /// Model family; `ppocr` is the one the app can run.
    pub engine: String,
    pub det: String,
    pub rec: String,
    pub dict: String,
    /// The ONNX Runtime library (`onnxruntime.dll`), if the pack carries its own.
    pub runtime: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub min_app_version: Option<String>,
    pub author: String,
    pub description: String,
    /// Script file, relative to the plugin folder.
    pub main: String,
    pub permissions: Permissions,
    pub settings: Vec<SettingDef>,
    /// What the plugin adds to the editor (`buttons`, `panels`, `theme`, `layout`, `events`); shown in the
    /// plugin manager so the user knows before enabling. Informational: the host does not rely on it.
    pub provides: Vec<String>,
    pub ocr: Option<OcrPack>,
    /// Third-party work the plugin uses; required when it uses a model, a service or a program of others.
    pub credits: Vec<Credit>,
    /// An interface language the plugin provides.
    pub language: Option<LanguagePack>,
}

impl Manifest {
    /// Does the plugin build on others' work (a network service, a model) without crediting it?
    /// The publisher tool refuses such plugins.
    pub fn lacks_credits(&self) -> bool {
        let uses_others = !self.permissions.net.is_empty() || !self.permissions.net_from_settings.is_empty() || self.permissions.ml || self.ocr.is_some();
        uses_others && self.credits.is_empty()
    }
}

fn inside_folder(p: &str) -> bool {
    !p.is_empty() && !p.contains("..") && !p.starts_with('/') && !p.contains('\\') && !p.contains(':')
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// A text the plugin may give per language: `"Name"`, or `{"en": "Name", "zh-CN": "名称"}`. The
/// interface language wins, then its base language (`zh`), then English, then whatever is there.
fn loc(v: &Value) -> Option<String> {
    loc_in(v, &oxelis_i18n::current())
}

/// The text for an explicit language, so tests do not depend on the interface language of the machine.
fn loc_in(v: &Value, lang: &str) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(map) => {
            let base = lang.split('-').next().unwrap_or("").to_string();
            let pick = |k: &str| map.get(k).and_then(Value::as_str).map(str::to_string);
            pick(lang).or_else(|| map.iter().find(|(k, _)| k.split('-').next() == Some(base.as_str())).and_then(|(_, v)| v.as_str().map(str::to_string))).or_else(|| pick("en")).or_else(|| map.values().find_map(|v| v.as_str().map(str::to_string)))
        }
        _ => None,
    }
}

fn loc_text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(loc)
}

fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    (2..=64).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'_'))
}

fn valid_host_pattern(p: &str) -> bool {
    let name = p.strip_prefix("*.").unwrap_or(p);
    !name.is_empty()
        && (name.contains('.') || name == "localhost")
        && name.split('.').all(|label| !label.is_empty() && label.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
}

impl Manifest {
    pub fn parse(json: &str) -> Result<Manifest, String> {
        let v: Value = serde_json::from_str(json).map_err(|e| format!("manifest.json: {e}"))?;
        let id = text(&v, "id").ok_or("manifest.json: \"id\" is missing")?;
        if !valid_id(&id) {
            return Err(format!("manifest.json: \"id\" {id:?} must be 2-64 characters of a-z 0-9 . - _"));
        }
        let version = text(&v, "version").ok_or("manifest.json: \"version\" is missing")?;
        if version.split('.').count() < 2 || !version.split('.').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit())) {
            return Err(format!("manifest.json: \"version\" {version:?} must look like 1.2.3"));
        }
        let main = text(&v, "main").unwrap_or_else(|| "main.js".to_string());
        if main.contains("..") || main.starts_with('/') || main.contains('\\') || main.contains(':') {
            return Err(format!("manifest.json: \"main\" {main:?} must be a path inside the plugin folder"));
        }
        let mut permissions = Permissions::default();
        if let Some(p) = v.get("permissions") {
            if let Some(list) = p.get("net").and_then(Value::as_array) {
                for item in list {
                    let host = item.as_str().ok_or("manifest.json: permissions.net must be a list of host names")?.to_ascii_lowercase();
                    if !valid_host_pattern(&host) {
                        return Err(format!("manifest.json: permissions.net {host:?} is not a host name (no scheme, no path)"));
                    }
                    permissions.net.push(host);
                }
            }
            if let Some(list) = p.get("netFromSettings").and_then(Value::as_array) {
                for item in list {
                    permissions.net_from_settings.push(item.as_str().ok_or("manifest.json: permissions.netFromSettings must be a list of setting keys")?.to_string());
                }
            }
            permissions.clipboard = p.get("clipboard").and_then(Value::as_bool).unwrap_or(false);
            permissions.ml = p.get("ml").and_then(Value::as_bool).unwrap_or(false);
        }
        let mut settings: Vec<SettingDef> = Vec::new();
        if let Some(list) = v.get("settings").and_then(Value::as_array) {
            for (n, s) in list.iter().enumerate() {
                let secret = s.get("secret").and_then(Value::as_bool).unwrap_or(false);
                let kind = match text(s, "type") {
                    Some(name) => SettingKind::parse(&name).ok_or_else(|| format!("manifest.json: setting {n} has an unknown type {name:?}"))?,
                    None if secret => SettingKind::Secret,
                    None => SettingKind::Text,
                };
                let key = match (text(s, "key"), kind.stores() || kind == SettingKind::Button) {
                    (Some(k), _) => k,
                    (None, false) => format!("_{n}"),
                    (None, true) => return Err("manifest.json: a setting has no \"key\"".into()),
                };
                if settings.iter().any(|d| d.key == key) {
                    return Err(format!("manifest.json: the setting {key:?} is declared twice"));
                }
                let num = |k: &str, d: f64| s.get(k).and_then(Value::as_f64).unwrap_or(d);
                let (min, max) = (num("min", 0.0), num("max", 100.0));
                if matches!(kind, SettingKind::Slider | SettingKind::Number) && min >= max {
                    return Err(format!("manifest.json: setting {key:?}: min must be less than max"));
                }
                let mut options = Vec::new();
                if let Some(list) = s.get("options").and_then(Value::as_array) {
                    for o in list {
                        match o {
                            Value::String(v) => options.push((v.clone(), v.clone())),
                            _ => {
                                let value = text(o, "value").ok_or_else(|| format!("manifest.json: setting {key:?}: an option has no \"value\""))?;
                                options.push((value.clone(), loc_text(o, "label").unwrap_or(value)));
                            }
                        }
                    }
                }
                if kind == SettingKind::Select && options.is_empty() {
                    return Err(format!("manifest.json: the select setting {key:?} has no options"));
                }
                let default = match s.get("default") {
                    Some(Value::String(d)) => d.clone(),
                    Some(Value::Bool(b)) => b.to_string(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ if kind == SettingKind::Toggle => "false".to_string(),
                    _ if kind == SettingKind::Select => options[0].0.clone(),
                    _ => String::new(),
                };
                let show_if = s.get("showIf").and_then(|c| Some((text(c, "key")?, match c.get("value")? {
                    Value::String(v) => v.clone(),
                    Value::Bool(b) => b.to_string(),
                    other => other.to_string(),
                })));
                settings.push(SettingDef {
                    label: loc_text(s, "label").unwrap_or_else(|| key.clone()),
                    desc: loc_text(s, "desc").unwrap_or_default(),
                    placeholder: loc_text(s, "placeholder").unwrap_or_default(),
                    secret: secret || kind == SettingKind::Secret,
                    default,
                    options,
                    min,
                    max,
                    step: num("step", 1.0),
                    show_if,
                    action: text(s, "action").unwrap_or_default(),
                    kind,
                    key,
                });
            }
        }
        let ocr = match v.get("ocr") {
            None => None,
            Some(o) => {
                let get = |k: &str| text(o, k).ok_or_else(|| format!("manifest.json: ocr.{k} is missing"));
                let pack = OcrPack { engine: get("engine")?, det: get("det")?, rec: get("rec")?, dict: get("dict")?, runtime: text(o, "runtime") };
                for f in [Some(&pack.det), Some(&pack.rec), Some(&pack.dict), pack.runtime.as_ref()].into_iter().flatten() {
                    if !inside_folder(f) {
                        return Err(format!("manifest.json: ocr file {f:?} must be a path inside the plugin folder"));
                    }
                }
                Some(pack)
            }
        };
        let mut credits = Vec::new();
        if let Some(list) = v.get("credits").and_then(Value::as_array) {
            for c in list {
                let field = |k: &str| text(c, k).filter(|t| !t.trim().is_empty() && t.chars().count() <= 200).ok_or_else(|| format!("manifest.json: every credit needs \"{k}\" (at most 200 characters)"));
                let url = field("url")?;
                if !url.starts_with("https://") {
                    return Err(format!("manifest.json: credit url {url:?} must be an https:// address"));
                }
                credits.push(Credit { name: field("name")?, by: field("by")?, license: field("license")?, url });
            }
        }
        let language = match v.get("language") {
            None => None,
            Some(l) => {
                let get = |k: &str| text(l, k).filter(|t| !t.trim().is_empty()).ok_or_else(|| format!("manifest.json: language.{k} is missing"));
                let pack = LanguagePack { code: get("code")?, name: get("name")?, strings: get("strings")? };
                let code_ok = (2..=16).contains(&pack.code.len()) && pack.code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && pack.code.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
                if !code_ok {
                    return Err(format!("manifest.json: language.code {:?} must look like ja or pt-BR", pack.code));
                }
                if !inside_folder(&pack.strings) {
                    return Err(format!("manifest.json: language.strings {:?} must be a path inside the plugin folder", pack.strings));
                }
                Some(pack)
            }
        };
        Ok(Manifest {
            language,
            credits,
            ocr,
            name: loc_text(&v, "name").unwrap_or_else(|| id.clone()),
            id,
            version,
            min_app_version: text(&v, "minAppVersion"),
            author: text(&v, "author").unwrap_or_default(),
            description: loc_text(&v, "description").unwrap_or_default(),
            main,
            permissions,
            settings,
            provides: v.get("provides").and_then(Value::as_array).map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minimal_manifest_gets_defaults() {
        let m = Manifest::parse(r#"{"id":"hello","version":"0.1.0"}"#).unwrap();
        assert_eq!((m.name.as_str(), m.main.as_str()), ("hello", "main.js"));
        assert!(m.permissions.net.is_empty() && !m.permissions.clipboard);
    }

    #[test]
    fn a_model_pack_names_files_inside_its_folder() {
        let m = Manifest::parse(r#"{"id":"ocr-x","version":"1.0.0","ocr":{"engine":"ppocr","det":"d.onnx","rec":"models/r.onnx","dict":"k.txt","runtime":"onnxruntime.dll"}}"#).unwrap();
        let p = m.ocr.unwrap();
        assert_eq!((p.engine.as_str(), p.rec.as_str(), p.runtime.as_deref()), ("ppocr", "models/r.onnx", Some("onnxruntime.dll")));
        assert!(Manifest::parse(r#"{"id":"ocr-x","version":"1.0.0","ocr":{"engine":"ppocr","det":"../d","rec":"r","dict":"k"}}"#).unwrap_err().contains("inside"));
        assert!(Manifest::parse(r#"{"id":"ocr-x","version":"1.0.0","ocr":{"engine":"ppocr","det":"d"}}"#).unwrap_err().contains("ocr.rec"));
        assert!(Manifest::parse(r#"{"id":"plain","version":"1.0.0"}"#).unwrap().ocr.is_none());
    }

    #[test]
    fn a_language_pack_names_its_code_and_catalog() {
        let m = Manifest::parse(r#"{"id":"lang-ja","version":"1.0.0","language":{"code":"ja","name":"日本語","strings":"ja.lang"}}"#).unwrap();
        assert_eq!(m.language.unwrap().code, "ja");
        for bad in [r#"{"code":"1","name":"x","strings":"a.lang"}"#, r#"{"code":"ja","name":"x","strings":"../a.lang"}"#, r#"{"code":"ja","strings":"a.lang"}"#, r#"{"code":"j a","name":"x","strings":"a.lang"}"#] {
            assert!(Manifest::parse(&format!(r#"{{"id":"lang-x","version":"1.0.0","language":{bad}}}"#)).is_err(), "{bad}");
        }
    }

    #[test]
    fn credits_are_read_checked_and_required_for_plugins_that_build_on_others() {
        let m = Manifest::parse(r#"{"id":"c1","version":"1.0.0","permissions":{"ml":true},"credits":[{"name":"MTranServer","by":"xxnuo","license":"Apache-2.0","url":"https://github.com/xxnuo/MTranServer"}]}"#).unwrap();
        assert_eq!((m.credits[0].name.as_str(), m.credits[0].by.as_str()), ("MTranServer", "xxnuo"));
        assert!(!m.lacks_credits());
        assert!(Manifest::parse(r#"{"id":"c1","version":"1.0.0","permissions":{"ml":true}}"#).unwrap().lacks_credits());
        assert!(Manifest::parse(r#"{"id":"c1","version":"1.0.0","permissions":{"net":["api.x.com"]}}"#).unwrap().lacks_credits());
        assert!(Manifest::parse(r#"{"id":"c1","version":"1.0.0","ocr":{"engine":"ppocr","det":"d","rec":"r","dict":"k"}}"#).unwrap().lacks_credits());
        // a plugin that only computes needs none
        assert!(!Manifest::parse(r#"{"id":"c1","version":"1.0.0","provides":["buttons"]}"#).unwrap().lacks_credits());
        assert!(Manifest::parse(r#"{"id":"c1","version":"1.0.0","credits":[{"name":"X","by":"Y","license":"MIT","url":"http://x.org"}]}"#).unwrap_err().contains("https"));
        assert!(Manifest::parse(r#"{"id":"c1","version":"1.0.0","credits":[{"name":"X","by":"","license":"MIT","url":"https://x.org"}]}"#).unwrap_err().contains("\"by\""));
    }

    #[test]
    fn bad_manifests_say_what_is_wrong() {
        assert!(Manifest::parse("{").unwrap_err().contains("manifest.json"));
        assert!(Manifest::parse(r#"{"version":"1.0.0"}"#).unwrap_err().contains("\"id\""));
        assert!(Manifest::parse(r#"{"id":"Bad Id","version":"1.0.0"}"#).unwrap_err().contains("a-z"));
        assert!(Manifest::parse(r#"{"id":"ok","version":"one"}"#).unwrap_err().contains("version"));
        assert!(Manifest::parse(r#"{"id":"ok","version":"1.0.0","main":"../x.js"}"#).unwrap_err().contains("inside"));
        assert!(Manifest::parse(r#"{"id":"ok","version":"1.0.0","permissions":{"net":["https://a.com/x"]}}"#).unwrap_err().contains("host name"));
    }

    #[test]
    fn net_permissions_match_exact_hosts_and_subdomain_wildcards() {
        let m = Manifest::parse(r#"{"id":"ok","version":"1.0.0","permissions":{"net":["api.deepl.com","*.openai.azure.com"]}}"#).unwrap();
        let p = &m.permissions;
        assert!(p.net_allows("api.deepl.com") && p.net_allows("API.DeepL.com"));
        assert!(!p.net_allows("deepl.com") && !p.net_allows("evil-api.deepl.com") && !p.net_allows("api.deepl.com.evil.net"));
        assert!(p.net_allows("my.openai.azure.com") && p.net_allows("a.b.openai.azure.com"));
        assert!(!p.net_allows("openai.azure.com") && !p.net_allows("xopenai.azure.com"));
    }

    #[test]
    fn net_from_settings_is_read() {
        let m = Manifest::parse(r#"{"id":"llm","version":"1.0.0","permissions":{"netFromSettings":["base_url"]}}"#).unwrap();
        assert_eq!(m.permissions.net_from_settings, vec!["base_url"]);
    }

    #[test]
    fn settings_are_read_with_their_secret_flag() {
        let m = Manifest::parse(r#"{"id":"ok","version":"1.0.0","settings":[{"key":"api_key","label":"API key","secret":true},{"key":"model","default":"gpt"}]}"#).unwrap();
        assert!(m.settings[0].secret && m.settings[0].label == "API key");
        assert_eq!((m.settings[1].label.as_str(), m.settings[1].default.as_str()), ("model", "gpt"));
    }

    #[test]
    fn rich_settings_are_read_with_their_kinds_and_defaults() {
        let m = Manifest::parse(
            r##"{"id":"rich","version":"1.0.0","settings":[
                {"type":"heading","label":"General"},
                {"key":"on","type":"toggle","label":"On","desc":"Does it","default":true},
                {"key":"mode","type":"select","label":"Mode","options":[{"value":"a","label":"A"},"b"]},
                {"key":"level","type":"slider","min":1,"max":5,"step":1,"default":3},
                {"key":"tint","type":"color","default":"#6078FE","showIf":{"key":"on","value":true}},
                {"key":"reset","type":"button","action":"reset","label":"Reset"}
            ]}"##,
        )
        .unwrap();
        let k: Vec<SettingKind> = m.settings.iter().map(|s| s.kind).collect();
        assert_eq!(k, [SettingKind::Heading, SettingKind::Toggle, SettingKind::Select, SettingKind::Slider, SettingKind::Color, SettingKind::Button]);
        assert_eq!(m.settings[1].default, "true");
        assert_eq!(m.settings[2].default, "a", "a select starts at its first option");
        assert_eq!(m.settings[2].options, vec![("a".into(), "A".into()), ("b".into(), "b".into())]);
        assert_eq!(m.settings[3].default, "3");
        assert_eq!(m.settings[4].show_if, Some(("on".into(), "true".into())));
        assert!(!SettingKind::Heading.stores() && SettingKind::Toggle.stores());
    }

    #[test]
    fn bad_settings_are_refused_with_the_reason() {
        let bad = |s: &str| Manifest::parse(&format!(r#"{{"id":"bad","version":"1.0.0","settings":[{s}]}}"#)).unwrap_err();
        assert!(bad(r#"{"key":"a","type":"dial"}"#).contains("unknown type"));
        assert!(bad(r#"{"key":"a","type":"select"}"#).contains("no options"));
        assert!(bad(r#"{"key":"a","type":"slider","min":5,"max":1}"#).contains("min must be less"));
        assert!(bad(r#"{"key":"a"},{"key":"a"}"#).contains("twice"));
    }

    #[test]
    fn texts_may_be_given_per_language() {
        let v: Value = serde_json::from_str(r#"{"en":"Mode","zh-CN":"模式"}"#).unwrap();
        assert_eq!(loc_in(&v, "en").as_deref(), Some("Mode"));
        assert_eq!(loc_in(&v, "zh-CN").as_deref(), Some("模式"));
        assert_eq!(loc_in(&v, "fr").as_deref(), Some("Mode"), "English is the fallback");
        assert_eq!(loc_in(&Value::String("x".into()), "zh-CN").as_deref(), Some("x"));

        let base: Value = serde_json::from_str(r#"{"en":"Mode","zh":"模式"}"#).unwrap();
        assert_eq!(loc_in(&base, "zh-TW").as_deref(), Some("模式"), "the base language serves a region");
    }
}
