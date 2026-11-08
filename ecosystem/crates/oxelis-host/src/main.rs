//! `oxelis-host.exe`: started by an AI client (Claude Desktop, Cursor, ...) as an MCP server.
//! Talks JSON-RPC on stdin/stdout; every tool call is a short run of `oxelis-worker.exe --mcp-call`.
//!
//! Client configuration (Claude Desktop, claude_desktop_config.json):
//!   { "mcpServers": { "oxelis": { "command": "C:\\path\\to\\oxelis-host.exe" } } }

use oxelis_host::{serve, Backend};
use serde_json::Value;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

struct Worker {
    exe: std::path::PathBuf,
}

impl Worker {
    fn run(&self, args: &[&str], stdin: Option<&str>) -> Result<Value, String> {
        let mut cmd = Command::new(&self.exe);
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot start {}: {e}", self.exe.display()))?;
        if let Some(mut pipe) = child.stdin.take() {
            if let Some(text) = stdin {
                let _ = pipe.write_all(text.as_bytes());
            }
        }
        let mut out = String::new();
        if let Some(mut pipe) = child.stdout.take() {
            pipe.read_to_string(&mut out).map_err(|e| e.to_string())?;
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        // the worker prints one JSON document; its last line is the answer (it may log above it)
        let last = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        serde_json::from_str(last).map_err(|_| format!("oxelis-worker answered nothing readable (exit code {:?})", status.code()))
    }
}

impl Backend for Worker {
    fn tools(&mut self) -> Result<Vec<Value>, String> {
        let v = self.run(&["--mcp-tools"], None)?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    fn call(&mut self, name: &str, arguments: &Value) -> Result<Value, String> {
        self.run(&["--mcp-call", name], Some(&arguments.to_string()))
    }
}

fn main() {
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(if cfg!(windows) { "oxelis-worker.exe" } else { "oxelis-worker" }))).unwrap_or_default();
    let mut worker = Worker { exe };
    let stdin = std::io::stdin();
    if let Err(e) = serve(stdin.lock(), std::io::stdout().lock(), &mut worker) {
        eprintln!("oxelis-host: {e}");
        std::process::exit(1);
    }
}
