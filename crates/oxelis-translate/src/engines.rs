//! Built-in engines. The app must work without any plugin, so the basic web services are built
//! in; large-language-model engines come as plugins later.
//!
//! The network is reached through the [`Http`] trait (the worker implements it with WinHTTP), so
//! everything here is testable with canned answers.

use crate::{Engine, Error};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// A blocking HTTP client.
pub trait Http {
    /// Sends a request and returns the body of a 2xx answer.
    fn request(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Vec<u8>, String>;
}

/// Percent-encodes `s` for a URL query value.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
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

/// Microsoft's translator as used by the Edge browser: a short-lived token from a public endpoint,
/// then batches of texts. Needs no account.
pub struct EdgeEngine<H: Http> {
    http: H,
    token: Option<(String, Instant)>,
}

const EDGE_AUTH: &str = "https://edge.microsoft.com/translate/auth";
const EDGE_API: &str = "https://api-edge.cognitive.microsofttranslator.com/translate";
const EDGE_TOKEN_LIFE: Duration = Duration::from_secs(8 * 60);

fn edge_language(tag: &str) -> String {
    match tag.to_ascii_lowercase().as_str() {
        "zh" | "zh-cn" | "zh-hans" | "zh-sg" => "zh-Hans".to_string(),
        "zh-tw" | "zh-hk" | "zh-hant" => "zh-Hant".to_string(),
        other => other.to_string(),
    }
}

impl<H: Http> EdgeEngine<H> {
    pub fn new(http: H) -> Self {
        Self { http, token: None }
    }

    fn token(&mut self) -> Result<String, Error> {
        if let Some((t, at)) = &self.token {
            if at.elapsed() < EDGE_TOKEN_LIFE {
                return Ok(t.clone());
            }
        }
        let body = self.http.request("GET", EDGE_AUTH, &[], None).map_err(|e| Error(format!("translator token: {e}")))?;
        let token = String::from_utf8_lossy(&body).trim().to_string();
        if token.is_empty() || token.contains(' ') {
            return Err(Error("translator token: unexpected answer".into()));
        }
        self.token = Some((token.clone(), Instant::now()));
        Ok(token)
    }
}

impl<H: Http> Engine for EdgeEngine<H> {
    fn name(&self) -> &str {
        "edge"
    }

    fn translate(&mut self, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, Error> {
        let mut out = Vec::with_capacity(texts.len());
        // the service takes up to 1000 texts and 50 000 characters per request; stay well below
        let mut batch: Vec<&String> = Vec::new();
        let mut chars = 0usize;
        let mut batches: Vec<Vec<&String>> = Vec::new();
        for t in texts {
            if !batch.is_empty() && (batch.len() >= 100 || chars + t.len() > 20_000) {
                batches.push(std::mem::take(&mut batch));
                chars = 0;
            }
            chars += t.len();
            batch.push(t);
        }
        if !batch.is_empty() {
            batches.push(batch);
        }
        for batch in batches {
            let token = self.token()?;
            let url = format!(
                "{EDGE_API}?{}to={}&api-version=3.0&includeSentenceLength=true",
                from.map(|f| format!("from={}&", edge_language(f))).unwrap_or_default(),
                edge_language(to)
            );
            let body = Value::Array(batch.iter().map(|t| json!({ "Text": t })).collect()).to_string();
            let headers = vec![
                ("Authorization".to_string(), format!("Bearer {token}")),
                ("Content-Type".to_string(), "application/json".to_string()),
            ];
            let answer = match self.http.request("POST", &url, &headers, Some(body.as_bytes())) {
                Ok(a) => a,
                Err(e) => {
                    self.token = None; // an expired token is the usual reason: ask for a new one next time
                    return Err(Error(format!("translation request: {e}")));
                }
            };
            let v: Value = serde_json::from_slice(&answer).map_err(|e| Error(format!("translation answer: {e}")))?;
            let list = v.as_array().ok_or_else(|| Error("translation answer: not a list".into()))?;
            if list.len() != batch.len() {
                return Err(Error(format!("translation answer: {} entries for {} texts", list.len(), batch.len())));
            }
            for item in list {
                let text = item["translations"][0]["text"].as_str().ok_or_else(|| Error("translation answer: no text".into()))?;
                out.push(text.to_string());
            }
        }
        Ok(out)
    }
}

/// Google's public web endpoint (no key). Unofficial: it can change or throttle without notice.
pub struct GoogleEngine<H: Http> {
    http: H,
}

impl<H: Http> GoogleEngine<H> {
    pub fn new(http: H) -> Self {
        Self { http }
    }
}

impl<H: Http> Engine for GoogleEngine<H> {
    fn name(&self) -> &str {
        "google"
    }

    fn translate(&mut self, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, Error> {
        let mut out = Vec::with_capacity(texts.len());
        for t in texts {
            let url = format!(
                "https://translate.googleapis.com/translate_a/single?client=gtx&sl={}&tl={}&dt=t&q={}",
                from.unwrap_or("auto"),
                to,
                url_encode(t)
            );
            let answer = self.http.request("GET", &url, &[], None).map_err(|e| Error(format!("translation request: {e}")))?;
            let v: Value = serde_json::from_slice(&answer).map_err(|e| Error(format!("translation answer: {e}")))?;
            let parts = v[0].as_array().ok_or_else(|| Error("translation answer: no text".into()))?;
            out.push(parts.iter().filter_map(|p| p[0].as_str()).collect::<String>());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    type Seen = (String, String, Vec<(String, String)>, Option<Vec<u8>>);

    /// Answers by URL prefix and remembers what it was asked.
    struct Fake {
        answers: Vec<(&'static str, Result<Vec<u8>, String>)>,
        seen: RefCell<Vec<Seen>>,
    }

    impl Fake {
        fn new(answers: Vec<(&'static str, Result<Vec<u8>, String>)>) -> Self {
            Self { answers, seen: RefCell::new(Vec::new()) }
        }
    }

    impl Http for &Fake {
        fn request(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Vec<u8>, String> {
            self.seen.borrow_mut().push((method.to_string(), url.to_string(), headers.to_vec(), body.map(|b| b.to_vec())));
            self.answers.iter().find(|(p, _)| url.starts_with(p)).map(|(_, a)| a.clone()).unwrap_or(Err("no route".into()))
        }
    }

    #[test]
    fn url_encoding_escapes_everything_but_the_unreserved() {
        assert_eq!(url_encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(url_encode("Az09-_.~"), "Az09-_.~");
    }

    #[test]
    fn echo_marks_every_text() {
        let out = EchoEngine.translate(&["a".to_string(), "b".to_string()], None, "zh-CN").unwrap();
        assert_eq!(out, vec!["[zh-CN] a", "[zh-CN] b"]);
    }

    #[test]
    fn edge_asks_for_a_token_once_and_sends_the_texts_in_one_request() {
        let fake = Fake::new(vec![
            (EDGE_AUTH, Ok(b"eyJ.token.value".to_vec())),
            (EDGE_API, Ok(r#"[{"translations":[{"text":"新建标签页","to":"zh-Hans"}]},{"translations":[{"text":"新建窗口","to":"zh-Hans"}]}]"#.as_bytes().to_vec())),
        ]);
        let mut e = EdgeEngine::new(&fake);
        let out = e.translate(&["New tab".to_string(), "New window".to_string()], None, "zh-CN").unwrap();
        assert_eq!(out, vec!["新建标签页", "新建窗口"]);
        let _ = e.translate(&["New tab".to_string(), "New window".to_string()], None, "zh-CN").unwrap();
        let seen = fake.seen.borrow();
        assert_eq!(seen.iter().filter(|s| s.1 == EDGE_AUTH).count(), 1, "token is reused");
        let post = seen.iter().find(|s| s.0 == "POST").unwrap();
        assert!(post.1.contains("to=zh-Hans") && !post.1.contains("from="));
        assert!(post.2.iter().any(|(k, v)| k == "Authorization" && v == "Bearer eyJ.token.value"));
        let sent: Value = serde_json::from_slice(post.3.as_ref().unwrap()).unwrap();
        assert_eq!(sent, json!([{"Text": "New tab"}, {"Text": "New window"}]));
    }

    #[test]
    fn edge_rejects_an_answer_with_the_wrong_number_of_entries() {
        let fake = Fake::new(vec![(EDGE_AUTH, Ok(b"tok".to_vec())), (EDGE_API, Ok(br#"[{"translations":[{"text":"x"}]}]"#.to_vec()))]);
        let mut e = EdgeEngine::new(&fake);
        let err = e.translate(&["a".to_string(), "b".to_string()], None, "zh-CN").unwrap_err();
        assert!(err.0.contains("1 entries for 2"), "{err}");
    }

    #[test]
    fn edge_forgets_the_token_after_a_failed_request() {
        let fake = Fake::new(vec![(EDGE_AUTH, Ok(b"tok".to_vec())), (EDGE_API, Err("HTTP 401".into()))]);
        let mut e = EdgeEngine::new(&fake);
        assert!(e.translate(&["a".to_string()], None, "zh-CN").is_err());
        assert!(e.token.is_none());
    }

    #[test]
    fn edge_splits_large_inputs_into_several_requests() {
        let answer = |n: usize| -> Vec<u8> { Value::Array((0..n).map(|_| json!({"translations":[{"text":"x"}]})).collect()).to_string().into_bytes() };
        let fake = Fake::new(vec![(EDGE_AUTH, Ok(b"tok".to_vec())), (EDGE_API, Ok(answer(100)))]);
        let mut e = EdgeEngine::new(&fake);
        let texts: Vec<String> = (0..100).map(|i| format!("text {i}")).collect();
        assert_eq!(e.translate(&texts, None, "en").unwrap().len(), 100);
        // 101 texts: two requests, the second with one text (the fake always answers 100: rejected)
        let more: Vec<String> = (0..101).map(|i| format!("text {i}")).collect();
        assert!(e.translate(&more, None, "en").is_err());
    }

    #[test]
    fn google_joins_the_sentences_of_an_answer() {
        let fake = Fake::new(vec![(
            "https://translate.googleapis.com/",
            Ok(r#"[[["你好。","Hello.",null,null,10],["世界","World",null,null,10]],null,"en"]"#.as_bytes().to_vec()),
        )]);
        let mut g = GoogleEngine::new(&fake);
        assert_eq!(g.translate(&["Hello. World".to_string()], None, "zh-CN").unwrap(), vec!["你好。世界"]);
        let seen = fake.seen.borrow();
        assert!(seen[0].1.contains("tl=zh-CN") && seen[0].1.contains("q=Hello.%20World"), "{}", seen[0].1);
    }
}
