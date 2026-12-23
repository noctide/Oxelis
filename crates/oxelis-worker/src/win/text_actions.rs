use std::process::Command;
use std::time::Duration;

pub(super) struct Button {
    plugin: String,
    action: String,
    panel: bool,
    pub(super) label: String,
}

pub(super) struct Reply {
    pub(super) copy: Option<String>,
    pub(super) notice: String,
    pub(super) panel: Option<Vec<String>>,
}

pub(super) fn buttons(runtime: &str) -> Vec<Button> {
    if runtime.is_empty() || !host().is_ok_and(|p| p.is_file()) {
        return Vec::new();
    }
    runtime.lines().filter_map(|line| {
        let (kind, value) = line.split_once('=')?;
        if !matches!(kind, "text_action" | "text_panel") { return None; }
        let mut fields = value.splitn(3, '\t');
        let (plugin, action, label) = (fields.next()?, fields.next()?, fields.next()?);
        if plugin.is_empty() || action.is_empty() || label.is_empty() {
            return None;
        }
        Some(Button { plugin: plugin.into(), action: action.into(), panel: kind == "text_panel", label: label.into() })
    }).take(6).collect()
}

impl Button {
    pub(super) fn command(&self) -> Result<Command, String> {
        let mut cmd = Command::new(host()?);
        cmd.args([if self.panel { "--text-panel" } else { "--text-action" }, &self.plugin, &self.action, &oxelis_i18n::current()]);
        Ok(cmd)
    }
}

pub(super) fn run(cmd: Command, text: String) -> Result<Reply, String> {
    if text.len() > 512 * 1024 {
        return Err("OCR result exceeds 512 KiB".into());
    }
    let bytes = crate::ext::run_child(cmd, text.into_bytes(), "oxelis-plugind", Duration::from_secs(8))?;
    let output = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let mut fields = output.splitn(3, '\n');
    match (fields.next(), fields.next(), fields.next()) {
        (Some("1"), Some(notice), Some(text)) => Ok(Reply { copy: Some(text.into()), notice: notice.into(), panel: None }),
        (Some("0"), Some(notice), Some("")) => Ok(Reply { copy: None, notice: notice.into(), panel: None }),
        (Some("2"), Some(""), Some(text)) if text.is_empty() || text.ends_with('\n') =>
            Ok(Reply { copy: None, notice: String::new(), panel: Some(text.split_terminator('\n').map(str::to_owned).collect()) }),
        _ => Err("invalid reply from oxelis-plugind".into()),
    }
}

pub(super) fn recognize(provider: &(String, String), bgra: &[u8], w: usize, h: usize, language: Option<&str>) -> Result<Vec<String>, String> {
    let mut cmd = Command::new(host()?);
    let mut factor = 1;
    while w.div_ceil(factor) * h.div_ceil(factor) > 1024 * 1024 {
        factor += 1;
    }
    let (pixels, width, height) = crate::ocr::downscale(bgra, w, h, factor);
    cmd.args(["--ocr", &provider.0, &provider.1, &oxelis_i18n::current(), language.unwrap_or(""), &width.to_string(), &height.to_string()]);
    let bytes = crate::ext::run_child(cmd, pixels, "oxelis-plugind", Duration::from_secs(8))?;
    let out = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    if !out.is_empty() && (!out.ends_with('\n') || out.contains(['\0', '\r'])) {
        return Err("invalid OCR provider reply".into());
    }
    Ok(out.split_terminator('\n').map(str::to_owned).collect())
}

fn host() -> Result<std::path::PathBuf, String> {
    std::env::current_exe().map(|p| p.with_file_name("oxelis-plugind.exe")).map_err(|e| e.to_string())
}
