//! Settings pages from plugins (docs/design.md, "Declarative settings pages"). A plugin folder may
//! hold a `page.txt` that describes a page of the settings window as data; the window draws it and
//! keeps the values in the plugin's `settings.txt`. A button starts a program of the plugin with the
//! values in its environment (`OXELIS_SETTING_<KEY>`). No plugin code runs in the window.
//!
//! One line per element, fields separated by `|`:
//!   page   | Title                                  the entry in the navigation (first line)
//!   head   | Section title
//!   text   | A paragraph
//!   toggle | key | Label | Description | on/off     a switch (the default is the last field)
//!   choice | key | Label | Description | default | a,b,c    one of several
//!   button | Label | Description | program args    runs the program in the plugin folder

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const MAX_PAGES: usize = 6;
const MAX_ITEMS: usize = 40;
const MAX_OPTIONS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Head(String),
    Text(String),
    Toggle { key: String, label: String, desc: String, default: bool },
    Choice { key: String, label: String, desc: String, default: String, options: Vec<String> },
    Button { label: String, desc: String, command: PathBuf, args: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    pub dir: PathBuf,
    pub items: Vec<Item>,
    /// The values the user chose, by key.
    pub values: HashMap<String, String>,
}

fn key_ok(k: &str) -> bool {
    !k.is_empty() && k.len() <= 32 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A program of the plugin folder only: no absolute path, no drive letter and no `..`, in either
/// separator. Checked by shape rather than by the host platform, because pages are written for the
/// Windows program and the tests also run on Linux.
fn program(cmd: &str) -> Option<&Path> {
    if cmd.starts_with('/') || cmd.starts_with('\\') || cmd.as_bytes().get(1) == Some(&b':') {
        return None;
    }
    if cmd.split(['/', '\\']).any(|part| part == "..") {
        return None;
    }
    Some(Path::new(cmd))
}

/// Reads a page description. Lines that cannot be understood are skipped; `Err` only when there is no title.
pub fn parse(text: &str, dir: &Path) -> Result<Page, String> {
    let mut title = None;
    let mut items = Vec::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('|').map(str::trim).collect();
        let field = |i: usize| f.get(i).copied().unwrap_or("").to_string();
        if items.len() >= MAX_ITEMS {
            break;
        }
        match f[0] {
            "page" if title.is_none() && !field(1).is_empty() => title = Some(field(1)),
            "head" if !field(1).is_empty() => items.push(Item::Head(field(1))),
            "text" if !field(1).is_empty() => items.push(Item::Text(field(1))),
            "toggle" if key_ok(&field(1)) && !field(2).is_empty() => {
                items.push(Item::Toggle { key: field(1), label: field(2), desc: field(3), default: matches!(field(4).as_str(), "on" | "1" | "true") });
            }
            "choice" if key_ok(&field(1)) && !field(2).is_empty() => {
                let options: Vec<String> = field(5).split(',').map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).take(MAX_OPTIONS).collect();
                if options.len() >= 2 {
                    let default = if options.contains(&field(4)) { field(4) } else { options[0].clone() };
                    items.push(Item::Choice { key: field(1), label: field(2), desc: field(3), default, options });
                }
            }
            "button" if !field(1).is_empty() => {
                let cmdline = field(3);
                let mut words = cmdline.split_whitespace().map(str::to_string);
                let Some(cmd) = words.next() else { continue };
                let Some(path) = program(&cmd) else { continue }; // a program of the plugin folder only
                items.push(Item::Button { label: field(1), desc: field(2), command: dir.join(path), args: words.collect() });
            }
            _ => {}
        }
    }
    Ok(Page { title: title.ok_or("page title is missing")?, dir: dir.to_path_buf(), items, values: HashMap::new() })
}

impl Page {
    /// The value of a switch or a choice: what the user chose, else the default.
    pub fn value(&self, item: &Item) -> String {
        match item {
            Item::Toggle { key, default, .. } => self.values.get(key).cloned().unwrap_or_else(|| if *default { "on" } else { "off" }.into()),
            Item::Choice { key, default, options, .. } => self.values.get(key).filter(|v| options.contains(v)).cloned().unwrap_or_else(|| default.clone()),
            _ => String::new(),
        }
    }

    pub fn set(&mut self, key: &str, value: &str) {
        // the file holds every setting of the page, so a program that reads it sees the defaults too
        for item in &self.items {
            if let Item::Toggle { key: k, .. } | Item::Choice { key: k, .. } = item {
                let v = self.value(item);
                self.values.entry(k.clone()).or_insert(v);
            }
        }
        self.values.insert(key.to_string(), value.to_string());
        let _ = std::fs::write(self.dir.join("settings.txt"), self.values_text());
    }

    fn values_text(&self) -> String {
        let mut keys: Vec<_> = self.values.iter().collect();
        keys.sort();
        keys.iter().map(|(k, v)| format!("{k} = {v}\n")).collect()
    }

    /// `OXELIS_SETTING_<KEY>=value` for every setting of the page, defaults included.
    pub fn env(&self) -> Vec<(String, String)> {
        self.items
            .iter()
            .filter_map(|i| match i {
                Item::Toggle { key, .. } | Item::Choice { key, .. } => Some((format!("OXELIS_SETTING_{}", key.to_ascii_uppercase()), self.value(i))),
                _ => None,
            })
            .collect()
    }
}

/// The saved values of a plugin folder.
fn read_values(dir: &Path) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Ok(text) = std::fs::read_to_string(dir.join("settings.txt")) {
        for l in text.lines() {
            if let Some((k, v)) = l.split_once('=') {
                m.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    m
}

/// The pages of the plugin folders under `root`, in folder order.
pub fn load(root: &Path) -> Vec<Page> {
    let Ok(read) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = read.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    let mut out = Vec::new();
    for d in dirs {
        if !oxelis_ipc::config::plugin_enabled(&d) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(d.join("page.txt")) else { continue };
        if let Ok(mut p) = parse(&text, &d) {
            p.values = read_values(&d);
            out.push(p);
        }
        if out.len() == MAX_PAGES {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "C:/plugins/demo";

    const SAMPLE: &str = "# demo\npage | Demo\nhead | Options\ntext | Some words\ntoggle | auto | Run at once | After capture | on\nchoice | lang | Language | Of the answer | zh | en, zh ,fr\nbutton | Try it | Runs the tool | run.exe --fast\n";

    #[test]
    fn a_page_is_read_line_by_line() {
        let p = parse(SAMPLE, Path::new(DIR)).unwrap();
        assert_eq!(p.title, "Demo");
        assert_eq!(p.items.len(), 5);
        assert_eq!(p.items[2], Item::Toggle { key: "auto".into(), label: "Run at once".into(), desc: "After capture".into(), default: true });
        let Item::Choice { options, default, .. } = &p.items[3] else { panic!() };
        assert_eq!(options, &["en", "zh", "fr"]);
        assert_eq!(default, "zh");
        let Item::Button { command, args, .. } = &p.items[4] else { panic!() };
        assert_eq!(command, &Path::new(DIR).join("run.exe"));
        assert_eq!(args, &["--fast"]);
    }

    #[test]
    fn bad_lines_are_skipped_and_a_title_is_required() {
        let p = parse("page | P\ntoggle | bad key | L\nchoice | k | L | d | a | only\nbutton | B | d | ..\\evil.exe\nbutton | B | d | C:\\x.exe\nbutton | B | d | /abs/evil\nbutton | B | d | C:relative.exe\nwhat | ever", Path::new(DIR)).unwrap();
        assert!(p.items.is_empty(), "{:?}", p.items);
        assert!(parse("head | no title", Path::new(DIR)).is_err());
    }

    #[test]
    fn values_default_until_chosen_and_become_the_environment() {
        let mut p = parse(SAMPLE, Path::new(DIR)).unwrap();
        let env = |p: &Page| p.env();
        assert_eq!(env(&p), [("OXELIS_SETTING_AUTO".to_string(), "on".to_string()), ("OXELIS_SETTING_LANG".to_string(), "zh".to_string())]);
        p.values.insert("auto".into(), "off".into());
        p.values.insert("lang".into(), "klingon".into()); // not an option: the default stays
        assert_eq!(env(&p)[0].1, "off");
        assert_eq!(env(&p)[1].1, "zh");
    }

    #[test]
    fn values_are_saved_in_the_plugin_folder_and_read_back() {
        let root = std::env::temp_dir().join(format!("oxelis-pages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("none")).unwrap();
        std::fs::write(root.join("a").join("page.txt"), SAMPLE).unwrap();
        let mut pages = load(&root);
        assert_eq!(pages.len(), 1);
        pages[0].set("lang", "fr");
        assert_eq!(load(&root)[0].value(&pages[0].items[3]), "fr");
        assert!(load(&root.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
