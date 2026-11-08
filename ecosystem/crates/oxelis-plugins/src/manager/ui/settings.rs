//! The Settings tab of an installed plugin's detail page: the controls its manifest declares
//! (switch, list, slider, number, colour, text, button, headings, notes), stored in the same file
//! the plugin host reads (`<root>/data/<id>.json`, secrets sealed). Layout and value rules are in
//! `oxelis_plugins::form`; this file draws, handles input and saves.

use super::*;
use oxelis_plugins::form;
use oxelis_plugins::{read_settings, unsaved_keys, write_settings, SettingDef, SettingKind};

/// The settings of one plugin as the page holds them.
pub(super) struct Form {
    id: String,
    name: String,
    defs: Vec<SettingDef>,
    /// what is stored (only what the user set; the defaults apply to the rest)
    values: HashMap<String, String>,
    /// a community or dev plugin: settings that open network addresses need a confirmation
    careful: bool,
    net_keys: Vec<String>,
    /// the text box being edited (index into `defs`) and its text
    field: Option<usize>,
    buf: String,
    /// the slider being dragged and the value it had before
    drag: Option<(usize, Option<String>)>,
    /// the open list
    drop: Option<usize>,
    /// sliders of the last frame: (field, logical x, logical width)
    slides: Vec<(usize, f32, f32)>,
}

impl Form {
    fn value(&self, f: usize) -> String {
        let d = &self.defs[f];
        d.effective(self.values.get(&d.key))
    }

    fn keys(&self) -> Vec<String> {
        self.defs.iter().filter(|d| d.kind.stores()).map(|d| d.key.clone()).collect()
    }

    fn secrets(&self) -> Vec<String> {
        self.defs.iter().filter(|d| d.kind.stores() && (d.secret || d.kind == SettingKind::Secret)).map(|d| d.key.clone()).collect()
    }
}

fn main_window() -> HWND {
    MAIN.load(Ordering::SeqCst) as HWND
}

impl App {
    /// Does the installed plugin declare anything to set?
    pub(super) fn has_settings(&self, id: &str) -> bool {
        matches!(self.installed_of(id).map(|x| &x.manifest), Some(Ok(m)) if !m.settings.is_empty())
    }

    /// The detail tab a plugin opens on: its settings when it has some, else the overview.
    pub(super) fn default_dtab(&self, id: &str) -> usize {
        let _ = id;
        0
    }

    /// The detail tabs of a plugin, in the order shown (ids; the settings have a page of their own).
    pub(super) fn detail_tabs(&self, id: &str) -> Vec<usize> {
        let _ = id;
        vec![0, 1, 2, 3]
    }

    /// Makes `self.form` the settings of `id` (saving an edit still open in another plugin's form first).
    fn form_load(&mut self, id: &str) {
        if self.form.as_ref().is_some_and(|f| f.id == id) {
            return;
        }
        self.form_blur(None);
        let Some(x) = self.installed_of(id) else { return };
        let Ok(m) = &x.manifest else { return };
        let careful = x.trust != Trust::Official;
        let form = Form {
            id: id.to_string(),
            name: m.name.clone(),
            defs: m.settings.clone(),
            values: read_settings(&self.root, id),
            careful,
            net_keys: m.permissions.net_from_settings.clone(),
            field: None,
            buf: String::new(),
            drag: None,
            drop: None,
            slides: Vec::new(),
        };
        self.form = Some(form);
    }

    /// Writes the form's values and reads them back; false (and a message) when they did not stay.
    fn form_save(&mut self) -> bool {
        let Some(f) = self.form.as_ref() else { return false };
        let (keys, secret) = (f.keys(), f.secrets());
        let result = write_settings(&self.root, &f.id, &keys, &secret, &f.values);
        let back = read_settings(&self.root, &f.id);
        let bad = unsaved_keys(&keys, &f.values, &back);
        let name = f.name.clone();
        match result {
            Err(e) => {
                self.say(e, true);
                false
            }
            Ok(()) if !bad.is_empty() => {
                let label = f.defs.iter().find(|d| d.key == bad[0]).map_or(bad[0].clone(), |d| d.label.clone());
                let _ = name;
                self.say(trf("set.failed", &[&label]), true);
                false
            }
            Ok(()) => {
                self.say(tr("set.saved"), false);
                true
            }
        }
    }

    /// Stores a new value for field `f` after the checks; false when it was refused (nothing changed).
    fn form_set(&mut self, f: usize, value: String) -> bool {
        let Some(form) = self.form.as_mut() else { return false };
        let def = form.defs[f].clone();
        let old = form.values.get(&def.key).cloned();
        if old.as_deref().unwrap_or("") == value {
            return true;
        }
        if form.net_keys.contains(&def.key) && !value.is_empty() {
            // an address the plugin may contact: it must be one the host would accept
            let Some(host) = oxelis_plugins::request_host(&value) else {
                let t = trf("set.bad.net", &[&def.label]);
                self.say(t, true);
                return false;
            };
            if form.careful && !ask(main_window(), &form.name, &trf("set.net.ask", &[&form.name, &host])) {
                return false;
            }
        }
        let form = self.form.as_mut().expect("form");
        if value.is_empty() {
            form.values.remove(&def.key);
        } else {
            form.values.insert(def.key.clone(), value);
        }
        if self.form_save() {
            return true;
        }
        let form = self.form.as_mut().expect("form");
        match old {
            Some(o) => form.values.insert(def.key.clone(), o),
            None => form.values.remove(&def.key),
        };
        false
    }

    /// Ends the text edit in progress (saving it) and closes the open list, unless `keep` is the control just hit.
    pub(super) fn form_blur(&mut self, keep: Option<Hit>) {
        let Some(form) = self.form.as_mut() else { return };
        if !matches!(keep, Some(Hit::SetDrop(_) | Hit::SetOpt(..))) {
            form.drop = None;
        }
        let Some(f) = form.field else { return };
        if keep == Some(Hit::SetEdit(f)) {
            return;
        }
        form.field = None;
        let text = std::mem::take(&mut form.buf);
        let def = form.defs[f].clone();
        let value = match def.kind {
            SettingKind::Number => match form::clean_number(&def, &text) {
                Some(v) => v,
                None if text.trim().is_empty() => String::new(),
                None => {
                    let t = trf("set.bad.number", &[&def.label]);
                    self.say(t, true);
                    return;
                }
            },
            SettingKind::Color => match form::clean_color(&text) {
                Some(v) => v,
                None if text.trim().is_empty() => String::new(),
                None => {
                    let t = trf("set.bad.color", &[&def.label]);
                    self.say(t, true);
                    return;
                }
            },
            SettingKind::Textarea => text.trim_end().to_string(),
            _ => text.trim().to_string(),
        };
        self.form_set(f, value);
    }

    pub(super) fn form_focused(&self) -> bool {
        self.form.as_ref().is_some_and(|f| f.field.is_some())
    }

    pub(super) fn form_char(&mut self, ch: char) {
        let Some(form) = self.form.as_mut() else { return };
        let Some(f) = form.field else { return };
        match ch {
            '\u{8}' => {
                form.buf.pop();
            }
            '\r' => {
                if form.defs[f].kind == SettingKind::Textarea {
                    form.buf.push('\n');
                } else {
                    self.form_blur(None);
                }
            }
            c if !c.is_control() => form.buf.push(c),
            _ => {}
        }
    }

    pub(super) fn form_paste(&mut self, text: &str) {
        let Some(form) = self.form.as_mut() else { return };
        let Some(f) = form.field else { return };
        if form.defs[f].kind == SettingKind::Textarea {
            form.buf.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
        } else {
            form.buf.push_str(text.lines().next().unwrap_or("").trim());
        }
    }

    /// The text being edited (Ctrl+C).
    pub(super) fn form_text(&self) -> Option<String> {
        self.form.as_ref().filter(|f| f.field.is_some() && !f.buf.is_empty()).map(|f| f.buf.clone())
    }

    /// Escape: drop the edit or close the list. False when there was neither.
    pub(super) fn form_escape(&mut self) -> bool {
        let Some(form) = self.form.as_mut() else { return false };
        let used = form.field.is_some() || form.drop.is_some();
        form.field = None;
        form.buf.clear();
        form.drop = None;
        used
    }

    pub(super) fn form_click(&mut self, hit: Hit) {
        self.form_blur(Some(hit));
        let mouse_x = self.mouse.0;
        let Some(form) = self.form.as_mut() else { return };
        match hit {
            Hit::SetToggle(f) => {
                let v = form::toggled(&form.value(f));
                self.form_set(f, v);
            }
            Hit::SetEdit(f) => {
                if form.field != Some(f) {
                    form.buf = form.values.get(&form.defs[f].key).cloned().unwrap_or_default();
                    form.field = Some(f);
                }
            }
            Hit::SetDrop(f) => form.drop = if form.drop == Some(f) { None } else { Some(f) },
            Hit::SetOpt(f, k) => {
                form.drop = None;
                if let Some((v, _)) = form.defs[f].options.get(k).cloned() {
                    self.form_set(f, v);
                }
            }
            Hit::SetSlide(f) => {
                form.drag = Some((f, form.values.get(&form.defs[f].key).cloned()));
                self.form_drag(mouse_x);
            }
            Hit::SetBtn(f) => {
                if form.defs[f].action != "reset" {
                    return;
                }
                if !ask(main_window(), &form.name, &trf("set.reset.ask", &[&form.name])) {
                    return;
                }
                form.values.clear();
                if self.form_save() {
                    self.say(tr("set.reset.done"), false);
                } else if let Some(form) = self.form.as_mut() {
                    form.values = read_settings(&self.root, &form.id);
                }
            }
            _ => {}
        }
    }

    /// The mouse moved with a slider held: follow it (in memory; it is saved on release).
    pub(super) fn form_drag(&mut self, mouse_x: f32) {
        let s = self.cv.as_ref().map_or(1.0, |c| c.s);
        let Some(form) = self.form.as_mut() else { return };
        let Some((f, _)) = form.drag else { return };
        let Some(&(_, tx, tw)) = form.slides.iter().find(|t| t.0 == f) else { return };
        let v = form::slider_value(&form.defs[f], (tx * s) as i32, (tw * s) as i32, mouse_x as i32);
        form.values.insert(form.defs[f].key.clone(), v);
    }

    pub(super) fn form_dragging(&self) -> bool {
        self.form.as_ref().is_some_and(|f| f.drag.is_some())
    }

    /// The mouse button went up: save the slider.
    pub(super) fn form_release(&mut self) {
        let Some(form) = self.form.as_mut() else { return };
        let Some((f, old)) = form.drag.take() else { return };
        let key = form.defs[f].key.clone();
        if form.values.get(&key) == old.as_ref() {
            return;
        }
        if !self.form_save() {
            if let Some(form) = self.form.as_mut() {
                match old {
                    Some(o) => form.values.insert(key, o),
                    None => form.values.remove(&key),
                };
            }
        }
    }

    // ------------------------------------------------------------ drawing

    /// The settings page of one plugin: it replaces the browse and installed pages, the detail page
    /// has a button that opens it, and "Back" returns.
    pub(super) fn draw_settings_page(&mut self, cv: &mut Canvas, w: f32, top: f32, bot: f32) {
        let p = cv.p;
        let s = cv.s;
        let Some(id) = self.spage.clone() else { return };
        let name = self.installed_of(&id).and_then(|x| x.manifest.as_ref().ok().map(|m| m.name.clone())).unwrap_or_else(|| id.clone());
        let dw = (w - 48.0).min(720.0);
        let dx = 24.0 + (w - 48.0 - dw) / 2.0;
        let back = tr("mgr.back");
        let bw = cv.tw(&back, 13.0, false) + 28.0;
        cv.button(dx, top + 14.0, bw, 30.0, &back, Hit::SettingsBack, Look::Plain, true);
        let title = cv.fit(&trf("mgr.set.title", &[&name]), 20.0, true, dw);
        cv.text(&title, dx, top + 58.0, 20.0, true, p.text);
        cv.text(&tr("mgr.set.hint"), dx, top + 90.0, 12.0, false, p.sec);
        cv.band(0.0, top + 118.0, w, 1.0, p.border);
        let cy0 = top + 130.0;
        let view = bot - cy0;
        self.scroll[1] = self.scroll[1].clamp(0.0, (self.content[1] - view).max(0.0));
        cv.clip = (cy0 * s, bot * s);
        let start = cy0 - self.scroll[1];
        let mut yy = start;
        self.draw_settings(cv, &id, dx, dw, &mut yy, cy0, bot);
        self.content[1] = yy - start + 20.0;
        cv.scrollbar(w - 8.0, cy0, view, self.scroll[1], self.content[1]);
        cv.clip = (0.0, bot * s);
    }

    /// The settings tab. `cy0`/`bot` bound the visible part: a row that would start above `cy0` is not drawn
    /// (shapes are not clipped, only text).
    pub(super) fn draw_settings(&mut self, cv: &mut Canvas, id: &str, dx: f32, dw: f32, yy: &mut f32, cy0: f32, bot: f32) {
        let p = cv.p;
        self.form_load(id);
        let Some(mut form) = self.form.take() else {
            cv.text(&tr("set.none"), dx, *yy, 13.0, false, p.sec);
            *yy += 30.0;
            return;
        };
        form.slides.clear();
        let rows = {
            let cell = RefCell::new(&mut *cv);
            let text_h = |t: &str, w: i32, bold: bool| cell.borrow_mut().wrap(t, if bold { 14.0 } else { 12.0 }, bold, w as f32).len() as i32 * 18;
            form::layout(&form.defs, &form.values, dw as i32, &text_h)
        };
        let top = *yy;
        let mut popup: Option<(usize, f32, f32)> = None;
        for row in &rows.rows {
            let def = form.defs[row.field].clone();
            let ry = top + row.y as f32;
            if ry + 1.0 < cy0 || ry > bot {
                continue;
            }
            let last = rows.rows.last().is_some_and(|r| r.field == row.field);
            match def.kind {
                SettingKind::Heading => {
                    cv.text(&def.label, dx, top + row.text.y as f32, 15.0, true, p.text);
                    cv.band(dx, top + (row.y + row.h) as f32 - 4.0, dw, 1.0, p.border);
                    continue;
                }
                SettingKind::Note => {
                    let mut ty = top + row.text.y as f32;
                    for l in cv.wrap(&def.label, 12.0, false, dw) {
                        cv.text(&l, dx, ty, 12.0, false, p.sec);
                        ty += 18.0;
                    }
                    continue;
                }
                _ => {}
            }
            // label and explanation
            let tx = dx + row.text.x as f32;
            let mut ty = top + row.text.y as f32;
            let label = cv.fit(&def.label, 14.0, false, row.text.w as f32);
            cv.text(&label, tx, ty, 14.0, false, p.text);
            ty += form::LABEL_H as f32;
            for l in cv.wrap(&def.desc, 12.0, false, row.text.w as f32) {
                cv.text(&l, tx, ty, 12.0, false, p.sec);
                ty += 18.0;
            }
            if !last {
                cv.band(dx, top + (row.y + row.h) as f32 - 1.0, dw, 1.0, p.border);
            }
            let (cx, cy) = (dx + row.control.x as f32, top + row.control.y as f32);
            let (cw, ch) = (row.control.w as f32, row.control.h as f32);
            let f = row.field;
            let value = form.value(f);
            match def.kind {
                SettingKind::Toggle => cv.switch(cx + cw - 40.0, cy + 1.0, value == "true", Hit::SetToggle(f)),
                SettingKind::Select => {
                    let hot = cv.hit(cx, cy, cw, ch, Hit::SetDrop(f));
                    let open = form.drop == Some(f);
                    cv.boxed(cx, cy, cw, ch, 6.0, if hot { p.hover } else { p.card }, if open { p.accent } else { p.border });
                    let shown = def.options.iter().find(|(v, _)| *v == value).map_or(value.clone(), |(_, l)| l.clone());
                    let shown = cv.fit(&shown, 13.0, false, cw - 38.0);
                    cv.text(&shown, cx + 12.0, cy + 7.0, 13.0, false, p.text);
                    cv.text(if open { "^" } else { "v" }, cx + cw - 22.0, cy + 7.0, 13.0, false, p.sec);
                    if open {
                        popup = Some((f, cx, cy));
                    }
                }
                SettingKind::Slider => {
                    let (tx0, tw) = (cx + 8.0, cw - 8.0 - 56.0);
                    form.slides.push((f, tx0, tw));
                    let hot = cv.hit(cx, cy, tw + 16.0, ch, Hit::SetSlide(f));
                    let frac = form::slider_fraction(&def, &value) as f32;
                    cv.fill(tx0, cy + ch / 2.0 - 2.0, tw, 4.0, 2.0, p.border);
                    cv.fill(tx0, cy + ch / 2.0 - 2.0, tw * frac, 4.0, 2.0, p.accent);
                    let kx = tx0 + tw * frac;
                    cv.fill(kx - 8.0, cy + ch / 2.0 - 8.0, 16.0, 16.0, 8.0, if hot || form.drag.as_ref().is_some_and(|d| d.0 == f) { p.accent } else { p.off });
                    cv.fill(kx - 5.0, cy + ch / 2.0 - 5.0, 10.0, 10.0, 5.0, p.card);
                    let vt = cv.fit(&value, 13.0, false, 50.0);
                    cv.text(&vt, cx + cw - 46.0, cy + 7.0, 13.0, false, p.text);
                }
                SettingKind::Button => {
                    let ok = def.action == "reset";
                    cv.button(cx, cy, cw, ch, &def.label, Hit::SetBtn(f), Look::Plain, ok);
                }
                SettingKind::Color => {
                    let (r, g, b) = form::color_rgb(&value).unwrap_or((128, 128, 128));
                    cv.boxed(cx, cy, 32.0, 32.0, 6.0, c(r, g, b), p.border);
                    edit_box(cv, &form, f, &def, cx + 40.0, cy, cw - 40.0, ch, Hit::SetEdit(f));
                }
                _ => edit_box(cv, &form, f, &def, cx, cy, cw, ch, Hit::SetEdit(f)),
            }
        }
        // the open list is drawn last so it lies over the rows below it
        if let Some((f, px, py)) = popup {
            let def = &form.defs[f];
            let cur = form.value(f);
            let ih = 30.0;
            let ph = def.options.len() as f32 * ih + 8.0;
            let pw = 210.0;
            let below = py + 36.0;
            let y0 = if below + ph > bot && py - ph - 4.0 > cy0 { py - ph - 4.0 } else { below };
            cv.boxed(px, y0, pw, ph, 8.0, p.card, p.border);
            for (k, (v, label)) in def.options.iter().enumerate() {
                let iy = y0 + 4.0 + k as f32 * ih;
                let hot = cv.hit(px + 4.0, iy, pw - 8.0, ih, Hit::SetOpt(f, k));
                if hot || *v == cur {
                    cv.fill(px + 4.0, iy, pw - 8.0, ih, 6.0, if hot { p.hover } else { p.sel });
                }
                let l = cv.fit(label, 13.0, false, pw - 32.0);
                cv.text(&l, px + 14.0, iy + 6.0, 13.0, false, p.text);
            }
        }
        *yy = top + rows.height as f32;
        self.form = Some(form);
    }
}

/// A text-like box: shows the stored value (dots for a secret), or the text being typed with a caret.
#[allow(clippy::too_many_arguments)]
fn edit_box(cv: &mut Canvas, form: &Form, f: usize, def: &SettingDef, x: f32, y: f32, w: f32, h: f32, hit: Hit) {
    let p = cv.p;
    let s = cv.s;
    let focus = form.field == Some(f);
    let hot = cv.hit(x, y, w, h, hit);
    cv.boxed(x, y, w, h, 6.0, p.card, if focus { p.accent } else if hot { p.sec } else { p.border });
    let secret = def.secret || def.kind == SettingKind::Secret;
    let raw = if focus { form.buf.clone() } else { form.values.get(&def.key).cloned().unwrap_or_default() };
    let shown = if secret { "•".repeat(raw.chars().count().min(40)) } else { raw.clone() };
    let size = 13.0;
    if def.kind == SettingKind::Textarea {
        let lines: Vec<String> = if shown.is_empty() { Vec::new() } else { shown.split('\n').flat_map(|l| if l.is_empty() { vec![String::new()] } else { cv.wrap(l, size, false, w - 24.0) }).collect() };
        let rows = ((h - 12.0) / 18.0) as usize;
        let from = if focus { lines.len().saturating_sub(rows) } else { 0 };
        if lines.is_empty() {
            let hint = cv.fit(&def.placeholder, size, false, w - 24.0);
            cv.text(&hint, x + 12.0, y + 7.0, size, false, p.off);
            if focus {
                cv.band(x + 12.0, y + 7.0, 1.5 / s, 18.0, p.text);
            }
            return;
        }
        for (n, l) in lines.iter().skip(from).take(rows).enumerate() {
            cv.text(l, x + 12.0, y + 7.0 + n as f32 * 18.0, size, false, p.text);
        }
        if focus {
            let n = lines.len().min(from + rows).saturating_sub(from).max(1) - 1;
            let last = lines.get(from + n).cloned().unwrap_or_default();
            let cx = x + 12.0 + cv.tw(&last, size, false);
            cv.band(cx + 1.0, y + 7.0 + n as f32 * 18.0, 1.5 / s, 18.0, p.text);
        }
        return;
    }
    if shown.is_empty() {
        let hint = cv.fit(&def.placeholder, size, false, w - 24.0);
        cv.text(&hint, x + 12.0, y + 7.0, size, false, p.off);
        if focus {
            cv.band(x + 12.0, y + 7.0, 1.5 / s, 18.0, p.text);
        }
        return;
    }
    let mut t = shown;
    while cv.tw(&t, size, false) > w - 26.0 && t.chars().count() > 1 {
        t.remove(0);
    }
    cv.text(&t, x + 12.0, y + 7.0, size, false, p.text);
    if focus {
        let cx = x + 12.0 + cv.tw(&t, size, false);
        cv.band(cx + 1.0, y + 7.0, 1.5 / s, 18.0, p.text);
    }
}
