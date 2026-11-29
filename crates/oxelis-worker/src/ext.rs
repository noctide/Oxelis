//! The plugin interface (docs/design.md, "Plugin interface"). The core ships no plugin and knows no
//! scripting engine: a plugin is a folder in `<config>/plugins/` holding a `plugin.txt` and a program.
//! The worker runs the program with the picture on stdin (PNG) and shows what it prints on stdout in
//! the result panel. Everything else (what the program is written in, models, networks) is its own.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The version of this contract, passed to the program in `OXELIS_PLUGIN_API`.
pub const API: u32 = 1;
/// A program that prints more than this is cut off.
const MAX_OUTPUT: usize = 1 << 20;
const DEFAULT_TIMEOUT: u64 = 30;
const MAX_TIMEOUT: u64 = 120;
const MAX_PLUGINS: usize = 8;
pub const MANIFEST: &str = "plugin.txt";

/// One plugin, as its `plugin.txt` describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    /// The tooltip, and the first letter is the button.
    pub name: String,
    /// The folder of the plugin; the program runs in it.
    pub dir: PathBuf,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub timeout: Duration,
}

/// A command inside the plugin folder: no absolute path, no drive letter and no `..`, in either
/// separator. Checked by shape rather than by the host platform, because the worker is a Windows
/// program but its tests also run on Linux.
fn program(cmd: &str) -> Option<&Path> {
    if cmd.starts_with('/') || cmd.starts_with('\\') || cmd.as_bytes().get(1) == Some(&b':') {
        return None;
    }
    if cmd.split(['/', '\\']).any(|part| part == "..") {
        return None;
    }
    Some(Path::new(cmd))
}

/// Reads a manifest: `key = value` lines, `#` starts a comment. `name` and `command` are required;
/// `args` (separated by spaces) and `timeout` (seconds) are optional. A relative `command` is
/// relative to the plugin folder, and may not climb out of it.
pub fn parse(text: &str, dir: &Path) -> Result<Plugin, String> {
    let (mut name, mut command, mut args, mut timeout) = (None, None, Vec::new(), DEFAULT_TIMEOUT);
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { return Err(format!("line {}: expected key = value", n + 1)) };
        let v = v.trim();
        match k.trim() {
            "name" => name = Some(v.to_string()),
            "command" => command = Some(v.to_string()),
            "args" => args = v.split_whitespace().map(str::to_string).collect(),
            "timeout" => timeout = v.parse::<u64>().map_err(|_| format!("line {}: timeout is a number of seconds", n + 1))?.clamp(1, MAX_TIMEOUT),
            _ => {} // keys of a later version are ignored
        }
    }
    let name = name.filter(|s| !s.is_empty()).ok_or("name is missing")?;
    let command = command.filter(|s| !s.is_empty()).ok_or("command is missing")?;
    let path = program(&command).ok_or("command may not leave the plugin folder")?;
    Ok(Plugin { name, dir: dir.to_path_buf(), command: dir.join(path), args, timeout: Duration::from_secs(timeout) })
}

/// The plugins in `root`, by folder name. A folder that does not parse is skipped.
pub fn scan(root: &Path) -> Vec<Plugin> {
    let Ok(read) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = read.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    let mut out = Vec::new();
    for d in dirs {
        if !oxelis_ipc::config::plugin_enabled(&d) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(d.join(MANIFEST)) else { continue };
        match parse(&text, &d) {
            Ok(p) => out.push(p),
            Err(e) => eprintln!("plugin {}: {e}", d.display()),
        }
        if out.len() == MAX_PLUGINS {
            break;
        }
    }
    out
}

/// The folder the plugins live in.
pub fn root() -> PathBuf {
    oxelis_ipc::config::dir().join("plugins")
}

/// The installed plugins, read once.
#[cfg(not(test))]
pub fn installed() -> &'static [Plugin] {
    static ALL: std::sync::OnceLock<Vec<Plugin>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| if oxelis_ipc::config::extensions_enabled() { scan(&root()) } else { Vec::new() })
}

#[cfg(test)]
pub fn installed() -> &'static [Plugin] {
    &[]
}

/// Runs the plugin on a picture and returns the lines it printed.
pub fn run(p: &Plugin, png: Vec<u8>) -> Result<Vec<String>, String> {
    let mut cmd = Command::new(&p.command);
    cmd.args(&p.args).current_dir(&p.dir).env("OXELIS_PLUGIN_API", API.to_string()).envs(settings(&p.dir)).env_remove("NoDefaultCurrentDirectoryInExePath").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", p.command.display()))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let mut stderr = child.stderr.take().ok_or("no stderr")?;
    // each pipe has a thread of its own, so that a full pipe cannot block the program
    std::thread::spawn(move || {
        let _ = stdin.write_all(&png);
    });
    let out = std::thread::spawn(move || read_capped(&mut stdout));
    let err = std::thread::spawn(move || read_capped(&mut stderr));
    let deadline = Instant::now() + p.timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{}: no answer in {} s", p.name, p.timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if !status.success() {
        let msg = String::from_utf8_lossy(&err);
        let msg = msg.trim();
        return Err(if msg.is_empty() { format!("{}: exit code {}", p.name, status.code().unwrap_or(-1)) } else { format!("{}: {msg}", p.name) });
    }
    Ok(lines(&out))
}

/// The values the user chose on the plugin's settings page (`settings.txt`), as
/// `OXELIS_SETTING_<KEY>` variables.
fn settings(dir: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(dir.join("settings.txt")) else { return Vec::new() };
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (format!("OXELIS_SETTING_{}", k.trim().to_ascii_uppercase()), v.trim().to_string())).collect()
}

fn read_capped(r: &mut impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = r.take(MAX_OUTPUT as u64).read_to_end(&mut buf);
    // drain the rest so that the program is not stuck on a full pipe
    let _ = std::io::copy(r, &mut std::io::sink());
    buf
}

/// Output text as lines of the result panel.
fn lines(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_end();
    if text.is_empty() {
        return vec![String::new()];
    }
    text.lines().map(|l| l.trim_end_matches('\r').to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        PathBuf::from("C:/plugins/demo")
    }

    #[test]
    fn a_manifest_names_the_program_and_its_limits() {
        let p = parse("# demo\nname = Translate\ncommand = run.exe\nargs = --to  zh\ntimeout = 500\nfuture = 1\n", &dir()).unwrap();
        assert_eq!(p.name, "Translate");
        assert_eq!(p.command, dir().join("run.exe"));
        assert_eq!(p.args, ["--to", "zh"]);
        assert_eq!(p.timeout, Duration::from_secs(MAX_TIMEOUT), "capped");
        assert_eq!(parse("name=a\ncommand=b", &dir()).unwrap().timeout, Duration::from_secs(DEFAULT_TIMEOUT));
    }

    #[test]
    fn a_bad_manifest_is_refused_with_a_reason() {
        assert!(parse("command = a", &dir()).unwrap_err().contains("name"));
        assert!(parse("name = a", &dir()).unwrap_err().contains("command"));
        assert!(parse("name = a\ncommand = ..\\evil.exe", &dir()).unwrap_err().contains("leave"));
        assert!(parse("name = a\ncommand = C:\\evil.exe", &dir()).unwrap_err().contains("leave"));
        assert!(parse("name = a\ncommand = /evil.exe", &dir()).unwrap_err().contains("leave"));
        assert!(parse("name = a\ncommand = sub/../evil.exe", &dir()).unwrap_err().contains("leave"));
        assert!(parse("name = a\ncommand = sub\\run.exe", &dir()).is_ok(), "a subfolder stays inside");
        assert!(parse("name = a\ncommand = b\ntimeout = soon", &dir()).is_err());
        assert!(parse("just words", &dir()).unwrap_err().contains("line 1"));
    }

    #[test]
    fn plugins_are_found_by_folder_and_bad_ones_skipped() {
        let root = std::env::temp_dir().join(format!("oxelis-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (d, body) in [("b", "name=B\ncommand=b.exe"), ("a", "name=A\ncommand=a.exe"), ("bad", "nothing")] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join(MANIFEST), body).unwrap();
        }
        std::fs::create_dir_all(root.join("empty")).unwrap();
        let names: Vec<String> = scan(&root).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["A", "B"]);
        assert!(scan(&root.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn saved_settings_become_variables() {
        let d = std::env::temp_dir().join(format!("oxelis-ext-set-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("settings.txt"), "lang = zh\nauto=on\n").unwrap();
        assert_eq!(settings(&d), [("OXELIS_SETTING_LANG".to_string(), "zh".to_string()), ("OXELIS_SETTING_AUTO".to_string(), "on".to_string())]);
        assert!(settings(&d.join("none")).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn output_becomes_lines() {
        assert_eq!(lines(b"a\r\nb\n\n"), ["a", "b"]);
        assert_eq!(lines(b""), [""]);
    }

    #[cfg(windows)]
    #[test]
    fn a_script_in_the_plugin_folder_is_found_even_when_the_machine_hides_the_current_folder() {
        let d = std::env::temp_dir().join(format!("oxelis-ext-cwd-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("hi.cmd"), "@echo off
echo found
").unwrap();
        std::env::set_var("NoDefaultCurrentDirectoryInExePath", "1");
        let p = Plugin { name: "cwd".into(), dir: d.clone(), command: "cmd".into(), args: vec!["/c".into(), "hi.cmd".into()], timeout: Duration::from_secs(10) };
        assert_eq!(run(&p, vec![]).unwrap(), ["found"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(windows)]
    #[test]
    fn a_program_gets_the_picture_and_its_answer_comes_back() {
        // cmd's `findstr` echoes stdin lines that match; the PNG bytes are irrelevant, the pipe is the point
        let p = Plugin { name: "echo".into(), dir: std::env::temp_dir(), command: "cmd".into(), args: vec!["/c".into(), "echo".into(), "hello".into()], timeout: Duration::from_secs(10) };
        assert_eq!(run(&p, vec![0; 1 << 20]).unwrap(), ["hello"]);
        let fail = Plugin { args: vec!["/c".into(), "exit".into(), "3".into()], ..p.clone() };
        assert!(run(&fail, vec![]).unwrap_err().contains("exit code 3"));
        let slow = Plugin { args: vec!["/c".into(), "ping".into(), "-n".into(), "6".into(), "127.0.0.1".into()], timeout: Duration::from_secs(1), ..p };
        assert!(run(&slow, vec![]).unwrap_err().contains("no answer"));
        assert!(run(&Plugin { command: "no-such-program".into(), ..slow }, vec![]).is_err());
    }
}
