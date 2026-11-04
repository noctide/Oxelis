//! What plugins add to the editor, as plain data: buttons merged into the toolbar, hidden built-in
//! buttons, theme colours and layout preferences (docs/design.md 30.11). No windows here, so it is
//! tested on any machine; `win/uihost.rs` runs the plugins and `win/overlay.rs` draws.

use crate::toolbar::Item;
use serde_json::Value;

/// When a plugin's button appears: while the selection is edited (the toolbar), after recognition or
/// translation (the strip under the result panel), or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Editing,
    Result,
    Always,
}

impl When {
    pub fn parse(s: Option<&str>) -> When {
        match s {
            Some("editing") => When::Editing,
            Some("result") => When::Result,
            _ => When::Always,
        }
    }

    pub fn in_editor(self) -> bool {
        self != When::Result
    }

    pub fn in_result(self) -> bool {
        self != When::Editing
    }
}

/// A button some plugin registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contribution {
    /// Where the button or panel switch is offered.
    pub when: When,
    /// `plugin-id:button-id`, unique over all plugins.
    pub id: String,
    pub tip: String,
    pub glyph: String,
    pub group: usize,
}

/// The five groups of the toolbar by name.
pub fn group_index(name: &str) -> usize {
    match name {
        "draw" => 0,
        "history" => 1,
        "local" => 2,
        "recognize" => 3,
        _ => 4,
    }
}

/// Buttons that cannot be hidden: the way out, and the main action.
const KEEP: [&str; 2] = ["cancel", "translate"];

/// Built-in buttons without the hidden ones, plus the plugins' buttons at the end of their group.
/// Items hold `&'static str`; the few strings of plugin buttons are leaked (the editor lives in a
/// process that exits when it closes, and a plugin can add only a handful).
pub fn build(builtins: Vec<Item>, contributions: &[Contribution], hidden: &[String]) -> Vec<Item> {
    let mut out: Vec<Item> = builtins.into_iter().filter(|i| KEEP.contains(&i.id) || !hidden.iter().any(|h| h == i.id)).collect();
    for c in contributions.iter().filter(|c| c.when.in_editor()).take(24) {
        let item = Item {
            id: Box::leak(c.id.clone().into_boxed_str()),
            tip: Box::leak(c.tip.clone().into_boxed_str()),
            glyph: Box::leak(c.glyph.clone().into_boxed_str()),
            group: c.group,
            enabled: true,
            primary: false,
        };
        // after the last button of its group (groups stay sorted: the layout draws separators by group changes)
        let at = out.iter().rposition(|i| i.group <= c.group).map_or(0, |k| k + 1);
        out.insert(at, item);
    }
    out
}

/// `#rrggbb` (or `#rgb`) as (r, g, b).
pub fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.strip_prefix('#')?;
    let v = |i: usize, n: usize| u8::from_str_radix(h.get(i..i + n)?, 16).ok();
    match h.len() {
        6 => Some((v(0, 2)?, v(2, 2)?, v(4, 2)?)),
        3 => Some((v(0, 1)? * 17, v(1, 1)? * 17, v(2, 1)? * 17)),
        _ => None,
    }
}

/// Colours a plugin may change. `None`: keep the built-in colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    /// Frame, handles, highlights.
    pub accent: Option<(u8, u8, u8)>,
    /// Background of the bars and panels.
    pub bar: Option<(u8, u8, u8)>,
}

impl Theme {
    pub fn from_json(v: &Value) -> Theme {
        let colour = |k: &str| v.get(k).and_then(Value::as_str).and_then(parse_hex);
        Theme { accent: colour("accent"), bar: colour("bar") }
    }
}

/// Layout preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutPrefs {
    /// The toolbar goes above the selection when there is room.
    pub bar_above: bool,
}

impl LayoutPrefs {
    pub fn from_json(v: &Value) -> LayoutPrefs {
        LayoutPrefs { bar_above: v.get("barPosition").and_then(Value::as_str) == Some("top") }
    }
}

/// What a plugin asked the editor to do, from its `oxelis.app.*` calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Notify(String),
    Copy(String),
    /// A built-in action: `copy` (the image), `save`, `pin`, `ocr`, `translate`, `cancel`.
    Run(String),
}

/// Reads the requests; unknown or malformed ones are dropped, and only actions that are safe to
/// trigger are allowed (a plugin cannot, say, replace the clipboard by anything but text it names).
pub fn parse_requests(list: &[Value]) -> Vec<Request> {
    list.iter()
        .filter_map(|r| match r.get("type")?.as_str()? {
            "notify" => Some(Request::Notify(r.get("text")?.as_str()?.chars().take(200).collect())),
            "copy" => Some(Request::Copy(r.get("text")?.as_str()?.to_string())),
            "run" => {
                let a = r.get("action")?.as_str()?;
                let a = if a == "copy_image" { "copy" } else { a };
                ["copy", "save", "pin", "ocr", "translate", "cancel"].contains(&a).then(|| Request::Run(a.to_string()))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolbar::items;
    use serde_json::json;

    fn c(id: &str, group: &str) -> Contribution {
        Contribution { id: id.into(), tip: id.into(), glyph: "X".into(), group: group_index(group), when: When::Always }
    }

    #[test]
    fn plugin_buttons_join_the_end_of_their_group() {
        let base = items();
        let out = build(base.clone(), &[c("p:a", "recognize"), c("p:b", "draw"), c("p:c", "recognize")], &[]);
        assert_eq!(out.len(), base.len() + 3);
        let groups: Vec<usize> = out.iter().map(|i| i.group).collect();
        assert!(groups.windows(2).all(|w| w[0] <= w[1]), "groups stay sorted: {groups:?}");
        let ids: Vec<&str> = out.iter().map(|i| i.id).collect();
        let pos = |id: &str| ids.iter().position(|x| *x == id).unwrap();
        assert_eq!(pos("p:b"), pos("eraser") + 1);
        assert_eq!((pos("p:a"), pos("p:c")), (pos("ocr") + 1, pos("ocr") + 2), "registration order kept");
    }

    #[test]
    fn buttons_for_the_result_screen_stay_out_of_the_editing_toolbar() {
        let base = items();
        let mut only_result = c("p:stats", "recognize");
        only_result.when = When::Result;
        let mut only_editing = c("p:draw", "draw");
        only_editing.when = When::Editing;
        let out = build(base.clone(), &[only_result, only_editing, c("p:both", "output")], &[]);
        let ids: Vec<&str> = out.iter().map(|i| i.id).collect();
        assert!(!ids.contains(&"p:stats"), "a result-only button is not in the editing toolbar");
        assert!(ids.contains(&"p:draw") && ids.contains(&"p:both"));
        assert_eq!(out.len(), base.len() + 2);
        assert_eq!((When::parse(Some("result")), When::parse(Some("editing")), When::parse(None), When::parse(Some("x"))), (When::Result, When::Editing, When::Always, When::Always));
        assert!(When::Result.in_result() && !When::Result.in_editor() && When::Always.in_result() && When::Always.in_editor() && !When::Editing.in_result());
    }

    #[test]
    fn hiding_removes_built_in_buttons_but_never_the_way_out() {
        let out = build(items(), &[], &["star".into(), "eraser".into(), "cancel".into(), "translate".into(), "pick".into()]);
        let ids: Vec<&str> = out.iter().map(|i| i.id).collect();
        assert!(!ids.contains(&"eraser") && !ids.contains(&"pick"));
        assert!(ids.contains(&"cancel") && ids.contains(&"translate"));
        assert_eq!(out.len(), items().len() - 2);
    }

    #[test]
    fn a_group_that_is_hidden_completely_leaves_no_gap() {
        let hide: Vec<String> = ["undo", "redo", "clear"].iter().map(|s| s.to_string()).collect();
        let out = build(items(), &[], &hide);
        let (rects, _, _) = crate::toolbar::layout(&out);
        let k = out.iter().position(|i| i.group == 2).unwrap();
        assert_eq!(rects[k].x - rects[k - 1].right(), crate::toolbar::GROUP_GAP);
        assert!(out.iter().all(|i| i.group != 1));
    }

    #[test]
    fn colours_parse_in_both_spellings_and_bad_ones_are_ignored() {
        assert_eq!(parse_hex("#ff8800"), Some((255, 136, 0)));
        assert_eq!(parse_hex("#f80"), Some((255, 136, 0)));
        for bad in ["ff8800", "#ff88", "#gg0000", "#ff880", ""] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
        let t = Theme::from_json(&json!({ "accent": "#00aa55", "bar": "nope" }));
        assert_eq!((t.accent, t.bar), (Some((0, 170, 85)), None));
        assert!(LayoutPrefs::from_json(&json!({ "barPosition": "top" })).bar_above);
        assert!(!LayoutPrefs::from_json(&json!({ "barPosition": "bottom" })).bar_above);
    }

    #[test]
    fn requests_are_checked() {
        let list = vec![
            json!({ "type": "notify", "text": "hi" }),
            json!({ "type": "copy", "text": "abc" }),
            json!({ "type": "run", "action": "copy_image" }),
            json!({ "type": "run", "action": "format_disk" }),
            json!({ "type": "bogus" }),
            json!({ "type": "copy" }),
        ];
        assert_eq!(
            parse_requests(&list),
            vec![Request::Notify("hi".into()), Request::Copy("abc".into()), Request::Run("copy".into())]
        );
    }
}
