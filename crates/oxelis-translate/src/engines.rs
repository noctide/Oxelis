//! What the translation core knows about engines: nothing. Oxelis ships without any translation
//! engine and without any network code (docs/design.md section 30); engines are plugins. What is
//! left here is the HTTP trait the plugin host talks through, and a marker engine for testing
//! the display without a plugin.

use crate::{Engine, Error};

/// A blocking HTTP client.
pub trait Http {
    /// Sends a request and returns the body of a 2xx answer.
    fn request(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Vec<u8>, String>;

    /// Like `request`, but also tells the status code and returns the body of any answer, so that a
    /// plugin can read the error message of a service ("quota exceeded"). Clients that cannot tell
    /// the status of a failed request leave the default, which reports successes only.
    fn request_full(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<(u16, Vec<u8>), String> {
        self.request(method, url, headers, body).map(|b| (200, b))
    }
}

/// Prefixes every text with a marker instead of translating it: tests the display without a network.
pub struct EchoEngine;

impl Engine for EchoEngine {
    fn name(&self) -> &str {
        "echo"
    }

    fn translate(&mut self, texts: &[String], _from: Option<&str>, to: &str) -> Result<Vec<String>, Error> {
        Ok(texts.iter().map(|t| format!("[{to}] {t}")).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_marks_every_text() {
        let out = EchoEngine.translate(&["a".to_string(), "b".to_string()], None, "zh-CN").unwrap();
        assert_eq!(out, vec!["[zh-CN] a", "[zh-CN] b"]);
    }
}
