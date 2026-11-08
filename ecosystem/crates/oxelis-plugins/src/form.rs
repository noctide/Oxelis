//! A settings form as rows: a label with a line of explanation on the left, the control on the
//! right (a switch, a list, a slider, a text box, a colour, a button), headings and notes between.
//! Pure logic (what is shown, where, what a typed value becomes); the manager window draws it.

use crate::{SettingDef, SettingKind};
use std::collections::HashMap;

/// Space above and below a row's content.
pub const PAD: i32 = 14;
pub const GAP: i32 = 24;
pub const LABEL_H: i32 = 22;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Where one setting went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Index into the definitions.
    pub field: usize,
    pub y: i32,
    pub h: i32,
    /// The label and explanation (for a heading or a note: the whole width).
    pub text: Rect,
    /// The control (empty for a heading or a note).
    pub control: Rect,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub rows: Vec<Row>,
    pub height: i32,
}

/// Is the setting shown now? (`showIf` names another setting and the value it must have.)
pub fn visible(def: &SettingDef, defs: &[SettingDef], values: &HashMap<String, String>) -> bool {
    match &def.show_if {
        None => true,
        Some((key, want)) => {
            let current = defs.iter().find(|d| &d.key == key).map(|d| d.effective(values.get(key))).unwrap_or_default();
            &current == want
        }
    }
}

/// The size of a setting's control.
pub fn control_size(def: &SettingDef) -> (i32, i32) {
    match def.kind {
        SettingKind::Toggle => (44, 24),
        SettingKind::Select => (210, 32),
        SettingKind::Slider => (230, 32),
        SettingKind::Number => (110, 32),
        SettingKind::Color => (150, 32),
        SettingKind::Button => (150, 32),
        SettingKind::Textarea => (280, 92),
        SettingKind::Text | SettingKind::Secret => (280, 32),
        SettingKind::Heading | SettingKind::Note => (0, 0),
    }
}

/// Lays the visible settings out in a column `width` wide. `text_h(text, width, bold)` is the height
/// of `text` wrapped to `width` (the window measures with its font; a test passes a simple rule).
pub fn layout(defs: &[SettingDef], values: &HashMap<String, String>, width: i32, text_h: &dyn Fn(&str, i32, bool) -> i32) -> Layout {
    let mut rows = Vec::new();
    let mut y = 0;
    for (i, def) in defs.iter().enumerate() {
        if !visible(def, defs, values) {
            continue;
        }
        match def.kind {
            SettingKind::Heading => {
                let top = if rows.is_empty() { 0 } else { 18 };
                let h = top + LABEL_H + 12;
                rows.push(Row { field: i, y, h, text: Rect { x: 0, y: y + top, w: width, h: LABEL_H }, control: Rect { x: 0, y: y + h, w: 0, h: 0 } });
                y += h;
            }
            SettingKind::Note => {
                let th = text_h(&def.label, width, false);
                let h = th + 2 * 6;
                rows.push(Row { field: i, y, h, text: Rect { x: 0, y: y + 6, w: width, h: th }, control: Rect { x: 0, y, w: 0, h: 0 } });
                y += h;
            }
            _ => {
                let (cw, ch) = control_size(def);
                let tw = (width - cw - GAP).max(120);
                let mut th = LABEL_H;
                if !def.desc.is_empty() {
                    th += text_h(&def.desc, tw, false);
                }
                let h = th.max(ch) + 2 * PAD;
                // a big control (a text area) is aligned to the top, a small one to the middle
                let cy = y + PAD + if ch >= th { 0 } else { (th - ch) / 2 };
                rows.push(Row { field: i, y, h, text: Rect { x: 0, y: y + PAD, w: tw, h: th }, control: Rect { x: width - cw, y: cy, w: cw, h: ch } });
                y += h;
            }
        }
    }
    Layout { rows, height: y }
}

/// A switch flipped.
pub fn toggled(current: &str) -> String {
    if current == "true" { "false".into() } else { "true".into() }
}

fn snap(v: f64, def: &SettingDef) -> f64 {
    let step = if def.step > 0.0 { def.step } else { 1.0 };
    (def.min + ((v - def.min) / step).round() * step).clamp(def.min, def.max)
}

fn show_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 { format!("{}", v.round() as i64) } else { format!("{v:.2}").trim_end_matches('0').trim_end_matches('.').to_string() }
}

/// The value of a slider for a mouse at `x`, where the track is `track_w` wide starting at `track_x`.
pub fn slider_value(def: &SettingDef, track_x: i32, track_w: i32, x: i32) -> String {
    let t = ((x - track_x) as f64 / track_w.max(1) as f64).clamp(0.0, 1.0);
    show_number(snap(def.min + t * (def.max - def.min), def))
}

/// 0..1: where the knob is for `value`.
pub fn slider_fraction(def: &SettingDef, value: &str) -> f64 {
    let span = def.max - def.min;
    if span <= 0.0 {
        return 0.0;
    }
    let v = value.trim().parse::<f64>().unwrap_or(def.min).clamp(def.min, def.max);
    (v - def.min) / span
}

/// A typed number, kept within its limits; None when it is not a number.
pub fn clean_number(def: &SettingDef, text: &str) -> Option<String> {
    let v: f64 = text.trim().replace(',', ".").parse().ok()?;
    v.is_finite().then(|| show_number(snap(v, def)))
}

/// A typed colour as `#RRGGBB`; None when it is not one (`RGB`, `#RGB` and no `#` are accepted).
pub fn clean_color(text: &str) -> Option<String> {
    let t = text.trim().trim_start_matches('#');
    if !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match t.len() {
        6 => Some(format!("#{}", t.to_ascii_uppercase())),
        3 => Some(format!("#{}", t.chars().flat_map(|c| [c, c]).collect::<String>().to_ascii_uppercase())),
        _ => None,
    }
}

/// The (r, g, b) of a stored colour; None when it is not `#RRGGBB`.
pub fn color_rgb(text: &str) -> Option<(u8, u8, u8)> {
    let c = clean_color(text)?;
    let n = u32::from_str_radix(&c[1..], 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(key: &str, kind: SettingKind) -> SettingDef {
        SettingDef {
            key: key.into(),
            kind,
            label: key.into(),
            desc: String::new(),
            placeholder: String::new(),
            secret: false,
            default: String::new(),
            options: Vec::new(),
            min: 0.0,
            max: 10.0,
            step: 1.0,
            show_if: None,
            action: String::new(),
        }
    }

    #[test]
    fn show_if_follows_the_other_setting() {
        let mut a = def("a", SettingKind::Toggle);
        a.default = "false".into();
        let mut b = def("b", SettingKind::Text);
        b.show_if = Some(("a".into(), "true".into()));
        let defs = vec![a, b];
        let mut v = HashMap::new();
        assert!(!visible(&defs[1], &defs, &v));
        v.insert("a".into(), "true".into());
        assert!(visible(&defs[1], &defs, &v));
        assert_eq!(layout(&defs, &v, 600, &|_, _, _| 18).rows.len(), 2);
        assert_eq!(layout(&defs, &HashMap::new(), 600, &|_, _, _| 18).rows.len(), 1);
    }

    #[test]
    fn layout_puts_the_control_right_and_stacks_rows() {
        let defs = vec![def("a", SettingKind::Toggle), def("b", SettingKind::Textarea)];
        let l = layout(&defs, &HashMap::new(), 600, &|_, _, _| 18);
        assert_eq!(l.rows[0].control.x + l.rows[0].control.w, 600);
        assert_eq!(l.rows[1].y, l.rows[0].h);
        assert_eq!(l.height, l.rows[0].h + l.rows[1].h);
        assert_eq!(l.rows[1].control.y, l.rows[1].y + PAD);
    }

    #[test]
    fn numbers_snap_and_clamp() {
        let mut d = def("n", SettingKind::Number);
        d.min = 1.0;
        d.max = 5.0;
        assert_eq!(clean_number(&d, "9").as_deref(), Some("5"));
        assert_eq!(clean_number(&d, " 2,6 ").as_deref(), Some("3"));
        assert_eq!(clean_number(&d, "x"), None);
        let mut s = def("s", SettingKind::Slider);
        s.step = 0.5;
        assert_eq!(slider_value(&s, 100, 200, 150), "2.5");
        assert_eq!(slider_value(&s, 100, 200, 900), "10");
        assert!((slider_fraction(&s, "5") - 0.5).abs() < 1e-9);
    }

    #[test]
    fn colours_are_normalised() {
        assert_eq!(clean_color("#abc").as_deref(), Some("#AABBCC"));
        assert_eq!(clean_color("12ff00").as_deref(), Some("#12FF00"));
        assert_eq!(clean_color("12ff0"), None);
        assert_eq!(color_rgb("#102030"), Some((16, 32, 48)));
        assert_eq!(toggled("true"), "false");
        assert_eq!(toggled(""), "true");
    }
}
