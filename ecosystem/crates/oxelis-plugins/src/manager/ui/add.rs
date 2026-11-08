//! The "Add plugin" dialog: one box that takes a catalog id, a GitHub address, a zip address or a
//! local folder/zip, a registry choice, and the warning every source except the signed catalog gets
//! before anything is installed.

use super::*;
use oxelis_plugins::source::{self, Bad, Package, Problem, Source};

/// A package that was read and checked, waiting for the user's decision.
pub(super) struct Pending {
    pkg: Package,
    origin: String,
}

pub(super) struct Add {
    text: String,
    /// 0 nothing, 1 the main box, 2 the custom registry box
    focus: u8,
    help: bool,
    dropdown: bool,
    reg_text: String,
    /// the custom radio is chosen (not yet applied until "use")
    reg_custom: bool,
    err: Option<String>,
    fetching: bool,
    pending: Option<Pending>,
}

pub(super) fn problem_text(p: &Problem) -> String {
    match p {
        Problem::NotFound => tr("add.err.notfound"),
        Problem::NoManifest => tr("add.err.nomanifest"),
        Problem::Network(e) => trf("add.err.network", &[e]),
        Problem::TooLarge => tr("add.err.toolarge"),
        Problem::Invalid(e) => trf("add.err.invalid", &[e]),
    }
}

/// `github a/b` → "GitHub a/b"; shown on the Installed tab and in the warning.
pub(super) fn origin_label(kind: &str, value: &str) -> String {
    match kind {
        "github" => trf("src.github", &[&value]),
        "url" => trf("src.url", &[&value]),
        "local" => trf("src.local", &[&value]),
        "registry" => tr("src.registry"),
        _ => value.to_string(),
    }
}

fn download(src: &Source, url: &str) -> Result<Vec<u8>, Problem> {
    if !source::download_allowed(src, url) {
        return Err(Problem::Invalid(format!("address not allowed: {url}")));
    }
    net::get(url, source::MAX_PACKAGE).map_err(|e| if e.contains("404") { Problem::NotFound } else { Problem::Network(e) })
}

/// Runs on a worker thread: gets the package of `src` (or of a custom registry's entry) and checks it.
fn fetch(src: Source, entry: Option<Entry>, registry: String) -> Result<Pending, Problem> {
    if let Some(e) = entry {
        let bytes = download(&Source::Url(e.url.clone()), &e.url)?;
        catalog::verify_archive(&e, &bytes).map_err(Problem::Invalid)?;
        let pkg = Package::from_zip(&bytes, None)?;
        return Ok(Pending { pkg, origin: format!("registry {registry}") });
    }
    let pkg = match &src {
        Source::Local(path) => Package::from_path(path)?,
        Source::GitHub { subdir, .. } => {
            let urls = source::download_urls(&src);
            let mut last = Problem::NotFound;
            let mut bytes = None;
            for u in &urls {
                match download(&src, u) {
                    Ok(b) => {
                        bytes = Some(b);
                        break;
                    }
                    Err(Problem::NotFound) => last = Problem::NotFound,
                    Err(e) => return Err(e),
                }
            }
            Package::from_zip(&bytes.ok_or(last)?, subdir.as_deref())?
        }
        Source::Url(u) => Package::from_zip(&download(&src, u)?, None)?,
        Source::Catalog(_) => return Err(Problem::NotFound),
    };
    Ok(Pending { pkg, origin: source::origin_of(&src) })
}

fn tail(cv: &mut Canvas, s: &str, size: f32, maxw: f32) -> String {
    let mut t = s.to_string();
    while cv.tw(&t, size, false) > maxw && t.chars().count() > 1 {
        t.remove(0);
    }
    t
}

fn lines(cv: &mut Canvas, ls: &[String], x: f32, y: &mut f32, size: f32, col: Color) {
    for l in ls {
        cv.text(l, x, *y, size, false, col);
        *y += size + 7.0;
    }
}

impl Add {
    pub(super) fn close_dropdown(&mut self) {
        self.dropdown = false;
        self.focus = 1;
    }
}

impl App {
    pub(super) fn add_open(&mut self, text: &str) {
        self.add = Some(Add { text: text.to_string(), focus: 1, help: false, dropdown: false, reg_text: self.cfg.registry.clone(), reg_custom: self.cfg.use_custom, err: None, fetching: false, pending: None });
    }

    pub(super) fn add_drop(&mut self, path: &str) {
        match self.add.as_mut() {
            Some(a) if !a.fetching && a.pending.is_none() => {
                a.text = path.to_string();
                a.err = None;
            }
            Some(_) => {}
            None => self.add_open(path),
        }
    }

    pub(super) fn add_paste(&mut self, text: &str) {
        let one: String = text.lines().next().unwrap_or("").trim().to_string();
        if let Some(a) = self.add.as_mut() {
            match a.focus {
                1 => a.text.push_str(&one),
                2 => a.reg_text.push_str(&one),
                _ => {}
            }
            a.err = None;
        }
    }

    /// The text of the focused box (for Ctrl+C).
    pub(super) fn add_field(&self) -> Option<String> {
        let a = self.add.as_ref()?;
        match a.focus {
            1 if !a.text.is_empty() => Some(a.text.clone()),
            2 if !a.reg_text.is_empty() => Some(a.reg_text.clone()),
            _ => None,
        }
    }

    /// Escape: close the dropdown first, then the dialog. False when there is no dialog.
    pub(super) fn add_escape(&mut self) -> bool {
        match self.add.as_mut() {
            None => false,
            Some(a) if a.dropdown => {
                a.dropdown = false;
                true
            }
            Some(a) if a.fetching => true,
            Some(_) => {
                self.add = None;
                true
            }
        }
    }

    pub(super) fn add_char(&mut self, ch: char) {
        let Some(a) = self.add.as_mut() else { return };
        let field = match a.focus {
            1 => &mut a.text,
            2 => &mut a.reg_text,
            _ => return,
        };
        match ch {
            '\u{8}' => {
                field.pop();
            }
            '\r' => {
                let hwnd = MAIN.load(Ordering::SeqCst) as HWND;
                if a.focus == 2 {
                    self.add_registry();
                } else {
                    self.add_go(hwnd);
                }
                return;
            }
            c if !c.is_control() => field.push(c),
            _ => return,
        }
        a.err = None;
    }

    pub(super) fn add_click(&mut self, hwnd: HWND, hit: Hit) {
        let Some(a) = self.add.as_mut() else { return };
        match hit {
            Hit::AddField => a.focus = 1,
            Hit::RegField => a.focus = 2,
            Hit::AddHelp => a.help = !a.help,
            Hit::AddReg => a.dropdown = !a.dropdown,
            Hit::AddClose => {
                if !a.fetching {
                    self.add = None;
                }
            }
            Hit::RegOfficial => {
                a.reg_custom = false;
                a.dropdown = false;
                if self.cfg.use_custom {
                    self.cfg.use_custom = false;
                    let _ = self.cfg.save(&self.root);
                    self.fetch_index();
                }
            }
            Hit::RegCustom => {
                a.reg_custom = true;
                a.focus = 2;
            }
            Hit::RegUse => self.add_registry(),
            Hit::AddGo => self.add_go(hwnd),
            Hit::AddBack => {
                a.pending = None;
                a.err = None;
            }
            Hit::AddForce => self.add_install(),
            _ => {}
        }
    }

    /// Applies the custom registry address typed in the dropdown and loads its list.
    fn add_registry(&mut self) {
        let Some(a) = self.add.as_mut() else { return };
        let url = a.reg_text.trim().to_string();
        if !source::valid_registry(&url) {
            a.err = Some(tr("add.err.registry"));
            return;
        }
        a.dropdown = false;
        a.err = None;
        self.cfg.registry = url;
        self.cfg.use_custom = true;
        let _ = self.cfg.save(&self.root);
        self.fetch_index();
    }

    pub(super) fn add_go(&mut self, hwnd: HWND) {
        let Some(a) = self.add.as_mut() else { return };
        if a.fetching || a.pending.is_some() {
            return;
        }
        let src = match source::parse_input(&a.text) {
            Ok(s) => s,
            Err(Bad::Empty) => return,
            Err(Bad::Unsupported) => {
                a.err = Some(tr("add.err.unsupported"));
                return;
            }
        };
        if self.busy {
            return;
        }
        let mut entry = None;
        if let Source::Catalog(id) = &src {
            match self.entries.iter().find(|e| &e.id == id).cloned() {
                None => {
                    a.err = Some(if self.loaded && self.index_error.is_none() { trf("add.err.noid", &[id]) } else { tr("add.err.noindex") });
                    return;
                }
                Some(e) if self.verified => {
                    // the signed catalog: the usual path
                    self.add = None;
                    self.install_entry(hwnd, e);
                    return;
                }
                Some(e) => entry = Some(e),
            }
        }
        a.err = None;
        a.fetching = true;
        self.busy = true;
        let registry = self.cfg.registry.clone();
        std::thread::spawn(move || post(Msg::Fetched(fetch(src, entry, registry))));
    }

    /// A custom registry's entry goes through the same warning as any other source.
    pub(super) fn add_entry(&mut self, hwnd: HWND, e: &Entry) {
        self.add_open(&e.id);
        self.add_go(hwnd);
    }

    pub(super) fn add_fetched(&mut self, r: Result<Pending, Problem>) {
        self.busy = false;
        let Some(a) = self.add.as_mut() else { return };
        a.fetching = false;
        match r {
            Ok(p) => a.pending = Some(p),
            Err(e) => a.err = Some(problem_text(&e)),
        }
    }

    fn add_install(&mut self) {
        let Some(a) = self.add.as_mut() else { return };
        let Some(p) = a.pending.as_ref() else { return };
        match source::install_package(&self.root, &p.pkg, &p.origin) {
            Ok(_) => {
                let name = p.pkg.manifest.name.clone();
                self.add = None;
                self.tab = 1;
                self.scroll = [0.0; 2];
                self.reload_installed();
                self.say(trf("add.ok", &[&name]), false);
            }
            Err(e) => {
                a.pending = None;
                a.err = Some(trf("add.err.invalid", &[&e]));
            }
        }
    }

    pub(super) fn draw_add(&mut self, cv: &mut Canvas, w: f32, h: f32) {
        let Some(a) = self.add.take() else { return };
        let (p, s) = (cv.p, cv.s);
        // the page behind is finished and dimmed; nothing of it stays clickable or selectable
        cv.fonts.flush(&mut cv.pm);
        cv.runs.clear();
        cv.hits.clear();
        cv.clip = (0.0, h * s);
        cv.band(0.0, 0.0, w, h, Color::from_rgba(0.0, 0.0, 0.0, if self.dark { 0.55 } else { 0.38 }).unwrap_or(p.text));
        cv.hit(0.0, 0.0, w, h, Hit::Modal);
        let mw = (w - 48.0).min(600.0);
        let x0 = (w - mw) / 2.0;
        let pad = 24.0;
        let (ix, iw) = (x0 + pad, mw - 2.0 * pad);
        let y0 = 56.0;
        if let Some(pend) = &a.pending {
            self.draw_warn(cv, pend, a.err.as_deref(), x0, y0, mw);
            self.add = Some(a);
            return;
        }
        // ---- measure
        let desc = cv.wrap(&tr("add.desc"), 13.0, false, iw);
        let err = a.err.as_ref().map(|e| cv.wrap(e, 12.5, false, iw));
        let mut help: Vec<String> = vec![];
        if a.help {
            for n in 1..=5 {
                help.extend(cv.wrap(&tr(&format!("add.help.{n}")), 12.5, false, iw - 28.0));
            }
            help.extend(cv.wrap(&tr("add.help.note"), 12.5, false, iw - 28.0));
        }
        let help_h = if a.help { help.len() as f32 * 19.5 + 24.0 } else { 0.0 };
        let card_h = pad + 28.0 + desc.len() as f32 * 20.0 + 12.0 + 42.0 + err.as_ref().map_or(0.0, |e| e.len() as f32 * 19.0 + 8.0) + 16.0 + 32.0 + if a.help { 10.0 + help_h } else { 0.0 } + 22.0 + 36.0 + pad;
        cv.boxed(x0, y0, mw, card_h, 12.0, p.bg, p.border);
        // ---- title
        let mut y = y0 + pad;
        cv.text(&tr("add.title"), ix, y, 16.0, true, p.text);
        let hot = cv.hit(x0 + mw - pad - 22.0, y - 4.0, 28.0, 28.0, Hit::AddClose);
        cv.text("×", x0 + mw - pad - 14.0, y - 1.0, 18.0, false, if hot { p.text } else { p.sec });
        y += 28.0;
        lines(cv, &desc, ix, &mut y, 13.0, p.sec);
        y += 12.0 - 7.0 + 7.0;
        // ---- the box
        let hot = cv.hit(ix, y, iw, 42.0, Hit::AddField);
        cv.boxed(ix, y, iw, 42.0, 8.0, p.card, if a.focus == 1 { p.accent } else if hot { p.sec } else { p.border });
        if a.text.is_empty() {
            let hint = cv.fit(&tr("add.hint"), 14.0, false, iw - 28.0);
            cv.text(&hint, ix + 14.0, y + 11.0, 14.0, false, p.off);
        } else {
            let t = tail(cv, &a.text, 14.0, iw - 30.0);
            cv.text(&t, ix + 14.0, y + 11.0, 14.0, false, p.text);
        }
        if a.focus == 1 {
            let cx = ix + 14.0 + if a.text.is_empty() { 0.0 } else { let t = tail(cv, &a.text, 14.0, iw - 30.0); cv.tw(&t, 14.0, false) };
            cv.band(cx + 1.0, y + 11.0, 1.5 / s, 20.0, p.text);
        }
        y += 42.0;
        if let Some(e) = &err {
            y += 8.0;
            for l in e {
                cv.text(l, ix, y, 12.5, false, p.warn);
                y += 19.0;
            }
        }
        y += 16.0;
        // ---- guide toggle (left) and registry (right)
        let g = format!("{}  {}", if a.help { "v" } else { ">" }, tr("add.help"));
        let gw = cv.tw(&g, 13.0, false);
        let hot = cv.hit(ix, y, gw + 8.0, 32.0, Hit::AddHelp);
        cv.text(&g, ix, y + 7.0, 13.0, false, if hot { p.text } else { p.sec });
        let label = format!("{}  {}  {}", tr("add.registry"), if self.cfg.use_custom { tr("add.reg.custom") } else { tr("add.reg.official.short") }, if a.dropdown { "^" } else { "v" });
        let lw = cv.tw(&label, 12.5, false) + 28.0;
        let (rx, ry) = (ix + iw - lw, y);
        let hot = cv.hit(rx, ry, lw, 32.0, Hit::AddReg);
        cv.boxed(rx, ry, lw, 32.0, 8.0, if hot { p.hover } else { p.card }, p.border);
        cv.text(&label, rx + 14.0, ry + 7.0, 12.5, false, p.text);
        y += 32.0;
        if a.help {
            y += 10.0;
            cv.boxed(ix, y, iw, help_h, 8.0, p.soft, p.border);
            let mut ty = y + 12.0;
            for l in &help {
                cv.text(l, ix + 14.0, ty, 12.5, false, p.text);
                ty += 19.5;
            }
            y += help_h;
        }
        y += 22.0;
        // ---- buttons
        let go = if a.fetching { tr("add.fetching") } else { tr("add.go") };
        let (cancel, gw2) = (tr("add.cancel"), cv.tw(&go, 13.0, false) + 44.0);
        let cw = cv.tw(&cancel, 13.0, false) + 36.0;
        cv.button(ix + iw - gw2, y, gw2, 36.0, &go, Hit::AddGo, Look::Primary, !a.fetching && !a.text.trim().is_empty());
        cv.button(ix + iw - gw2 - 10.0 - cw, y, cw, 36.0, &cancel, Hit::AddClose, Look::Plain, !a.fetching);
        // ---- registry dropdown, over everything
        if a.dropdown {
            cv.fonts.flush(&mut cv.pm);
            let dw = 380.0f32.min(iw);
            let hint = cv.wrap(&tr("add.reg.hint"), 12.0, false, dw - 32.0);
            let extra = if a.reg_custom { 46.0 + hint.len() as f32 * 18.0 + 10.0 } else { 0.0 };
            let dh = 12.0 + 2.0 * 38.0 + extra + 8.0;
            let (dx, dy) = (rx + lw - dw, ry + 38.0);
            cv.boxed(dx, dy, dw, dh, 10.0, p.card, p.border);
            let mut yy = dy + 12.0;
            for (custom, label, hit) in [(false, tr("add.reg.official"), Hit::RegOfficial), (true, tr("add.reg.custom"), Hit::RegCustom)] {
                let on = a.reg_custom == custom;
                let hot = cv.hit(dx + 6.0, yy, dw - 12.0, 38.0, hit);
                if hot {
                    cv.fill(dx + 6.0, yy, dw - 12.0, 38.0, 6.0, p.hover);
                }
                cv.fill(dx + 18.0, yy + 11.0, 16.0, 16.0, 8.0, if on { p.accent } else { p.border });
                cv.fill(dx + 19.5, yy + 12.5, 13.0, 13.0, 6.5, p.card);
                if on {
                    cv.fill(dx + 22.5, yy + 15.5, 7.0, 7.0, 3.5, p.accent);
                }
                let l = cv.fit(&label, 13.0, false, dw - 62.0);
                cv.text(&l, dx + 44.0, yy + 10.0, 13.0, false, p.text);
                yy += 38.0;
            }
            if a.reg_custom {
                let fw = dw - 32.0 - 64.0;
                cv.boxed(dx + 16.0, yy + 4.0, fw, 34.0, 6.0, p.bg, if a.focus == 2 { p.accent } else { p.border });
                cv.hit(dx + 16.0, yy + 4.0, fw, 34.0, Hit::RegField);
                if a.reg_text.is_empty() {
                    cv.text("https://…/index.json", dx + 26.0, yy + 11.0, 13.0, false, p.off);
                } else {
                    let t = tail(cv, &a.reg_text, 13.0, fw - 20.0);
                    cv.text(&t, dx + 26.0, yy + 11.0, 13.0, false, p.text);
                }
                cv.button(dx + 16.0 + fw + 8.0, yy + 4.0, 56.0, 34.0, &tr("add.reg.use"), Hit::RegUse, Look::Primary, source::valid_registry(a.reg_text.trim()));
                yy += 46.0;
                for l in &hint {
                    cv.text(l, dx + 16.0, yy, 12.0, false, p.sec);
                    yy += 18.0;
                }
            }
        }
        self.add = Some(a);
    }

    fn draw_warn(&mut self, cv: &mut Canvas, pend: &Pending, err: Option<&str>, x0: f32, y0: f32, mw: f32) {
        let p = cv.p;
        let pad = 24.0;
        let (ix, iw) = (x0 + pad, mw - 2.0 * pad);
        let m = &pend.pkg.manifest;
        let (kind, value) = pend.origin.split_once(' ').unwrap_or(("", &pend.origin));
        let src = origin_label(kind, value);
        let body = cv.wrap(&tr("add.warn.body"), 13.0, false, iw);
        let perms = permission_tags(&m.permissions.net, m.permissions.clipboard, m.permissions.ml);
        let src_lines = cv.wrap(&src.clone(), 12.5, false, iw - 28.0);
        let err_lines = err.map(|e| cv.wrap(e, 12.5, false, iw));
        let info_h = 14.0 + 22.0 + src_lines.len() as f32 * 19.5 + 8.0 + 20.0 + perms.len() as f32 * 19.5 + 14.0;
        let card_h = pad + 28.0 + body.len() as f32 * 20.0 + 14.0 + info_h + err_lines.as_ref().map_or(0.0, |e| e.len() as f32 * 19.0 + 10.0) + 22.0 + 36.0 + pad;
        cv.boxed(x0, y0, mw, card_h, 12.0, p.bg, p.border);
        let mut y = y0 + pad;
        cv.text(&tr("add.warn.title"), ix, y, 16.0, true, p.warn);
        y += 28.0;
        lines(cv, &body, ix, &mut y, 13.0, p.sec);
        y += 14.0 - 7.0;
        cv.boxed(ix, y, iw, info_h, 8.0, p.soft, p.border);
        let mut ty = y + 14.0;
        let head = format!("{}  {}", m.name, m.version);
        let head = cv.fit(&head, 14.0, true, iw - 28.0);
        cv.text(&head, ix + 14.0, ty, 14.0, true, p.text);
        ty += 22.0;
        for l in &src_lines {
            cv.text(l, ix + 14.0, ty, 12.5, false, p.text);
            ty += 19.5;
        }
        ty += 8.0;
        cv.text(&tr("add.warn.perms"), ix + 14.0, ty, 12.5, true, p.text);
        ty += 20.0;
        for t in &perms {
            cv.text(&format!("•  {t}"), ix + 14.0, ty, 12.5, false, p.text);
            ty += 19.5;
        }
        y += info_h;
        if let Some(e) = &err_lines {
            y += 10.0;
            for l in e {
                cv.text(l, ix, y, 12.5, false, p.warn);
                y += 19.0;
            }
        }
        y += 22.0;
        let (back, go) = (tr("add.back"), tr("add.warn.install"));
        let (bw, gw) = (cv.tw(&back, 13.0, false) + 36.0, cv.tw(&go, 13.0, false) + 44.0);
        cv.button(ix + iw - gw, y, gw, 36.0, &go, Hit::AddForce, Look::Danger, true);
        cv.button(ix + iw - gw - 10.0 - bw, y, bw, 36.0, &back, Hit::AddBack, Look::Plain, true);
    }
}
