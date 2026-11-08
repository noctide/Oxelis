//! The README of a catalog plugin, for the detail page of the plugin manager: a small Markdown reader
//! (headings, paragraphs, lists, quotes, code blocks, images, links; no full CommonMark), and the rules
//! for where a plugin's README and pictures live in the meadow repository.
//!
//! Convention (see the handover note): `plugins/<id>/README.md` (or `README.<lang>.md` for one
//! interface language, e.g. `README.zh-CN.md`) next to the plugin; pictures in `plugins/<id>/previews/`
//! (`1.png`, `2.png` ... shown when the README names none) or anywhere below the plugin folder, named by
//! relative path in the README. Absolute `https://` picture addresses are allowed.

/// One block of a README.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, String),
    /// A paragraph, a table row or a quote line, with the links it holds as (label, address).
    Para(String, Vec<(String, String)>),
    Item(usize, String, Vec<(String, String)>),
    Quote(String, Vec<(String, String)>),
    Code(String),
    Image { alt: String, src: String },
    Rule,
}

pub const MAX_README: usize = 256 * 1024;
pub const MAX_IMAGE: usize = 3 * 1024 * 1024;
/// Pictures shown from one README at most.
pub const MAX_IMAGES: usize = 12;

/// Plain text of an inline run: emphasis and code marks dropped, links reduced to their label (and
/// collected), HTML tags dropped.
fn inline(s: &str) -> (String, Vec<(String, String)>) {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut links = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '[' {
            // [label](url)
            if let Some(close) = chars[i + 1..].iter().position(|&x| x == ']').map(|p| p + i + 1) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close + 2..].iter().position(|&x| x == ')').map(|p| p + close + 2) {
                        let label: String = chars[i + 1..close].iter().collect();
                        let url: String = chars[close + 2..end].iter().collect();
                        let url = url.split_whitespace().next().unwrap_or("").to_string();
                        let (label, _) = inline(&label);
                        let label = if label.is_empty() { url.clone() } else { label };
                        out.push_str(&label);
                        if !url.is_empty() {
                            links.push((label, url));
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        if c == '<' {
            if let Some(end) = chars[i..].iter().position(|&x| x == '>') {
                let tag: String = chars[i + 1..i + end].iter().collect();
                if tag.chars().next().is_some_and(|f| f.is_ascii_alphabetic() || f == '/') {
                    if tag.starts_with("br") {
                        out.push(' ');
                    }
                    i += end + 1;
                    continue;
                }
            }
        }
        if c == '*' || c == '`' || (c == '_' && chars.get(i + 1) == Some(&'_')) {
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    (out.split_whitespace().collect::<Vec<_>>().join(" "), links)
}

/// `![alt](src)` alone on a line, or an `<img src="..." alt="...">` tag alone on a line.
fn image_line(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix("![") {
        let close = rest.find(']')?;
        let after = rest[close + 1..].strip_prefix('(')?;
        let end = after.find(')')?;
        if after[end + 1..].trim().is_empty() {
            let src = after[..end].split_whitespace().next()?.to_string();
            return Some((rest[..close].to_string(), src));
        }
        return None;
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("<img ") && t.ends_with('>') {
        let attr = |name: &str| -> Option<String> {
            let at = lower.find(&format!("{name}=\""))? + name.len() + 2;
            let len = t[at..].find('"')?;
            Some(t[at..at + len].to_string())
        };
        return Some((attr("alt").unwrap_or_default(), attr("src")?));
    }
    None
}

fn is_rule(t: &str) -> bool {
    let t: String = t.split_whitespace().collect();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

/// The list marker of a line: (indent, rest).
fn list_item(line: &str) -> Option<(usize, &str)> {
    let indent = line.len() - line.trim_start().len();
    let t = line.trim_start();
    for m in ["- ", "* ", "+ "] {
        if let Some(r) = t.strip_prefix(m) {
            return Some((indent / 2, r));
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits < 4 {
        if let Some(r) = t[digits..].strip_prefix(". ").or_else(|| t[digits..].strip_prefix(") ")) {
            return Some((indent / 2, r));
        }
    }
    None
}

pub fn parse(md: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut code: Option<String> = None;
    let flush = |para: &mut Vec<String>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            let (t, l) = inline(&para.join(" "));
            if !t.is_empty() {
                out.push(Block::Para(t, l));
            }
            para.clear();
        }
    };
    for raw in md.replace("\r\n", "\n").lines() {
        if let Some(buf) = code.as_mut() {
            if raw.trim_start().starts_with("```") || raw.trim_start().starts_with("~~~") {
                out.push(Block::Code(code.take().unwrap_or_default().trim_end().to_string()));
            } else {
                buf.push_str(raw);
                buf.push('\n');
            }
            continue;
        }
        let t = raw.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            flush(&mut para, &mut out);
            code = Some(String::new());
        } else if t.is_empty() || t.starts_with("<!--") {
            flush(&mut para, &mut out);
        } else if let Some((alt, src)) = image_line(t) {
            flush(&mut para, &mut out);
            out.push(Block::Image { alt, src });
        } else if t.starts_with('#') {
            let level = t.chars().take_while(|&c| c == '#').count();
            if level <= 6 && t[level..].starts_with(' ') {
                flush(&mut para, &mut out);
                let (text, _) = inline(t[level..].trim().trim_end_matches('#'));
                out.push(Block::Heading(level as u8, text));
            } else {
                para.push(t.to_string());
            }
        } else if is_rule(t) {
            flush(&mut para, &mut out);
            out.push(Block::Rule);
        } else if let Some(q) = t.strip_prefix('>') {
            flush(&mut para, &mut out);
            let (text, l) = inline(q);
            if !text.is_empty() {
                out.push(Block::Quote(text, l));
            }
        } else if let Some((lvl, rest)) = list_item(raw) {
            flush(&mut para, &mut out);
            let rest = rest.trim_start_matches("[ ] ").trim_start_matches("[x] ");
            let (text, l) = inline(rest);
            out.push(Block::Item(lvl.min(3), text, l));
        } else if t.starts_with('|') {
            flush(&mut para, &mut out);
            let cells: Vec<&str> = t.trim_matches('|').split('|').map(str::trim).collect();
            if cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))) {
                continue;
            }
            let (text, l) = inline(&cells.join("  ·  "));
            out.push(Block::Para(text, l));
        } else {
            para.push(t.to_string());
        }
    }
    if let Some(buf) = code {
        out.push(Block::Code(buf.trim_end().to_string()));
    }
    flush(&mut para, &mut out);
    out
}

/// May this address be opened from the manager? Only web addresses.
pub fn safe_link(url: &str) -> bool {
    url.starts_with("https://") && !url.chars().any(|c| c.is_control() || c == ' ')
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')) && !id.starts_with('.')
}

/// The folder (with a trailing `/`) of a plugin in the repository the catalog index lives in:
/// `<folder of the index>/plugins/<id>/`.
pub fn plugin_base(index_url: &str, id: &str) -> Option<String> {
    if !valid_id(id) || !index_url.starts_with("https://") {
        return None;
    }
    let cut = index_url.split(['?', '#']).next()?.rfind('/')?;
    Some(format!("{}/plugins/{id}/", &index_url[..cut]))
}

/// Candidate README addresses, best first: the interface language's, its base language's, the plain one.
pub fn readme_urls(base: &str, lang: &str) -> Vec<String> {
    let mut v = Vec::new();
    let valid = |l: &str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if valid(lang) {
        v.push(format!("{base}README.{lang}.md"));
        if let Some(b) = lang.split('-').next().filter(|b| *b != lang && valid(b)) {
            v.push(format!("{base}README.{b}.md"));
        }
    }
    v.push(format!("{base}README.md"));
    v
}

/// The address of a README picture: a relative path below the plugin folder, or an absolute https one.
/// Anything climbing out of the folder, with a scheme other than https, or with odd characters is refused.
pub fn image_url(base: &str, src: &str) -> Option<String> {
    let src = src.trim();
    if src.starts_with("https://") {
        return (!src.chars().any(|c| c.is_control() || c == ' ')).then(|| src.to_string());
    }
    if src.contains("://") || src.starts_with("//") || src.starts_with('/') || src.contains('\\') || src.contains(':') || src.contains('?') || src.contains('#') {
        return None;
    }
    let src = src.strip_prefix("./").unwrap_or(src);
    if src.is_empty() || src.split('/').any(|p| p.is_empty() || p == ".." || p == ".") || src.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    Some(format!("{base}{src}"))
}

/// Pictures tried when the README names none: `previews/1.png` ... (a missing one ends the search).
pub fn preview_urls(base: &str) -> Vec<String> {
    (1..=6).map(|n| format!("{base}previews/{n}.png")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_common_blocks() {
        let md = "# Title\n\nSome **bold** text with a [link](https://example.com/a) and `code`.\nSecond line.\n\n- one\n  - nested\n1. first\n\n> quoted\n\n```\nlet x = 1;\n```\n\n![shot](previews/1.png)\n\n---\n";
        let b = parse(md);
        assert_eq!(b[0], Block::Heading(1, "Title".into()));
        assert_eq!(b[1], Block::Para("Some bold text with a link and code. Second line.".into(), vec![("link".into(), "https://example.com/a".into())]));
        assert_eq!(b[2], Block::Item(0, "one".into(), vec![]));
        assert_eq!(b[3], Block::Item(1, "nested".into(), vec![]));
        assert_eq!(b[4], Block::Item(0, "first".into(), vec![]));
        assert_eq!(b[5], Block::Quote("quoted".into(), vec![]));
        assert_eq!(b[6], Block::Code("let x = 1;".into()));
        assert_eq!(b[7], Block::Image { alt: "shot".into(), src: "previews/1.png".into() });
        assert_eq!(b[8], Block::Rule);
    }

    #[test]
    fn tables_and_html() {
        let b = parse("| a | b |\n|---|---|\n| 1 | 2 |\n\n<img src=\"p/x.jpg\" alt=\"X\">\n\n<p>hi<br>there</p>\n");
        assert_eq!(b[0], Block::Para("a · b".into(), vec![]));
        assert_eq!(b[1], Block::Para("1 · 2".into(), vec![]));
        assert_eq!(b[2], Block::Image { alt: "X".into(), src: "p/x.jpg".into() });
        assert_eq!(b[3], Block::Para("hi there".into(), vec![]));
    }

    #[test]
    fn image_addresses() {
        let base = plugin_base("https://raw.githubusercontent.com/noctide/oxelis-meadow/main/index.json", "text-tools").unwrap();
        assert_eq!(base, "https://raw.githubusercontent.com/noctide/oxelis-meadow/main/plugins/text-tools/");
        assert_eq!(image_url(&base, "previews/1.png").unwrap(), format!("{base}previews/1.png"));
        assert_eq!(image_url(&base, "./a/b.jpg").unwrap(), format!("{base}a/b.jpg"));
        assert!(image_url(&base, "../x.png").is_none());
        assert!(image_url(&base, "a/../../x.png").is_none());
        assert!(image_url(&base, "http://x/y.png").is_none());
        assert!(image_url(&base, "file:///c:/y.png").is_none());
        assert!(image_url(&base, "C:\\y.png").is_none());
        assert!(image_url(&base, "/etc/x").is_none());
        assert_eq!(image_url(&base, "https://example.com/y.png").unwrap(), "https://example.com/y.png");
        assert!(plugin_base("https://x/index.json", "../etc").is_none());
        assert!(plugin_base("http://x/index.json", "ab").is_none());
    }

    #[test]
    fn readme_candidates() {
        let u = readme_urls("https://h/p/", "zh-CN");
        assert_eq!(u, vec!["https://h/p/README.zh-CN.md", "https://h/p/README.zh.md", "https://h/p/README.md"]);
        assert_eq!(readme_urls("https://h/p/", "en"), vec!["https://h/p/README.en.md", "https://h/p/README.md"]);
    }

    #[test]
    fn links_are_web_only() {
        assert!(safe_link("https://example.com/x"));
        assert!(!safe_link("http://example.com"));
        assert!(!safe_link("file:///c:/windows/system32/calc.exe"));
        assert!(!safe_link("javascript:alert(1)"));
    }
}
