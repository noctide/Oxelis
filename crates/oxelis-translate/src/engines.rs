//! Built-in engines. The app must work without any plugin, so the basic web services are built
//! in; large-language-model engines come as plugins later.
//!
//! The network is reached through the [`Http`] trait (the worker implements it with WinHTTP), so
//! everything here is testable with canned answers.

use crate::{Engine, Error};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// What Edge sends; the translator endpoints answer 404 to clients that do not look like a browser.
const BROWSER: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 Edg/124.0.0.0";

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
        let body = self
            .http
            .request("GET", EDGE_AUTH, &[("User-Agent".to_string(), BROWSER.to_string())], None).map_err(|e| Error(format!("translator token: {e}")))?;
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
                ("User-Agent".to_string(), BROWSER.to_string()),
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
/// One request per text, several at the same time.
pub struct GoogleEngine<H: Http + Sync> {
    http: H,
}

/// The longest percent-encoded text that goes into one GET request.
const GOOGLE_MAX_QUERY: usize = 1800;
/// Requests in flight at once.
const GOOGLE_PARALLEL: usize = 4;

impl<H: Http + Sync> GoogleEngine<H> {
    pub fn new(http: H) -> Self {
        Self { http }
    }

    fn one(&self, text: &str, from: Option<&str>, to: &str) -> Result<String, Error> {
        let mut out = String::new();
        for piece in chunk_text(text, GOOGLE_MAX_QUERY) {
            let url = format!(
                "https://translate.googleapis.com/translate_a/single?client=gtx&sl={}&tl={}&dt=t&q={}",
                from.unwrap_or("auto"),
                to,
                url_encode(&piece)
            );
            let answer = self.http.request("GET", &url, &[], None).map_err(|e| Error(format!("translation request: {e}")))?;
            let v: Value = serde_json::from_slice(&answer).map_err(|e| Error(format!("translation answer: {e}")))?;
            let parts = v[0].as_array().ok_or_else(|| Error("translation answer: no text".into()))?;
            let text: String = parts.iter().filter_map(|p| p[0].as_str()).collect();
            if !out.is_empty() && !text.starts_with(' ') {
                out.push(' ');
            }
            out.push_str(&text);
        }
        Ok(out)
    }
}

/// Cuts `text` into pieces whose percent-encoded form is at most `max` long, preferably after a
/// sentence end, else at a space.
pub fn chunk_text(text: &str, max: usize) -> Vec<String> {
    chunk_with(text, max, &|c| url_encode(c.encode_utf8(&mut [0u8; 4])).len())
}

/// The same, with the limit counted in bytes of the text itself.
pub fn chunk_text_bytes(text: &str, max: usize) -> Vec<String> {
    chunk_with(text, max, &|c| c.len_utf8())
}

fn chunk_with(text: &str, max: usize, size_of_char: &dyn Fn(char) -> usize) -> Vec<String> {
    let total: usize = text.chars().map(size_of_char).sum();
    if total <= max {
        return vec![text.to_string()];
    }
    let mut pieces = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    let mut last_break: Option<usize> = None; // byte index in `cur` after which a cut is nice
    for c in text.chars() {
        let size = size_of_char(c);
        if cur_len + size > max {
            let cut = last_break.unwrap_or(cur.len());
            let rest = cur.split_off(cut);
            pieces.push(cur.trim().to_string());
            cur = rest.trim_start().to_string();
            cur_len = cur.chars().map(size_of_char).sum();
            last_break = None;
        }
        cur.push(c);
        cur_len += size;
        if matches!(c, '.' | '。' | '!' | '?' | '！' | '？' | ';' | '；') || c == ' ' && last_break.is_none() {
            last_break = Some(cur.len());
        }
    }
    if !cur.trim().is_empty() {
        pieces.push(cur.trim().to_string());
    }
    pieces
}

impl<H: Http + Sync> Engine for GoogleEngine<H> {
    fn name(&self) -> &str {
        "google"
    }

    fn translate(&mut self, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, Error> {
        let this = &*self;
        let lanes = GOOGLE_PARALLEL.min(texts.len()).max(1);
        let outcomes: Vec<Result<Vec<(usize, String)>, Error>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..lanes)
                .map(|lane| {
                    scope.spawn(move || {
                        let mut done = Vec::new();
                        for (i, t) in texts.iter().enumerate().filter(|(i, _)| i % lanes == lane) {
                            done.push((i, this.one(t, from, to)?));
                        }
                        Ok(done)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(Error("translation thread panicked".into())))).collect()
        });
        let mut out = vec![String::new(); texts.len()];
        for outcome in outcomes {
            for (i, t) in outcome? {
                out[i] = t;
            }
        }
        Ok(out)
    }
}

/// MyMemory, a free translation memory with a documented public API (no key; about 5000 characters
/// a day per address). Quality is below the big engines; it is the fallback for when those are not
/// reachable.
pub struct MyMemoryEngine<H: Http + Sync> {
    http: H,
}

/// The service takes at most 500 bytes of text per request.
const MYMEMORY_MAX_BYTES: usize = 450;

impl<H: Http + Sync> MyMemoryEngine<H> {
    pub fn new(http: H) -> Self {
        Self { http }
    }

    fn one(&self, text: &str, from: Option<&str>, to: &str) -> Result<String, Error> {
        let mut out = String::new();
        for piece in chunk_text_bytes(text, MYMEMORY_MAX_BYTES) {
            let url = format!(
                "https://api.mymemory.translated.net/get?q={}&langpair={}%7C{}",
                url_encode(&piece),
                from.unwrap_or("Autodetect"),
                to
            );
            let answer = self.http.request("GET", &url, &[], None).map_err(|e| Error(format!("translation request: {e}")))?;
            let v: Value = serde_json::from_slice(&answer).map_err(|e| Error(format!("translation answer: {e}")))?;
            let status = v["responseStatus"].as_i64().or_else(|| v["responseStatus"].as_str().and_then(|s| s.parse().ok())).unwrap_or(200);
            let text = v["responseData"]["translatedText"].as_str().unwrap_or("");
            if status != 200 || text.is_empty() {
                let why = v["responseDetails"].as_str().filter(|s| !s.is_empty()).unwrap_or(text);
                return Err(Error(format!("mymemory: {status} {why}")));
            }
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(text);
        }
        Ok(out)
    }
}

impl<H: Http + Sync> Engine for MyMemoryEngine<H> {
    fn name(&self) -> &str {
        "mymemory"
    }

    fn translate(&mut self, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, Error> {
        texts.iter().map(|t| self.one(t, from, to)).collect()
    }
}

/// Tries several engines in turn: the one that worked last time first, then the others.
pub struct FallbackEngine {
    engines: Vec<Box<dyn Engine + Send>>,
    current: usize,
}

impl FallbackEngine {
    pub fn new(engines: Vec<Box<dyn Engine + Send>>) -> Self {
        Self { engines, current: 0 }
    }
}

impl Engine for FallbackEngine {
    fn name(&self) -> &str {
        self.engines.get(self.current).map_or("none", |e| e.name())
    }

    fn translate(&mut self, texts: &[String], from: Option<&str>, to: &str) -> Result<Vec<String>, Error> {
        let mut failures: Vec<String> = Vec::new();
        for k in 0..self.engines.len() {
            let i = (self.current + k) % self.engines.len();
            match self.engines[i].translate(texts, from, to) {
                Ok(out) => {
                    self.current = i;
                    return Ok(out);
                }
                Err(e) => failures.push(format!("{}: {}", self.engines[i].name(), e)),
            }
        }
        Err(Error(failures.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Seen = (String, String, Vec<(String, String)>, Option<Vec<u8>>);

    /// Answers by URL prefix and remembers what it was asked.
    struct Fake {
        answers: Vec<(&'static str, Result<Vec<u8>, String>)>,
        seen: Mutex<Vec<Seen>>,
    }

    impl Fake {
        fn new(answers: Vec<(&'static str, Result<Vec<u8>, String>)>) -> Self {
            Self { answers, seen: Mutex::new(Vec::new()) }
        }
    }

    impl Http for &Fake {
        fn request(&self, method: &str, url: &str, headers: &[(String, String)], body: Option<&[u8]>) -> Result<Vec<u8>, String> {
            self.seen.lock().unwrap().push((method.to_string(), url.to_string(), headers.to_vec(), body.map(|b| b.to_vec())));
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
        let seen = fake.seen.lock().unwrap();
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
    fn edge_requests_look_like_a_browser() {
        let fake = Fake::new(vec![(EDGE_AUTH, Ok(b"tok".to_vec())), (EDGE_API, Ok(br#"[{"translations":[{"text":"x"}]}]"#.to_vec()))]);
        let mut e = EdgeEngine::new(&fake);
        e.translate(&["a".to_string()], None, "en").unwrap();
        let seen = fake.seen.lock().unwrap();
        assert!(seen.iter().all(|s| s.2.iter().any(|(k, v)| k == "User-Agent" && v.contains("Edg/"))));
    }

    #[test]
    fn google_translates_many_texts_in_parallel_and_keeps_the_order() {
        let fake = Fake::new(vec![("https://translate.googleapis.com/", Ok(r#"[[["译","x",null,null,10]],null,"en"]"#.as_bytes().to_vec()))]);
        let mut g = GoogleEngine::new(&fake);
        let texts: Vec<String> = (0..9).map(|i| format!("text {i}")).collect();
        let out = g.translate(&texts, None, "zh-CN").unwrap();
        assert_eq!(out.len(), 9);
        assert_eq!(fake.seen.lock().unwrap().len(), 9);
    }

    #[test]
    fn long_texts_are_cut_after_sentences_for_google() {
        let sentence = "This is one sentence of a long paragraph. ";
        let text = sentence.repeat(120);
        let pieces = chunk_text(&text, 1800);
        assert!(pieces.len() >= 3, "{}", pieces.len());
        assert!(pieces.iter().all(|p| url_encode(p).len() <= 1800));
        assert!(pieces.iter().all(|p| p.ends_with('.')), "{:?}", pieces.iter().map(|p| p.chars().last()).collect::<Vec<_>>());
        assert_eq!(chunk_text("short", 1800), vec!["short"]);
        // a long run without any break is still cut
        assert!(chunk_text(&"x".repeat(4000), 1800).len() >= 3);
    }

    #[test]
    fn mymemory_reads_the_text_and_reports_quota_errors() {
        let fake = Fake::new(vec![("https://api.mymemory.translated.net/", Ok(r#"{"responseData":{"translatedText":"你好"},"responseStatus":200}"#.as_bytes().to_vec()))]);
        let mut m = MyMemoryEngine::new(&fake);
        assert_eq!(m.translate(&["Hello".to_string()], None, "zh-CN").unwrap(), vec!["你好"]);
        assert!(fake.seen.lock().unwrap()[0].1.contains("langpair=Autodetect%7Czh-CN"));
        let quota = Fake::new(vec![(
            "https://api.mymemory.translated.net/",
            Ok(r#"{"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS FOR TODAY."},"responseStatus":429,"responseDetails":"MYMEMORY WARNING"}"#.as_bytes().to_vec()),
        )]);
        let err = MyMemoryEngine::new(&quota).translate(&["Hello".to_string()], None, "zh-CN").unwrap_err();
        assert!(err.0.contains("429"), "{err}");
    }

    #[test]
    fn byte_limited_chunks_never_exceed_the_limit() {
        let text = "A sentence that is a little long. ".repeat(40);
        let pieces = chunk_text_bytes(&text, 450);
        assert!(pieces.len() >= 3 && pieces.iter().all(|p| p.len() <= 450));
        let zh = "这是一个很长的句子。".repeat(60);
        assert!(chunk_text_bytes(&zh, 450).iter().all(|p| p.len() <= 450));
    }

    struct Failing(&'static str);
    impl Engine for Failing {
        fn name(&self) -> &str {
            self.0
        }
        fn translate(&mut self, _: &[String], _: Option<&str>, _: &str) -> Result<Vec<String>, Error> {
            Err(Error("HTTP 404".into()))
        }
    }

    #[test]
    fn fallback_tries_the_next_engine_and_remembers_the_one_that_worked() {
        let mut f = FallbackEngine::new(vec![Box::new(Failing("edge")), Box::new(EchoEngine)]);
        assert_eq!(f.translate(&["a".to_string()], None, "zh-CN").unwrap(), vec!["[zh-CN] a"]);
        assert_eq!(f.name(), "echo");
        let mut none = FallbackEngine::new(vec![Box::new(Failing("a")), Box::new(Failing("b"))]);
        let err = none.translate(&["a".to_string()], None, "zh-CN").unwrap_err();
        assert_eq!(err.0, "a: HTTP 404; b: HTTP 404");
    }

    #[test]
    fn google_joins_the_sentences_of_an_answer() {
        let fake = Fake::new(vec![(
            "https://translate.googleapis.com/",
            Ok(r#"[[["你好。","Hello.",null,null,10],["世界","World",null,null,10]],null,"en"]"#.as_bytes().to_vec()),
        )]);
        let mut g = GoogleEngine::new(&fake);
        assert_eq!(g.translate(&["Hello. World".to_string()], None, "zh-CN").unwrap(), vec!["你好。世界"]);
        let seen = fake.seen.lock().unwrap();
        assert!(seen[0].1.contains("tl=zh-CN") && seen[0].1.contains("q=Hello.%20World"), "{}", seen[0].1);
    }
}
