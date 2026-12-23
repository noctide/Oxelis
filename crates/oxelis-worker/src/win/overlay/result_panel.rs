//! Rendering and text actions for the overlay's OCR result panel.

use super::*;

pub(super) type Pending = (usize, std::sync::mpsc::Receiver<Result<super::super::text_actions::Reply, String>>);

pub(super) unsafe fn begin_text_action(hwnd: HWND, p: (i32, i32)) -> bool {
    let hwnd_val = hwnd as isize;
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let Some(st) = b.as_mut() else { return false };
        let hit = st.text_action_rects.borrow().iter().position(|r| inside(*r, p));
        let Some(index) = hit else { return false };
        if st.text_action_reply.is_some() {
            return true;
        }
        if st.text_panel_override.as_ref().is_some_and(|(active, _)| *active == index) {
            st.text_panel_override = None;
            st.scroll = 0;
            st.notice = None;
            st.text_action_notice.clear();
            InvalidateRect(hwnd, null(), 0);
            return true;
        }
        let Some((Ok(lines), _)) = &st.text else { return true };
        let text = lines.iter().map(|line| crate::ocr::show_icons(line, false)).collect::<Vec<_>>().join("\n");
        let cmd = st.text_actions[index].command();
        let (tx, rx) = std::sync::mpsc::channel();
        st.text_action_reply = Some((index, rx));
        st.text_action_notice.clear();
        st.notice = Some("ov.notice.plugin_working");
        std::thread::spawn(move || {
            let _ = tx.send(cmd.and_then(|cmd| super::super::text_actions::run(cmd, text)));
            PostMessageW(hwnd_val as HWND, WM_TEXT_ACTION_DONE, 0, 0);
        });
        InvalidateRect(hwnd, null(), 0);
        true
    })
}

pub(super) unsafe fn finish_text_action(hwnd: HWND) {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let Some(st) = b.as_mut() else { return };
        let Some((index, Ok(result))) = st.text_action_reply.as_ref().map(|(index, rx)| (*index, rx.try_recv())) else { return };
        st.text_action_reply = None;
        st.notice = None;
        match result {
            Ok(reply) => {
                if let Some(text) = reply.copy {
                    if !copy_text(hwnd, &oxelis_i18n::crlf(&text)) {
                        st.notice = Some("ov.notice.copy_failed");
                        return;
                    }
                }
                st.text_action_notice = reply.notice;
                if let Some(lines) = reply.panel {
                    st.text_panel_override = Some((index, lines));
                    st.scroll = 0;
                }
            }
            Err(error) => {
                eprintln!("{error}");
                st.notice = Some("ov.notice.plugin_failed");
            }
        }
    });
    InvalidateRect(hwnd, null(), 0);
}

pub(super) unsafe fn draw_panel(dc: HDC, st: &State, sel: Rect) -> Rect {
    let ready = matches!(&st.text, Some((Ok(l), _)) if !l.is_empty());
    let mut body: Vec<String> = match (&st.text_panel_override, &st.text) {
        (Some((_, lines)), _) => lines.clone(),
        (_, None) => vec![oxelis_i18n::t("ov.panel.recognizing")],
        (_, Some((Ok(l), _))) if l.is_empty() => vec![oxelis_i18n::t("ov.panel.nothing")],
        (_, Some((Ok(l), _))) => l.iter().map(|l| crate::ocr::show_icons(l, st.icons)).collect(),
        (_, Some((Err(e), _))) => vec![oxelis_i18n::tf("ov.panel.failed", &[&e])],
    };
    let old = SelectObject(dc, st.mono);
    let line_h = text_size(dc, "Ag").1.max(14) + 4;
    // the panel is as tall as the selection it is compared with (the wheel scrolls what does not fit)
    let default_lines = (((sel.h - 22) / line_h).max(3)) as usize;
    // the panel is a grid: every character sits in a cell of this width, a CJK character in two
    let cell_w = text_size(dc, "M").0.max(6);
    st.cell_w.set(cell_w);
    let total = body.len();
    let body_w = body.iter().map(|l| crate::ocr::cells(l) as i32 * cell_w).max().unwrap_or(0);
    SelectObject(dc, st.font);
    let hint_h = text_size(dc, "Ag").1;
    // The key list is not repeated on the panel (F1 shows it): its line would make the panel as
    // wide as the sentence. Only a short line shows: a notice, "recognizing", the scroll position.
    let hint_w = [oxelis_i18n::t("ov.panel.hint_close"), st.notice.map(oxelis_i18n::t).unwrap_or_default()]
        .iter()
        .map(|h| text_size(dc, h).0)
        .max()
        .unwrap_or(0);
    // as wide as the selection, wider only for text that would not fit
    let buttons_w = if ready {
        st.text_actions.iter().map(|b| text_size(dc, &b.label).0 + 10).max().unwrap_or(0) * st.text_actions.len() as i32
    } else {
        0
    };
    let pw = (body_w.max(hint_w).max(buttons_w) + 28).max(sel.w).clamp(200, st.width - 20);
    let hint_row = if st.notice.is_some() || !st.text_action_notice.is_empty() || !ready || total > default_lines { hint_h + 8 } else { 0 };
    let action_row = if ready && !st.text_actions.is_empty() { hint_h + 14 } else { 0 };
    let overhead = hint_row + action_row + 22;

    // Where the panel goes: never over the selection, which is what the text is compared with.
    // Below, above, right, left of it; failing that, below or above with fewer lines (the wheel
    // scrolls the rest); only when nothing else is left, over it.
    let mut lines = default_lines.min(total).max(1);
    if overhead + lines as i32 * line_h > sel.h {
        lines = (((sel.h - overhead) / line_h).max(3) as usize).min(lines);
    }
    let mut min_h = sel.h;
    let full_h = (overhead + lines as i32 * line_h).max(min_h);
    let side_y = sel.y.clamp(10, (st.height - full_h - 10).max(10));
    let (x, y) = if sel.bottom() + 12 + full_h <= st.height - 10 {
        (sel.x.clamp(10, (st.width - pw - 10).max(10)), sel.bottom() + 12)
    } else if sel.y - 12 - full_h >= 10 {
        (sel.x.clamp(10, (st.width - pw - 10).max(10)), sel.y - 12 - full_h)
    } else if sel.right() + 12 + pw <= st.width - 10 {
        (sel.right() + 12, side_y)
    } else if sel.x - 12 - pw >= 10 {
        (sel.x - 12 - pw, side_y)
    } else {
        let below = st.height - 10 - (sel.bottom() + 12);
        let above = sel.y - 12 - 10;
        let (room, at_bottom) = if below >= above { (below, true) } else { (above, false) };
        let fit = ((room - overhead) / line_h).max(0) as usize;
        let x = sel.x.clamp(10, (st.width - pw - 10).max(10));
        if fit >= 4 {
            lines = fit.min(lines);
            min_h = 0;
            let h = overhead + lines as i32 * line_h;
            (x, if at_bottom { sel.bottom() + 12 } else { sel.y - 12 - h })
        } else {
            (x, (st.height - full_h - 10).max(10)) // no room anywhere: overlay the selection
        }
    };
    let max_lines = lines.max(1);
    st.visible.set(max_lines);
    let start = if total > max_lines { st.scroll.min(total - max_lines) } else { 0 };
    if total > max_lines {
        body = body[start..start + max_lines].to_vec();
    }
    let hint = match (st.notice, ready, total > max_lines) {
        (Some(n), _, _) => oxelis_i18n::t(n),
        _ if !st.text_action_notice.is_empty() => st.text_action_notice.clone(),
        (None, true, true) => {
            oxelis_i18n::tf("ov.panel.hint_scroll", &[&(start + 1), &(start + max_lines), &total])
        }
        (None, true, false) => String::new(),
        (None, false, _) => oxelis_i18n::t("ov.panel.hint_close"),
    };
    let ph = (overhead + body.len() as i32 * line_h).max(min_h);
    let panel = Rect { x, y, w: pw, h: ph };
    chrome_box(dc, st, panel);
    let mut action_rects = st.text_action_rects.borrow_mut();
    action_rects.clear();
    if action_row != 0 {
        let width = (pw - 28) / st.text_actions.len() as i32;
        for (i, button) in st.text_actions.iter().enumerate() {
            let r = Rect { x: x + 14 + i as i32 * width, y: panel.bottom() - action_row - 5, w: width - 4, h: action_row };
            action_rects.push(r);
            chrome_box(dc, st, r);
            let active = st.text_panel_override.as_ref().is_some_and(|(index, _)| *index == i);
            if active {
                FillRect(dc, &RECT { left: r.x + 6, top: r.bottom() - 3, right: r.right() - 6, bottom: r.bottom() - 1 }, st.accent);
            }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, cr(st.pal.text));
            let label = wide(&button.label);
            DrawTextW(dc, label.as_ptr(), -1, &mut RECT { left: r.x + 3, top: r.y, right: r.right() - 3, bottom: r.bottom() },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
        }
    }
    let body_w = body.iter().map(|l| crate::ocr::cells(l) as i32 * cell_w).max().unwrap_or(0);

    let top = y + 8 + hint_row;
    if st.grid && !body.is_empty() {
        // one cell per character (a CJK character spans two): the layout's own grid made visible
        let gb = CreateSolidBrush(cr(st.pal.grid));
        let (gx, cols) = (x + 14, body_w / cell_w);
        for c in 0..=cols {
            let r = RECT { left: gx + c * cell_w, top, right: gx + c * cell_w + 1, bottom: top + body.len() as i32 * line_h };
            FillRect(dc, &r, gb);
        }
        for l in 0..=body.len() as i32 {
            let r = RECT { left: gx, top: top + l * line_h, right: gx + cols * cell_w + 1, bottom: top + l * line_h + 1 };
            FillRect(dc, &r, gb);
        }
        DeleteObject(gb);
    }

    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, cr(st.pal.dim));
    if !hint.is_empty() {
        let wh = wide(&hint);
        let mut hr = RECT { left: x + 14, top: y + 8, right: x + pw - 14, bottom: y + 8 + hint_h };
        DrawTextW(dc, wh.as_ptr(), -1, &mut hr, DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
    }

    // the stretches the recognition was not sure about are backed with amber, under the text
    for i in 0..body.len() {
        let marks = if st.text_panel_override.is_some() { None } else { st.marks.get(start + i) };
        for &(c0, c1, _) in marks.map(|m| m.as_slice()).unwrap_or(&[]) {
            let cell = Rect { x: x + 14 + c0 as i32 * cell_w - 1, y: top + i as i32 * line_h, w: (c1 - c0) as i32 * cell_w + 2, h: line_h };
            blend_rect(dc, cell, 0xF2A900, 0x8C);
        }
    }
    SelectObject(dc, st.mono);
    SetTextColor(dc, cr(st.pal.text));
    for (i, line) in body.iter().enumerate() {
        draw_grid_line(dc, line, (x + 14, top + i as i32 * line_h), (cell_w, line_h), (st.mono, st.cjk));
    }
    SelectObject(dc, old);
    panel
}
