//! A settings form as rows: a label with a line of explanation on the left, the control on the
//! right (a switch, a list, a slider, a text box, a colour, a button), headings and notes between.

use crate::select::Rect;
use oxelis_plugins::{SettingDef, SettingKind};
use std::collections::HashMap;

/// Space above and below a row's content.
pub const PAD: i32 = 14;
pub const GAP: i32 = 24;
pub const LABEL_H: i32 = 22;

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
                // a heading has room above (unless it is the first thing) and a line under it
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

#[cfg(test)]
/// The row and control under (x, y), both relative to the form's top-left corner.
pub fn hit<'a>(layout: &'a Layout, defs: &[SettingDef], x: i32, y: i32) -> Option<&'a Row> {
    layout.rows.iter().find(|r| {
        let c = r.control;
        c.w > 0 && defs[r.field].kind != SettingKind::Heading && x >= c.x && x < c.right() && y >= c.y && y < c.bottom()
    })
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

/// The value of a slider for a mouse at `x`, where the track is `track` wide starting at `track_x`.
pub fn slider_value(def: &SettingDef, track_x: i32, track_w: i32, x: i32) -> String {
    let t = ((x - track_x) as f64 / track_w.max(1) as f64).clamp(0.0, 1.0);
    show_number(snap(def.min + t * (def.max - def.min), def))
}

/// 0..1: where the knob is for `value`.
pub fn slider_fraction(def: &SettingDef, value: &str) -> f64 {
    let v = value.trim().parse::<f64>().unwrap_or(def.min).clamp(def.min, def.max);
    (v - def.min) / (def.max - def.min)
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

/// `#RRGGBB` as 0xRRGGBB.
pub fn color_rgb(text: &str) -> u32 {
    u32::from_str_radix(text.trim_start_matches('#'), 16).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxelis_plugins::Manifest;

    fn defs(json: &str) -> Vec<SettingDef> {
        Manifest::parse(&format!(r##"{{"id":"tt","version":"1.0.0","settings":{json}}}"##)).unwrap().settings
    }

    fn measure(text: &str, width: i32, _bold: bool) -> i32 {
        // 8 px per character, 19 px per line
        let per_line = (width / 8).max(1) as usize;
        text.chars().count().div_ceil(per_line).max(1) as i32 * 19
    }

    #[test]
    fn rows_stack_with_the_control_on_the_right() {
        let d = defs(r#"[{"type":"heading","label":"A"},{"key":"on","type":"toggle","label":"On","desc":"Short"},{"key":"n","type":"text","label":"Name"}]"#);
        let l = layout(&d, &HashMap::new(), 640, &measure);
        assert_eq!(l.rows.len(), 3);
        assert!(l.rows[1].y >= l.rows[0].y + l.rows[0].h);
        assert_eq!(l.rows[1].control.right(), 640, "controls are flush right");
        assert_eq!(l.rows[2].y, l.rows[1].y + l.rows[1].h);
        assert_eq!(l.height, l.rows[2].y + l.rows[2].h);
        // the text never runs under the control
        assert!(l.rows[2].text.right() + GAP <= l.rows[2].control.x);
    }

    #[test]
    fn a_long_description_makes_the_row_taller() {
        let d = defs(&format!(r#"[{{"key":"a","type":"toggle","desc":"short"}},{{"key":"b","type":"toggle","desc":"{}"}}]"#, "word ".repeat(60)));
        let l = layout(&d, &HashMap::new(), 640, &measure);
        assert!(l.rows[1].h > l.rows[0].h);
    }

    #[test]
    fn show_if_hides_a_row_until_its_switch_is_on() {
        let d = defs(r#"[{"key":"on","type":"toggle"},{"key":"detail","type":"text","showIf":{"key":"on","value":true}}]"#);
        let mut values = HashMap::new();
        assert_eq!(layout(&d, &values, 640, &measure).rows.len(), 1);
        values.insert("on".to_string(), "true".to_string());
        assert_eq!(layout(&d, &values, 640, &measure).rows.len(), 2);
    }

    #[test]
    fn a_click_finds_the_control_not_the_label() {
        let d = defs(r#"[{"key":"a","type":"toggle","label":"A"}]"#);
        let l = layout(&d, &HashMap::new(), 640, &measure);
        let c = l.rows[0].control;
        assert_eq!(hit(&l, &d, c.x + 3, c.y + 3).map(|r| r.field), Some(0));
        assert_eq!(hit(&l, &d, 10, c.y + 3), None);
    }

    #[test]
    fn sliders_snap_to_their_step_and_stay_in_range() {
        let d = defs(r#"[{"key":"s","type":"slider","min":0,"max":10,"step":2}]"#);
        assert_eq!(slider_value(&d[0], 100, 200, 100), "0");
        assert_eq!(slider_value(&d[0], 100, 200, 300), "10");
        assert_eq!(slider_value(&d[0], 100, 200, 200), "6", "5 is not a step: 6 is nearer than 4 by the rounding rule");
        assert_eq!(slider_value(&d[0], 100, 200, -50), "0");
        assert!((slider_fraction(&d[0], "5") - 0.5).abs() < 1e-9);
        assert_eq!(slider_fraction(&d[0], "junk"), 0.0);
    }

    #[test]
    fn typed_numbers_and_colours_are_cleaned() {
        let d = defs(r#"[{"key":"n","type":"number","min":1,"max":10,"step":1}]"#);
        assert_eq!(clean_number(&d[0], " 7 ").as_deref(), Some("7"));
        assert_eq!(clean_number(&d[0], "99").as_deref(), Some("10"));
        assert_eq!(clean_number(&d[0], "x"), None);
        assert_eq!(clean_color("6078fe").as_deref(), Some("#6078FE"));
        assert_eq!(clean_color("#abc").as_deref(), Some("#AABBCC"));
        assert_eq!(clean_color("#12"), None);
        assert_eq!(color_rgb("#6078FE"), 0x6078FE);
        assert_eq!(toggled("true"), "false");
        assert_eq!(toggled(""), "true");
    }
}
