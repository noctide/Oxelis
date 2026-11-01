//! The translation as a grid of its own, lined up with the original (docs/design.md 12.1,
//! "side by side"): every translated block stands where its original block stands, wrapped to the
//! width the original had; code lines are kept, with their comments translated.

use crate::blocks::{code_head, is_code_line, Block, Kind};
use crate::text::{cells, is_wide, take_cells};

/// Breaks `text` into lines of at most `width` cells: at spaces in Latin text, anywhere between
/// two CJK characters (but not before a closing punctuation mark).
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    // a line break in the text is a line break in the result
    if text.contains('\n') {
        return text.split('\n').flat_map(|part| if part.is_empty() { vec![String::new()] } else { wrap(part, width) }).collect();
    }
    let width = width.max(8);
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut word = String::new();
    let flush_word = |cur: &mut String, word: &mut String, lines: &mut Vec<String>| {
        if word.is_empty() {
            return;
        }
        let sep = if cur.is_empty() { 0 } else { 1 };
        if cells(cur) + sep + cells(word) <= width {
            if sep == 1 {
                cur.push(' ');
            }
            cur.push_str(word);
        } else {
            if !cur.is_empty() {
                lines.push(std::mem::take(cur));
            }
            // a word wider than the line is cut
            while cells(word) > width {
                let head = take_cells(word, width).to_string();
                if head.is_empty() {
                    break;
                }
                lines.push(head.clone());
                *word = word[head.len()..].to_string();
            }
            cur.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if c == ' ' {
            flush_word(&mut cur, &mut word, &mut lines);
        } else if is_wide(c) {
            // each wide character is a word of its own, glued to the next closing mark
            flush_word(&mut cur, &mut word, &mut lines);
            let closing = matches!(c, '，' | '。' | '、' | '！' | '？' | '；' | '：' | '）' | '」' | '》' | '…');
            if cells(&cur) + 2 > width && !closing {
                lines.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        } else {
            word.push(c);
        }
    }
    flush_word(&mut cur, &mut word, &mut lines);
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// Does `row` already have something between the cells `from` and `to`?
fn occupied(row: &str, from: usize, to: usize) -> bool {
    let mut col = 0;
    for c in row.chars() {
        let w = if is_wide(c) { 2 } else { 1 };
        if c != ' ' && col < to && col + w > from {
            return true;
        }
        col += w;
    }
    false
}

/// Writes `text` into `row` starting at cell `col`, padding with spaces; what was there from `col`
/// on is replaced.
fn put(row: &mut String, col: usize, text: &str) {
    let mut head = code_head(row, col);
    head.push_str(text);
    *row = head;
}

/// Lays the translations out. `translations[i]` belongs to `blocks[i]`; `None` leaves the block
/// untranslated (nothing is drawn for it). Rows are pushed down when a block would land on
/// another one.
pub fn side_by_side(lines: &[String], blocks: &[Block], translations: &[Option<String>], max_width: usize) -> Vec<String> {
    // code stays, everything else starts blank
    let mut rows: Vec<String> = lines.iter().map(|l| if is_code_line(l) { l.clone() } else { String::new() }).collect();
    let mut taken: Vec<Vec<(usize, usize)>> = vec![Vec::new(); rows.len()];
    for (b, t) in blocks.iter().zip(translations) {
        let Some(t) = t else { continue };
        // a one-line item (a menu entry) may become longer than it was; a paragraph keeps its shape
        let width = if b.lines == 1 { (b.width * 2).max(16) } else { b.width.max(12) };
        // and never wider than the display has room for
        let body = wrap(t, width.min(max_width.saturating_sub(cells(&b.prefix)).max(16)));
        if body.is_empty() {
            continue;
        }
        let first = {
            let mut p = Vec::new();
            for (k, text) in body.iter().enumerate() {
                p.push(if k == 0 { format!("{}{}", b.prefix, text) } else { format!("{}{}", " ".repeat(cells(&b.prefix)), text) });
            }
            p
        };
        // the cells it needs, per line
        let span: Vec<usize> = first.iter().map(|t| cells(t)).collect();
        // a block near the right edge moves left far enough to stay on the display
        let from = b.col.saturating_sub(cells(&b.prefix)).min(max_width.saturating_sub(span.iter().copied().max().unwrap_or(0)));
        // find the first start row where every row of the block is free
        let mut start = b.first_line;
        'search: loop {
            for (k, w) in span.iter().enumerate() {
                let r = start + k;
                if r < taken.len() && taken[r].iter().any(|(a, z)| *a < from + w && from < *z) {
                    start += 1;
                    continue 'search;
                }
                // blank rows are free; the code part of a row is only replaced where the comment starts
                if b.kind == Kind::Prose && r < rows.len() && occupied(&rows[r], from, from + w) {
                    start += 1;
                    continue 'search;
                }
            }
            break;
        }
        for (k, text) in first.iter().enumerate() {
            let r = start + k;
            while rows.len() <= r {
                rows.push(String::new());
                taken.push(Vec::new());
            }
            put(&mut rows[r], from, text);
            taken[r].push((from, from + cells(text)));
        }
    }
    while rows.last().is_some_and(|r| r.trim().is_empty()) {
        rows.pop();
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::split;

    #[test]
    fn latin_text_wraps_at_spaces_and_chinese_anywhere() {
        let w = wrap("one two three four five six", 12);
        assert_eq!(w, vec!["one two", "three four", "five six"]);
        let z = wrap("支持滚动区域截图，现已覆盖", 10);
        assert!(z.iter().all(|l| cells(l) <= 10), "{z:?}");
        assert_eq!(z.concat(), "支持滚动区域截图，现已覆盖");
        // a closing mark does not start a line
        assert!(z.iter().all(|l| !l.starts_with('，')), "{z:?}");
    }

    #[test]
    fn translations_are_never_wider_than_the_room_the_display_has() {
        // a three-line block 120 cells wide whose translation is long
        let lines: Vec<String> = (0..3).map(|i| format!("{}{}", "word ".repeat(23), i)).collect();
        let blocks = split(&lines, "zh-CN");
        let long = "alpha beta gamma delta ".repeat(40);
        let out = side_by_side(&lines, &blocks, &[Some(long)], 60);
        assert!(out.iter().all(|r| cells(r) <= 60), "{:?}", out.iter().map(|r| cells(r)).collect::<Vec<_>>());
        assert!(out.len() > 3);
    }

    #[test]
    fn a_block_near_the_right_edge_moves_left_to_stay_on_the_display() {
        let lines: Vec<String> = vec![format!("{}Search this tab with Search Mode", " ".repeat(50))];
        let blocks = split(&lines, "zh-CN");
        let out = side_by_side(&lines, &blocks, &[Some("Search this tab with Search Mode, translated".to_string())], 60);
        assert!(out.iter().all(|r| cells(r) <= 60), "{out:?}");
        assert!(out.iter().any(|r| r.contains("Search Mode")));
    }

    #[test]
    fn line_breaks_in_the_text_are_kept() {
        assert_eq!(wrap("first line\nsecond line is longer than eight", 12), vec!["first line", "second line", "is longer", "than eight"]);
        assert_eq!(wrap("a\n\nb", 12), vec!["a", "", "b"]);
    }

    #[test]
    fn a_word_wider_than_the_line_is_cut() {
        let w = wrap("abcdefghijklmnopqrstuvwxyz", 10);
        assert_eq!(w.concat(), "abcdefghijklmnopqrstuvwxyz");
        assert!(w.iter().all(|l| cells(l) <= 10));
    }

    #[test]
    fn translations_stand_where_their_originals_stand() {
        let lines: Vec<String> = vec!["New tab".into(), "New window".into(), "Downloads".into()];
        let blocks = split(&lines, "zh-CN");
        let t: Vec<Option<String>> = vec![Some("新建标签页".into()), Some("新建窗口".into()), Some("下载内容".into())];
        let out = side_by_side(&lines, &blocks, &t, 200);
        assert_eq!(out, vec!["新建标签页", "新建窗口", "下载内容"]);
    }

    #[test]
    fn indent_and_columns_are_kept() {
        let lines: Vec<String> = vec!["    Pin a window                Print...".into()];
        let blocks = split(&lines, "zh-CN");
        assert_eq!(blocks.len(), 2);
        let t = vec![Some("固定窗口".to_string()), Some("打印...".to_string())];
        let out = side_by_side(&lines, &blocks, &t, 200);
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with("    固定窗口"), "{:?}", out[0]);
        assert_eq!(out[0].find("打印").map(|i| cells(&out[0][..i])), Some(32));
    }

    #[test]
    fn code_lines_stay_and_their_comments_are_replaced() {
        let lines: Vec<String> = vec!["var ring = new D2D1_ELLIPSE; // Hollow reach band".into(), "{".into()];
        let blocks = split(&lines, "zh-CN");
        assert_eq!(blocks.len(), 1);
        let out = side_by_side(&lines, &blocks, &[Some("空心触及带".to_string())], 200);
        assert_eq!(out, vec!["var ring = new D2D1_ELLIPSE; // 空心触及带", "{"]);
    }

    #[test]
    fn a_longer_translation_pushes_the_next_block_down() {
        let lines: Vec<String> = vec!["Short".into(), "Next one".into()];
        let blocks = split(&lines, "zh-CN");
        let long = "这是一段很长很长的译文，它需要好几行才能显示完整，而原文只有一行".to_string();
        let out = side_by_side(&lines, &blocks, &[Some(long), Some("下一个".to_string())], 200);
        // the first block took more than one row; the second one is below it, not over it
        assert!(out.len() >= 3, "{out:?}");
        assert!(out.iter().any(|r| r.contains("下一个")));
        assert!(out.iter().take(1).all(|r| !r.contains("下一个")));
    }
}
