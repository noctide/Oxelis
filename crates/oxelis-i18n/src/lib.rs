//! Interface languages (docs/design.md 30.20). Every text the user sees is looked up by a key in a
//! catalog. Two catalogs are built in (`en`, the fallback, and `zh-CN`); further languages are
//! language-pack plugins that bring a catalog of their own. A key missing from the chosen language
//! falls back to English, and a key missing there is shown as it is, so that a gap is visible and
//! never blank.
//!
//! The crate has no dependencies besides the Windows locale call, so the resident daemon can use it.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;

/// Catalog format, one entry per line: `key = value`. `#` starts a comment line. In values `\n` is
/// a line break, `\s` a space (to keep leading or trailing spaces) and `\\` a backslash.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    entries: HashMap<String, String>,
}

impl Catalog {
    pub fn parse(text: &str) -> Catalog {
        let mut entries = HashMap::new();
        for line in text.lines() {
            let line = line.trim_start_matches('\u{feff}');
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            entries.insert(key.trim().to_string(), unescape(value.trim_matches(|c| c == ' ' || c == '\t' || c == '\r')));
        }
        Catalog { entries }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('s') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

pub const EN: &str = include_str!("../locales/en.lang");
pub const ZH_CN: &str = include_str!("../locales/zh-CN.lang");

/// A language supplied by a plugin.
#[derive(Clone, Debug)]
pub struct Pack {
    /// BCP 47 code such as `ja` or `pt-BR`.
    pub code: String,
    pub text: String,
}

struct Active {
    code: String,
    chosen: Catalog,
    english: Catalog,
}

static ACTIVE: OnceLock<Active> = OnceLock::new();

/// The language that serves `requested` (a locale name such as `zh-CN`, `zh_TW`, `ja-JP`) among
/// `available` codes: the same code, else the same language (`ja-JP` -> `ja`, `pt` -> `pt-BR`), else none.
pub fn choose(requested: &str, available: &[&str]) -> Option<String> {
    let norm = |s: &str| s.replace('_', "-").to_ascii_lowercase();
    let req = norm(requested);
    if let Some(a) = available.iter().find(|a| norm(a) == req) {
        return Some(a.to_string());
    }
    let lang = req.split('-').next().unwrap_or("");
    // Chinese variants: traditional scripts and regions must not be served by Simplified
    if lang == "zh" {
        let traditional = req.contains("hant") || req.ends_with("-tw") || req.ends_with("-hk") || req.ends_with("-mo");
        return available.iter().find(|a| {
            let a = norm(a);
            a.starts_with("zh") && (a.contains("hant") || a.ends_with("-tw") || a.ends_with("-hk")) == traditional
        }).map(|a| a.to_string());
    }
    available.iter().find(|a| norm(a) == lang).or_else(|| available.iter().find(|a| norm(a).split('-').next() == Some(lang))).map(|a| a.to_string())
}

/// Selects the interface language once per process. `requested` is `OXELIS_LANG` or the system
/// language; `packs` are the installed language-pack plugins. Returns the code in use.
pub fn init(requested: &str, packs: &[Pack]) -> String {
    let mut codes: Vec<&str> = vec!["en", "zh-CN"];
    codes.extend(packs.iter().map(|p| p.code.as_str()));
    let code = choose(requested, &codes).unwrap_or_else(|| "en".to_string());
    let text = packs.iter().find(|p| p.code == code).map(|p| p.text.as_str()).unwrap_or(if code == "zh-CN" { ZH_CN } else { EN });
    let active = Active { code: code.clone(), chosen: Catalog::parse(text), english: Catalog::parse(EN) };
    let _ = ACTIVE.set(active);
    current()
}

/// The language in use (initialising from the environment and the system when nobody did).
pub fn current() -> String {
    active().code.clone()
}

fn active() -> &'static Active {
    ACTIVE.get_or_init(|| {
        let requested = std::env::var("OXELIS_LANG").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(system_language);
        let code = choose(&requested, &["en", "zh-CN"]).unwrap_or_else(|| "en".to_string());
        Active { chosen: Catalog::parse(if code == "zh-CN" { ZH_CN } else { EN }), english: Catalog::parse(EN), code }
    })
}

/// The text for `key`.
pub fn t(key: &str) -> String {
    let a = active();
    a.chosen.get(key).or_else(|| a.english.get(key)).map(str::to_string).unwrap_or_else(|| key.to_string())
}

/// The text for `key` with `{0}`, `{1}`... replaced by `args`.
pub fn tf(key: &str, args: &[&dyn Display]) -> String {
    fill(&t(key), args)
}

/// Replaces `{0}`, `{1}`... in `template`. Placeholders without an argument stay as they are.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}').and_then(|j| after[..j].parse::<usize>().ok().map(|n| (n, j))) {
            Some((n, j)) if n < args.len() => {
                out.push_str(&args[n].to_string());
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text for `key` with Windows line breaks, for edit controls and message boxes.
pub fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// The user's interface language from the system, e.g. `zh-CN`; `en` when it cannot be read.
pub fn system_language() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut buf = [0u16; 85];
        // SAFETY: the buffer is 85 UTF-16 units, the documented maximum (LOCALE_NAME_MAX_LENGTH)
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 1 {
            return String::from_utf16_lossy(&buf[..n as usize - 1]);
        }
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.split('.').next().unwrap_or("").to_string();
            if !v.is_empty() && v != "C" && v != "POSIX" {
                return v;
            }
        }
    }
    "en".to_string()
}

/// The language code to translate into by default: the interface language, as a translation code.
pub fn default_target_language() -> String {
    let code = current();
    match code.as_str() {
        "zh-CN" => "zh-CN".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn catalogs_parse_comments_escapes_and_bom() {
        let c = Catalog::parse("\u{feff}# a comment\n\none = First\\nSecond\ntwo=\\s\\s· indented\nthree = a \\\\ b\nbroken line\nfour = x = y\r\n");
        assert_eq!(c.get("one"), Some("First\nSecond"));
        assert_eq!(c.get("two"), Some("  · indented"));
        assert_eq!(c.get("three"), Some("a \\ b"));
        assert_eq!(c.get("four"), Some("x = y"));
        assert_eq!(c.len(), 4);
    }

    #[test]
    fn placeholders_are_numbered_and_unknown_ones_stay() {
        assert_eq!(fill("{0} of {1}: {0}", &[&"a", &2]), "a of 2: a");
        assert_eq!(fill("{2} {x} {", &[&1]), "{2} {x} {");
        assert_eq!(fill("no placeholders", &[&1]), "no placeholders");
        assert_eq!(crlf("a\nb\r\nc"), "a\r\nb\r\nc");
    }

    #[test]
    fn the_language_is_chosen_by_code_then_by_language() {
        let av = ["en", "zh-CN", "ja", "pt-BR", "zh-TW"];
        assert_eq!(choose("zh-CN", &av).as_deref(), Some("zh-CN"));
        assert_eq!(choose("zh_cn", &av).as_deref(), Some("zh-CN"));
        assert_eq!(choose("ja-JP", &av).as_deref(), Some("ja"));
        assert_eq!(choose("pt", &av).as_deref(), Some("pt-BR"));
        assert_eq!(choose("pt-PT", &av).as_deref(), Some("pt-BR"));
        assert_eq!(choose("en-GB", &av).as_deref(), Some("en"));
        assert_eq!(choose("fr-FR", &av), None);
        // traditional Chinese is never served by the simplified catalog
        assert_eq!(choose("zh-Hant-TW", &av).as_deref(), Some("zh-TW"));
        assert_eq!(choose("zh-HK", &av).as_deref(), Some("zh-TW"));
        assert_eq!(choose("zh-TW", &["en", "zh-CN"]), None);
        assert_eq!(choose("zh-Hans-CN", &av).as_deref(), Some("zh-CN"));
        assert_eq!(choose("zh-SG", &["en", "zh-CN"]).as_deref(), Some("zh-CN"));
    }

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(i) = rest.find('{') {
            if let Some(j) = rest[i..].find('}') {
                out.insert(rest[i..i + j + 1].to_string());
                rest = &rest[i + j + 1..];
            } else {
                break;
            }
        }
        out
    }

    #[test]
    fn the_built_in_catalogs_agree_with_english() {
        let (en, zh) = (Catalog::parse(EN), Catalog::parse(ZH_CN));
        let en_keys: BTreeSet<&str> = en.keys().collect();
        let zh_keys: BTreeSet<&str> = zh.keys().collect();
        assert_eq!(en_keys.difference(&zh_keys).collect::<Vec<_>>(), Vec::<&&str>::new(), "missing in zh-CN");
        assert_eq!(zh_keys.difference(&en_keys).collect::<Vec<_>>(), Vec::<&&str>::new(), "missing in en");
        for k in en.keys() {
            assert_eq!(placeholders(en.get(k).unwrap()), placeholders(zh.get(k).unwrap()), "placeholders of {k} differ");
            assert!(!en.get(k).unwrap().chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "English text of {k} contains Chinese");
        }
    }

    /// Every key used in the source exists in the English catalog, so no screen shows a raw key.
    #[test]
    fn every_key_used_in_the_source_exists() {
        let en = Catalog::parse(EN);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut used = BTreeSet::new();
        fn walk(dir: &std::path::Path, used: &mut BTreeSet<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, used);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.to_string_lossy().contains("oxelis-i18n") {
                    let text = std::fs::read_to_string(&p).unwrap_or_default();
                    // every string literal that starts with one of the key namespaces is a key
                    for ns in ["tb.", "opt.", "ov.", "trn.", "tray.", "mgr."] {
                        let needle = format!("\"{ns}");
                        let mut rest = text.as_str();
                        while let Some(i) = rest.find(&needle) {
                            let after = &rest[i + 1..];
                            if let Some(j) = after.find('"') {
                                let k = &after[..j];
                                if k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_') {
                                    used.insert(k.to_string());
                                }
                            }
                            rest = after;
                        }
                    }
                }
            }
        }
        walk(&root, &mut used);
        let missing: Vec<&String> = used.iter().filter(|k| en.get(k).is_none()).collect();
        assert!(missing.is_empty(), "keys used in the source but missing from en.lang: {missing:?}");
    }

    #[test]
    fn lookups_fall_back_to_english_and_then_to_the_key() {
        let packs = [Pack { code: "xx".into(), text: "only.here = Only\n".into() }];
        let code = init("xx", &packs);
        assert_eq!(code, "xx");
        assert_eq!(t("only.here"), "Only");
        // a key the pack lacks is served by English, and an unknown key shows itself
        assert_eq!(t("no.such.key"), "no.such.key");
        assert_eq!(tf("no.such.key", &[&1]), "no.such.key");
    }

    #[test]
    fn the_shortcut_lists_have_one_row_per_line_with_a_tab() {
        for key in ["ov.help.edit", "ov.help.pick", "ov.help.result"] {
            for code in ["en", "zh-CN"] {
                let text = Catalog::parse(if code == "en" { include_str!("../locales/en.lang") } else { include_str!("../locales/zh-CN.lang") }).get(key).unwrap().to_string();
                let rows: Vec<&str> = text.lines().collect();
                assert!(rows.len() >= 4, "{key} {code}: {rows:?}");
                // a row without a tab is a heading; the first row is always one
                assert!(!rows[0].contains('\t') && rows.iter().filter(|r| r.contains('\t')).count() >= 3, "{key} {code}: {rows:?}");
            }
        }
    }
}
