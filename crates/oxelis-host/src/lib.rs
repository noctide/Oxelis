//! The Model Context Protocol over stdio, as much of it as tools need: JSON-RPC 2.0, one message
//! per line. An AI client starts `oxelis-host.exe` and talks to it; the host does no work of its
//! own, it asks a `Backend` (the worker process) for the tool list and for each call, so it stays a
//! few hundred kilobytes and holds no model, no plugin and no screen data.

use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// What the host forwards to.
pub trait Backend {
    /// The tools that may be used now, as MCP tool definitions (`name`, `description`, `inputSchema`).
    fn tools(&mut self) -> Result<Vec<Value>, String>;
    /// Runs a tool; returns the MCP result (`content`, `isError`).
    fn call(&mut self, name: &str, arguments: &Value) -> Result<Value, String>;
}

const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// The answer to one message; `None` for notifications and for answers that need none.
pub fn handle(line: &str, backend: &mut dyn Backend) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(error(Value::Null, -32700, "parse error")),
    };
    if !msg.is_object() {
        return Some(error(Value::Null, -32600, "batches are not supported"));
    }
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id").cloned()?; // a notification (or a stray response): no answer
    let method = method?; // a response to us: nothing to do
    Some(match method {
        "initialize" => {
            // the newest protocol version both sides know
            let asked = msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if SUPPORTED.contains(&asked) { asked } else { SUPPORTED[0] };
            ok(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "oxelis", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Oxelis reads text from the user's screen and translates it. Tools only work while the user has the mcp-server plugin enabled in Oxelis.",
                }),
            )
        }
        "ping" => ok(id, json!({})),
        "tools/list" => match backend.tools() {
            Ok(tools) => ok(id, json!({ "tools": tools })),
            Err(e) => error(id, -32603, &e),
        },
        "tools/call" => {
            let Some(name) = msg.pointer("/params/name").and_then(Value::as_str) else { return Some(error(id, -32602, "tools/call needs a tool name")) };
            let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
            match backend.call(name, &args) {
                Ok(result) => ok(id, result),
                // a failing tool is a result the model can read, not a protocol error
                Err(e) => ok(id, json!({ "content": [{ "type": "text", "text": e }], "isError": true })),
            }
        }
        other => error(id, -32601, &format!("method not found: {other}")),
    })
}

/// Reads messages from `input` until it ends, writing the answers to `output`.
pub fn serve(input: impl BufRead, mut output: impl Write, backend: &mut dyn Backend) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = handle(&line, backend) {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        calls: Vec<(String, Value)>,
    }

    impl Backend for Fake {
        fn tools(&mut self) -> Result<Vec<Value>, String> {
            Ok(vec![json!({ "name": "read_screen_text", "description": "d", "inputSchema": { "type": "object" } })])
        }

        fn call(&mut self, name: &str, arguments: &Value) -> Result<Value, String> {
            self.calls.push((name.to_string(), arguments.clone()));
            match name {
                "boom" => Err("MCP is off".into()),
                _ => Ok(json!({ "content": [{ "type": "text", "text": "hello" }] })),
            }
        }
    }

    fn ask(backend: &mut Fake, msg: Value) -> Option<Value> {
        handle(&msg.to_string(), backend)
    }

    #[test]
    fn the_handshake_picks_a_version_both_know() {
        let mut b = Fake { calls: vec![] };
        let r = ask(&mut b, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2024-11-05" } })).unwrap();
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(r["result"]["serverInfo"]["name"], "oxelis");
        assert!(r["result"]["capabilities"]["tools"].is_object());
        let r = ask(&mut b, json!({ "jsonrpc": "2.0", "id": "x", "method": "initialize", "params": { "protocolVersion": "2099-01-01" } })).unwrap();
        assert_eq!((r["id"].as_str(), r["result"]["protocolVersion"].as_str()), (Some("x"), Some("2025-06-18")));
        // notifications get no answer
        assert!(ask(&mut b, json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        assert_eq!(ask(&mut b, json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" })).unwrap()["result"], json!({}));
    }

    #[test]
    fn tools_are_listed_and_called_through_the_backend() {
        let mut b = Fake { calls: vec![] };
        let r = ask(&mut b, json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })).unwrap();
        assert_eq!(r["result"]["tools"][0]["name"], "read_screen_text");
        let r = ask(&mut b, json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "read_screen_text", "arguments": { "x": 5 } } })).unwrap();
        assert_eq!(r["result"]["content"][0]["text"], "hello");
        assert_eq!(b.calls, vec![("read_screen_text".to_string(), json!({ "x": 5 }))]);
        // missing arguments become an empty object
        ask(&mut b, json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "t" } }));
        assert_eq!(b.calls[1].1, json!({}));
    }

    #[test]
    fn a_failing_tool_is_a_readable_result_and_bad_input_is_a_protocol_error() {
        let mut b = Fake { calls: vec![] };
        let r = ask(&mut b, json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "boom" } })).unwrap();
        assert_eq!((r["result"]["isError"].as_bool(), r["result"]["content"][0]["text"].as_str()), (Some(true), Some("MCP is off")));
        assert_eq!(ask(&mut b, json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {} })).unwrap()["error"]["code"], -32602);
        assert_eq!(ask(&mut b, json!({ "jsonrpc": "2.0", "id": 8, "method": "resources/list" })).unwrap()["error"]["code"], -32601);
        assert_eq!(handle("{not json", &mut b).unwrap()["error"]["code"], -32700);
        assert_eq!(handle("[1,2]", &mut b).unwrap()["error"]["code"], -32600);
        // an answer from the client to us is ignored
        assert!(ask(&mut b, json!({ "jsonrpc": "2.0", "id": 9, "result": {} })).is_none());
    }

    #[test]
    fn serve_answers_line_by_line_and_skips_blank_lines() {
        let mut b = Fake { calls: vec![] };
        let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n";
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, &mut b).unwrap();
        let lines: Vec<&str> = std::str::from_utf8(&out).unwrap().lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("\"id\":1") && lines[1].contains("\"id\":2"));
    }
}
