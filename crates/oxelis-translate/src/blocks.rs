//! Cutting laid-out text into logical blocks (docs/design.md 14.4): the pieces that are translated
//! as one unit, and the pieces that are not translated at all.

use crate::text::{already_in, cells, take_cells, ICON};

/// What kind of text a block holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Ordinary text: a paragraph, a list item, a menu entry.
    Prose,
    /// The comment of a line of code (`// ...`); the code itself is never translated.
    Comment,
}

/// One unit of translation.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    /// First grid line the block occupies and how many it spans.
    pub first_line: usize,
    pub lines: usize,
    /// Cell where the text starts (after a bullet or comment marker).
    pub col: usize,
    /// Width in cells of the widest original line of the block; the translation is wrapped to it.
    pub width: usize,
    /// A list bullet or comment marker, written in front of the first line of the translation.
    pub prefix: String,
    /// The text to translate (wrapped lines joined, icon placeholders removed).
    pub text: String,
    /// False for text that must stay as it is: already in the target language, shortcuts, symbols.
    pub translate: bool,
}

/// A piece of one line: separated from its neighbours by at least three spaces.
#[derive(Clone, Debug)]
struct Run {
    kind: Kind,
    line: usize,
    col: usize,
    end: usize,
    prefix: String,
    text: String,
}

/// Is this line source code (so that only its comment is looked at)?
pub fn is_code_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t.starts_with("//") && !t.contains(';') {
        return false;
    }
    let marks = ["{", "}", ";", "=", "(", ")", "->", "=>", "::", "&&", "||", "==", "!="];
    let n = marks.iter().filter(|m| t.contains(**m)).count();
    const STARTS: [&str; 14] = ["var ", "let ", "const ", "fn ", "pub ", "public ", "private ", "return ", "if (", "for (", "while (", "#include", "using ", "import "];
    if STARTS.iter().any(|k| t.starts_with(k)) {
        return true;
    }
    let head = t.split("//").next().unwrap_or(t);
    t.ends_with(';')
        || t.ends_with('{')
        || t.ends_with('}')
        || t == "{"
        || t == "}"
        || (head.contains(';') && (head.contains('=') || head.contains('(')))
        || (n >= 3 && t.is_ascii())
}

/// Byte position of a `//` that starts a comment (not the one of `https://`).
fn comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    while i + 1 < bytes.len() {
        match bytes[i] {
            b'"' => in_string = !in_string,
            b'/' if !in_string && bytes[i + 1] == b'/' && (i == 0 || bytes[i - 1] != b':') => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Cuts a list bullet or number off the front of a text: `("• ", rest)`.
fn strip_bullet(text: &str) -> (String, &str) {
    let Some(first) = text.chars().next() else { return (String::new(), text) };
    let after = &text[first.len_utf8()..];
    // dots and dashes need a space after them (`-x` is no bullet); real bullet glyphs do not
    let glyph = matches!(first, '•' | '▪' | '○' | '●' | '·');
    let ascii_marker = matches!(first, '-' | '*' | '–');
    if (glyph && !after.is_empty()) || (ascii_marker && after.starts_with(' ')) {
        let rest = after.trim_start();
        if !rest.is_empty() {
            return (text[..text.len() - rest.len()].to_string(), rest);
        }
    }
    if first.is_ascii_digit() {
        let digits = text.chars().take_while(|c| c.is_ascii_digit()).count();
        if let Some(stripped) = text[digits..].strip_prefix(['.', ')']) {
            if stripped.starts_with(' ') {
                let rest = stripped.trim_start();
                return (text[..text.len() - rest.len()].to_string(), rest);
            }
        }
    }
    (String::new(), text)
}

/// Cell column of the byte offset `at` of `line`.
fn col_of(line: &str, at: usize) -> usize {
    cells(&line[..at])
}

fn runs_of(lines: &[String]) -> Vec<Run> {
    let mut runs = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        // a whole line of comment
        if let Some(rest) = trimmed.strip_prefix("//") {
            if !is_code_line(line) {
                let rest_trimmed = rest.trim_start_matches(['/', '!']).trim_start();
                let at = line.len() - rest_trimmed.len();
                let col = col_of(line, at);
                let text = rest_trimmed.trim_end().to_string();
                if !text.is_empty() {
                    let prefix = line[line.len() - trimmed.len()..at].to_string();
                    runs.push(Run { kind: Kind::Comment, line: i, col, end: col + cells(&text), prefix: prefix.trim_start().to_string(), text });
                }
                continue;
            }
        }
        if is_code_line(line) {
            if let Some(k) = comment_start(line) {
                let after = &line[k + 2..];
                let body = after.trim_start_matches(['/', '!']).trim_start();
                let at = line.len() - body.len();
                let text = body.trim_end().to_string();
                if !text.is_empty() {
                    let col = col_of(line, at);
                    runs.push(Run { kind: Kind::Comment, line: i, col, end: col + cells(&text), prefix: "// ".to_string(), text });
                }
            }
            continue;
        }
        // prose: pieces separated by three or more spaces are columns
        let mut start = 0;
        let bytes = line.as_bytes();
        let mut pieces: Vec<(usize, usize)> = Vec::new();
        let mut i_b = 0;
        let mut spaces = 0;
        let mut piece_start: Option<usize> = None;
        let mut piece_end = 0;
        while i_b < bytes.len() {
            if bytes[i_b] == b' ' {
                spaces += 1;
                if spaces == 3 {
                    if let Some(s) = piece_start.take() {
                        pieces.push((s, piece_end));
                    }
                }
            } else {
                spaces = 0;
                if piece_start.is_none() {
                    piece_start = Some(i_b);
                }
                piece_end = i_b + 1;
            }
            i_b += 1;
        }
        if let Some(s) = piece_start {
            pieces.push((s, piece_end));
        }
        let _ = &mut start;
        for (s, mut e) in pieces {
            // `piece_end` counts bytes; move to the end of the last character
            while e < line.len() && !line.is_char_boundary(e) {
                e += 1;
            }
            let mut s2 = s;
            while s2 > 0 && !line.is_char_boundary(s2) {
                s2 -= 1;
            }
            let mut piece = &line[s2..e];
            // a picture in front of the text (a menu icon) is not part of it
            while let Some(rest) = piece.strip_prefix(ICON) {
                piece = rest.trim_start();
            }
            let s2 = e - piece.len();
            let (prefix, body) = strip_bullet(piece);
            let at = s2 + (piece.len() - body.len());
            let col = col_of(line, at);
            let mut text = body.trim().to_string();
            // a shortcut at the end of the run ("Delete browsing data... Ctrl+Shift+Del") is not text
            if let Some(k) = text.rfind(' ') {
                if is_shortcut(&text[k + 1..]) {
                    text.truncate(k);
                    text = text.trim_end().to_string();
                }
            }
            if text.is_empty() {
                continue;
            }
            runs.push(Run { kind: Kind::Prose, line: i, col, end: col + cells(&text), prefix, text });
        }
    }
    runs
}

fn ends_a_sentence(text: &str) -> bool {
    text.trim_end().ends_with(['.', '。', '!', '?', '！', '？', ':', '：', ';', '；'])
}

fn join_text(a: &str, b: &str) -> String {
    let wide = |c: Option<char>| c.is_some_and(|c| (c as u32) >= 0x2E80);
    if wide(a.chars().last()) && wide(b.chars().next()) {
        format!("{a}{b}")
    } else {
        format!("{a} {b}")
    }
}

const SHORTCUT_KEYS: [&str; 10] = ["ctrl", "alt", "shift", "win", "cmd", "fn", "esc", "tab", "enter", "del"];

fn is_shortcut(text: &str) -> bool {
    // an OCR speck ("Ctrl+P·") after or before the keys does not change what it is
    let t = text.trim().trim_matches(|c: char| !c.is_alphanumeric());
    if t.contains(' ') && !t.contains('+') {
        return false;
    }
    let parts: Vec<&str> = t.split('+').collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            let p = p.trim().to_ascii_lowercase();
            SHORTCUT_KEYS.contains(&p.as_str()) || (p.len() == 1 && p.chars().all(|c| c.is_ascii_alphanumeric())) || (p.starts_with('f') && p[1..].parse::<u8>().is_ok())
        })
}

fn worth_translating(text: &str, target: &str) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    letters >= 2 && !is_shortcut(text) && !already_in(text, target)
}

/// Cuts `lines` (the text grid of the OCR result) into blocks, in reading order of their first line.
pub fn split(lines: &[String], target: &str) -> Vec<Block> {
    let mut runs = runs_of(lines);
    // Source code, even when some of its lines are too short to be recognized as code on their own
    // (`var ring = new D2D1_ELLIPSE`, `point = center,`): where a good part of the lines is code,
    // only the comments are translated.
    let non_empty = lines.iter().filter(|l| !l.trim().is_empty()).count();
    let code = lines.iter().filter(|l| is_code_line(l)).count();
    if non_empty >= 3 && code * 100 >= non_empty * 25 {
        runs.retain(|r| r.kind == Kind::Comment);
    }
    // how far a column of prose reaches: a line is "filled" (and the next one a continuation) when it
    // gets close to that
    let reach = |r: &Run| -> usize {
        runs.iter().filter(|o| o.kind == Kind::Prose && o.col.abs_diff(r.col) <= 3).map(|o| o.end).max().unwrap_or(r.end)
    };

    struct Open {
        block: Block,
        last_line: usize,
        last_end: usize,
        reach: usize,
    }
    let mut blocks: Vec<Open> = Vec::new();
    for r in &runs {
        let candidate = blocks.iter().rposition(|b| {
            b.last_line + 1 == r.line
                && b.block.kind == r.kind
                && b.block.col.abs_diff(r.col) <= 3
                && !ends_a_sentence(&b.block.text)
                && match r.kind {
                    Kind::Comment => true,
                    // a bullet starts a new item; a continuation line has none, the line before it was
                    // full, and it does not begin like a new entry (a capital letter does)
                    Kind::Prose => {
                        r.prefix.is_empty()
                            && b.reach >= 20
                            && b.last_end * 100 >= b.reach * 85
                            && !r.text.chars().next().is_some_and(|c| c.is_uppercase())
                    }
                }
        });
        match candidate {
            Some(k) => {
                let b = &mut blocks[k];
                b.block.text = join_text(&b.block.text, &r.text);
                b.block.lines += 1;
                b.block.width = b.block.width.max(r.end.saturating_sub(b.block.col));
                b.last_line = r.line;
                b.last_end = r.end;
            }
            None => blocks.push(Open {
                reach: reach(r),
                last_line: r.line,
                last_end: r.end,
                block: Block {
                    kind: r.kind,
                    first_line: r.line,
                    lines: 1,
                    col: r.col,
                    width: r.end - r.col,
                    prefix: r.prefix.clone(),
                    text: r.text.clone(),
                    translate: false,
                },
            }),
        }
    }
    blocks
        .into_iter()
        .map(|o| {
            let mut b = o.block;
            b.text = b.text.replace(ICON, " ").split_whitespace().collect::<Vec<_>>().join(" ");
            b.translate = worth_translating(&b.text, target);
            b
        })
        .collect()
}

/// For the renderer: the original text of a code line up to `col` cells.
pub(crate) fn code_head(line: &str, col: usize) -> String {
    let mut head = take_cells(line, col).to_string();
    while cells(&head) < col {
        head.push(' ');
    }
    head
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(s: &str) -> String {
        s.to_string()
    }

    #[test]
    fn wrapped_lines_of_a_paragraph_are_joined() {
        let lines = vec![
            l("Translate into Hindi, Thai, and Vietnamese; enjoy clearer tooltips and more"),
            l("reliable capture, recording controls, and updates."),
        ];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].lines, 2);
        assert!(b[0].text.contains("more reliable"), "{}", b[0].text);
        assert!(b[0].translate);
    }

    #[test]
    fn a_menu_is_one_block_per_entry() {
        let lines = vec![l("New tab"), l("New window"), l("New Incognito window"), l("Downloads")];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.len(), 4);
        assert!(b.iter().all(|b| b.lines == 1 && b.translate));
    }

    #[test]
    fn bullets_start_new_items_and_are_kept_as_prefix() {
        let lines = vec![l("• Pin a live view of a window, now also on the Mac and in the"), l("  cloud"), l("• Crop pinned images")];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.len(), 2, "{b:?}");
        assert_eq!(b[0].prefix, "• ");
        assert_eq!(b[0].lines, 2);
        assert!(b[0].text.ends_with("cloud"));
        assert_eq!(b[1].prefix, "• ");
    }

    #[test]
    fn text_in_the_target_language_and_shortcuts_are_not_translated() {
        let lines = vec![l("支持滚动区域截图，现已覆盖 macOS"), l("Ctrl+Shift+N"), l("100%"), l("Print...")];
        let b = split(&lines, "zh-CN");
        let flags: Vec<bool> = b.iter().map(|b| b.translate).collect();
        assert_eq!(flags, vec![false, false, false, true], "{b:?}");
    }

    #[test]
    fn a_shortcut_at_the_end_of_an_entry_is_cut_off() {
        let lines = vec![l("Delete browsing data... Ctrl+Shift+Del"), l("Print... Ctrl+P·")];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.iter().map(|b| b.text.as_str()).collect::<Vec<_>>(), vec!["Delete browsing data...", "Print..."]);
    }

    #[test]
    fn two_columns_on_one_line_are_separate_blocks() {
        let lines = vec![l("Pin a live view of a window          Print..."), l("Crop pinned images                    Search this tab")];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.len(), 4, "{b:?}");
        assert_eq!(b.iter().filter(|b| b.col > 20).count(), 2);
    }

    #[test]
    fn in_code_only_comments_are_taken() {
        let lines = vec![
            l("// The render target reports its size in DIPs,"),
            l("// so the centre is the logical centre."),
            l("var size = _renderTarget->GetSize();"),
            l("var ring = new D2D1_ELLIPSE { x = 1 }; // Hollow reach band"),
            l("{"),
        ];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.len(), 2, "{b:?}");
        assert_eq!(b[0].kind, Kind::Comment);
        assert_eq!(b[0].lines, 2);
        assert!(b[0].text.starts_with("The render target"));
        assert_eq!(b[1].text, "Hollow reach band");
        assert_eq!(b[1].first_line, 3);
        assert!(b[1].col > 30);
    }

    #[test]
    fn short_code_lines_between_recognizable_ones_are_not_translated() {
        let lines = vec![
            l("// Hollow reach band"),
            l("var ring = new D2D1_ELLIPSE"),
            l("{"),
            l("    point = center,"),
            l("    radiusX = StrokeRadius,"),
            l("}"),
            l("_renderTarget->DrawEllipse(&ring, null);"),
        ];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.len(), 1, "{b:?}");
        assert_eq!(b[0].kind, Kind::Comment);
    }

    #[test]
    fn urls_in_code_are_not_comments() {
        let lines = vec![l("var url = \"https://example.com/a\";")];
        assert!(split(&lines, "zh-CN").is_empty());
    }

    #[test]
    fn icon_placeholders_are_dropped_from_the_text() {
        let lines = vec![l("\u{25A2}  Search this tab with Search Mode")];
        let b = split(&lines, "zh-CN");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].text, "Search this tab with Search Mode");
        assert_eq!(b[0].col, 4); // the icon takes two cells, then two spaces
    }

    #[test]
    fn a_sentence_end_closes_the_paragraph() {
        let lines = vec![l("This sentence fills the whole width of the column and ends here."), l("The next one starts a new paragraph of its own")];
        assert_eq!(split(&lines, "zh-CN").len(), 2);
    }
}
