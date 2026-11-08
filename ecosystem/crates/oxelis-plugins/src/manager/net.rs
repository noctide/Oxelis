//! Downloads with the system `curl.exe` (part of Windows 10 and later), so that the manager needs
//! no TLS library of its own. What arrives is not trusted until the catalog code has checked it.

use std::process::{Command, Stdio};

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// The proxy of the Windows Internet settings, when switched on and no proxy variable is set
/// (curl reads the variables itself).
fn system_proxy() -> Option<String> {
    if ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"].iter().any(|v| std::env::var_os(v).is_some()) {
        return None;
    }
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let query = |name: &str| {
        let mut cmd = Command::new("reg.exe");
        cmd.args(["query", key, "/v", name]).stdin(Stdio::null()).stderr(Stdio::null());
        let out = quiet(&mut cmd).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines().find(|l| l.contains(name)).map(|l| l.split_whitespace().last().unwrap_or("").to_string())
    };
    parse_proxy(query("ProxyEnable")?.as_str(), &query("ProxyServer")?)
}

/// `ProxyEnable` is 0x1 when on; `ProxyServer` is `host:port` or `http=h:p;https=h:p;...`.
fn parse_proxy(enable: &str, server: &str) -> Option<String> {
    if enable != "0x1" || server.is_empty() {
        return None;
    }
    let pick = server.split(';').find_map(|p| p.strip_prefix("https=")).or_else(|| server.split(';').find(|p| !p.contains('=')))?;
    Some(if pick.contains("://") { pick.to_string() } else { format!("http://{pick}") })
}

#[cfg(test)]
mod tests {
    use super::parse_proxy;

    #[test]
    fn reads_the_windows_proxy_setting() {
        assert_eq!(parse_proxy("0x1", "127.0.0.1:7897").as_deref(), Some("http://127.0.0.1:7897"));
        assert_eq!(parse_proxy("0x1", "http=a:1;https=b:2").as_deref(), Some("http://b:2"));
        assert_eq!(parse_proxy("0x0", "127.0.0.1:7897"), None);
    }
}

/// GETs an https URL (redirects allowed, but only to https) and returns the body, at most `max` bytes.
pub fn get(url: &str, max: usize) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("curl.exe");
    // curl ignores the Windows proxy setting, and a program started from the desktop has no
    // proxy variables, so the handshake to GitHub fails where one is needed: pass it along
    if let Some(p) = system_proxy() {
        cmd.args(["--proxy", &p]);
    }
    cmd.args(["-L", "-sS", "--fail", "--ssl-no-revoke", "--proto", "=https", "--proto-redir", "=https", "--max-time", "180", "--max-filesize", &max.to_string(), url]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = quiet(&mut cmd).output().map_err(|e| format!("cannot run curl.exe ({e}); it ships with Windows 10 and later"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("download failed: {}", why.trim().lines().last().unwrap_or("curl.exe reported an error")));
    }
    if out.stdout.len() > max {
        return Err("the download is larger than allowed".into());
    }
    Ok(out.stdout)
}

/// Hands a verified package of the core app to `oxelis-settings.exe --install <file>` (same folder
/// as this program). It opens no window; exit code 0 means installed.
pub fn hand_to_core(bytes: &[u8], name: &str) -> Result<(), String> {
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("oxelis-settings.exe"))).unwrap_or_default();
    if !exe.is_file() {
        return Err(format!("{} was not found next to the manager", exe.display()));
    }
    let dir = std::env::temp_dir().join("oxelis-plugins");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{name}.oxplugin"));
    std::fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--install").arg(&file);
    let status = quiet(&mut cmd).status();
    let _ = std::fs::remove_file(&file);
    match status.map_err(|e| format!("cannot start {}: {e}", exe.display()))?.code() {
        Some(0) => Ok(()),
        code => Err(format!("oxelis-settings.exe could not install the package (exit code {code:?})")),
    }
}
