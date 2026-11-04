//! Translation core of Oxelis. No operating-system code lives here, so all of it is tested on any
//! machine; the worker supplies the HTTP transport.
//!
//! The pipeline mirrors docs/design.md section 14.4:
//!
//! 1. `blocks::split` cuts the laid-out text (the grid the OCR step produced) into *logical
//!    blocks*: wrapped paragraph lines are joined, list items and menu entries stay apart, and in
//!    code only the comments are taken. Text already in the target language, shortcuts and bare
//!    symbols are left alone.
//! 2. An [`Engine`] translates the texts of the blocks.
//! 3. `render::side_by_side` puts every translation on a grid of its own, at the position of its
//!    block, so that the original and the translation can be shown next to each other.

pub mod blocks;
pub mod engines;
pub mod numbers;
pub mod render;
pub mod text;

pub use blocks::{split, Block};
pub use engines::{EchoEngine, Http};
pub use render::side_by_side;

/// Anything that went wrong while translating, as text for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// A translation engine: built in (a web service, or the echo engine for testing) or, later, a plugin.
pub trait Engine {
    /// Short name for logs and the panel.
    fn name(&self) -> &str;

    /// Translates every text; the answer has exactly one entry per input, in the same order.
    /// `from` is `None` for automatic detection; `to` is a BCP-47-like tag such as `zh-CN`.
    fn translate(&mut self, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, Error>;
}

/// Translates the translatable blocks of `lines` with `engine` and renders the result as a grid
/// of its own (one string per row) that lines up with the original. No line is wider than
/// `max_width` cells (the room the display has).
pub fn translate_lines(lines: &[String], target: &str, engine: &mut dyn Engine, max_width: usize) -> Result<Vec<String>, Error> {
    let blocks = split(lines, target);
    let wanted: Vec<usize> = (0..blocks.len()).filter(|&i| blocks[i].translate).collect();
    let texts: Vec<String> = wanted.iter().map(|&i| blocks[i].text.clone()).collect();
    let done = if texts.is_empty() { Vec::new() } else { engine.translate(&texts, None, target)? };
    if done.len() != texts.len() {
        return Err(Error(format!("{} returned {} translations for {} texts", engine.name(), done.len(), texts.len())));
    }
    let mut translations: Vec<Option<String>> = vec![None; blocks.len()];
    for (i, t) in wanted.into_iter().zip(done) {
        translations[i] = Some(numbers::keep_numbers(&blocks[i].text, t));
    }
    Ok(side_by_side(lines, &blocks, &translations, max_width))
}

#[cfg(test)]
mod number_tests {
    use super::*;

    /// A service that drops every number, as MyMemory did with a table.
    struct Forgetful;

    impl Engine for Forgetful {
        fn name(&self) -> &str {
            "forgetful"
        }

        fn translate(&mut self, texts: &[String], _: Option<&str>, _: &str) -> Result<Vec<String>, Error> {
            Ok(texts.iter().map(|t| t.split_whitespace().filter(|w| !w.chars().any(|c| c.is_ascii_digit())).collect::<Vec<_>>().join(" ")).collect())
        }
    }

    #[test]
    fn a_translated_table_row_keeps_its_quantities_and_prices() {
        let lines = vec!["Keyboard 2 199.00 398.00".to_string(), "Monitor 1 1299.00 1299.00".to_string()];
        let out = translate_lines(&lines, "zh-CN", &mut Forgetful, 80).unwrap().join("\n");
        for n in ["199.00", "398.00", "1299.00"] {
            assert!(out.contains(n), "{n} missing in:\n{out}");
        }
    }
}
