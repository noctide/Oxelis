//! Numbers must survive translation. Some services drop them (a table row "keyboard 2 199.00
//! 398.00" came back as just "Keyboard"), so after a text has been translated every numeric token of
//! the original that is not in the translation is put back at its end.

/// The tokens of `text` that contain a digit, trimmed of surrounding punctuation.
pub fn numeric_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|t| t.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '"' | '\'' | '“' | '”' | '，' | '；' | '：' | '。')))
        .filter(|t| t.chars().any(|c| c.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

fn digits(token: &str) -> String {
    token.chars().filter(char::is_ascii_digit).collect()
}

/// `translated`, with the numeric tokens of `original` that it lacks appended (in their original
/// order). Tokens count as present when their digits match, so `3.5` and `3,5` are the same number.
pub fn keep_numbers(original: &str, translated: String) -> String {
    let wanted = numeric_tokens(original);
    if wanted.is_empty() {
        return translated;
    }
    let mut have: Vec<Option<String>> = numeric_tokens(&translated).iter().map(|t| Some(digits(t))).collect();
    let mut missing: Vec<&str> = Vec::new();
    for w in &wanted {
        let d = digits(w);
        match have.iter_mut().find(|h| h.as_deref() == Some(d.as_str())) {
            Some(slot) => *slot = None,
            None => missing.push(w),
        }
    }
    // digits written out as words ("three") cannot be matched; the original number is still the safe answer
    if missing.is_empty() {
        translated
    } else if translated.trim().is_empty() {
        missing.join(" ")
    } else {
        format!("{} {}", translated.trim_end(), missing.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_with_digits_are_found_without_their_punctuation() {
        assert_eq!(numeric_tokens("键盘 2 199.00 (398.00),"), vec!["2", "199.00", "398.00"]);
        assert_eq!(numeric_tokens("Windows 11, v2.3.1 and 50%"), vec!["11", "v2.3.1", "50%"]);
        assert!(numeric_tokens("no numbers here").is_empty());
    }

    #[test]
    fn dropped_numbers_come_back_and_present_ones_are_left_alone() {
        assert_eq!(keep_numbers("键盘 2 199.00 398.00", "Keyboard".into()), "Keyboard 2 199.00 398.00");
        assert_eq!(keep_numbers("显示器 1 1299.00 1299.00", "Monitor 1 1299.00".into()), "Monitor 1 1299.00 1299.00", "a repeated number counts twice");
        assert_eq!(keep_numbers("Price 3.5 GHz", "价格 3,5 GHz".into()), "价格 3,5 GHz", "3.5 and 3,5 are the same number");
        assert_eq!(keep_numbers("Total 12", "合计 12".into()), "合计 12");
        assert_eq!(keep_numbers("12 34", "".into()), "12 34");
        assert_eq!(keep_numbers("no digits", "没有数字".into()), "没有数字");
        // a number that appears inside another token is not mistaken for the missing one
        assert_eq!(keep_numbers("a 2 and 199", "a 199 b".into()), "a 199 b 2");
    }
}
