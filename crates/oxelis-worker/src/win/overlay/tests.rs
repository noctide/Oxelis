//! Exercise the real editor messages on a blank frame, without capturing or displaying the desktop.
use super::*;

fn state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(s.borrow_mut().as_mut().unwrap()))
}

fn mouse(hwnd: HWND, msg: u32, (x, y): (i32, i32), shift: bool) {
    let flags = if shift { MK_SHIFT } else { 0 };
    unsafe { wndproc(hwnd, msg, flags, (x | (y << 16)) as LPARAM); }
}

fn click(hwnd: HWND, p: (i32, i32)) {
    mouse(hwnd, WM_LBUTTONDOWN, p, false);
    mouse(hwnd, WM_LBUTTONUP, p, false);
}

fn chars(hwnd: HWND, text: &str) {
    for c in text.encode_utf16() {
        unsafe { wndproc(hwnd, WM_CHAR, c as usize, 0); }
    }
}

#[test]
fn widths_survive_reopening_per_tool() {
    let mut saved = String::new();
    editor(|hwnd| {
        for (tool, value) in [("shape", "13\r"), ("pen", "7\r")] {
            button(hwnd, tool);
            button(hwnd, "width");
            chars(hwnd, value);
        }
        saved = state(|st| {
            memory::switch(st, None);
            st.memory.encode()
        });
    });
    editor(|hwnd| {
        state(|st| st.memory = memory::Memory::parse(&saved));
        button(hwnd, "shape");
        assert_eq!(state(|st| st.opts.width), 13.);
        button(hwnd, "pen");
        assert_eq!(state(|st| st.opts.width), 7.);
    });
}

#[test]
fn invalid_saved_options_use_defaults() {
    editor(|hwnd| {
        state(|st| st.memory = memory::Memory::parse("shape,xyz,NaN,99,99,-7;number,2,999,999"));
        button(hwnd, "shape");
        assert_eq!(state(|st| st.opts.width), ToolOptions::default().width);
        button(hwnd, "number");
        assert_eq!(state(|st| st.opts.number_r), 10.);
    });
}

#[test]
fn number_starts_at_ten_and_typed_size_is_one_undo_step() {
    editor(|hwnd| {
        button(hwnd, "number");
        click(hwnd, (160, 120));
        let radius = || state(|st| match st.doc.items()[0].kind {
            Kind::Number { radius, .. } => radius,
            _ => panic!(),
        });
        assert_eq!(radius(), 10.);
        button(hwnd, "size");
        let field = state(|st| match &st.popup.as_ref().unwrap().kind {
            PopupKind::Slider { layout, .. } => layout.input(),
            _ => panic!(),
        });
        click(hwnd, (field.x + 8, field.y + 8));
        chars(hwnd, "19\x082\r");
        assert_eq!(radius(), 12.);
        button(hwnd, "undo");
        assert_eq!(radius(), 10.);
    });
}

#[test]
fn typed_width_can_be_cancelled_or_confirmed_outside_and_clamps_like_slider() {
    editor(|hwnd| {
        button(hwnd, "shape");
        let before = state(|st| st.opts.width);
        button(hwnd, "width");
        chars(hwnd, "15");
        on_key(hwnd, VK_ESCAPE, false);
        assert_eq!(state(|st| st.opts.width), before);
        button(hwnd, "width");
        chars(hwnd, "999");
        click(hwnd, (50, 50));
        assert_eq!(state(|st| st.opts.width), 40.);
    });
}

#[test]
fn size_input_does_not_type_into_text_annotation() {
    editor(|hwnd| {
        button(hwnd, "text");
        click(hwnd, (160, 120));
        chars(hwnd, "abc");
        button(hwnd, "size");
        chars(hwnd, "32");
        on_key(hwnd, VK_RETURN, false);
        chars(hwnd, "\r");
        state(|st| {
            assert_eq!(st.opts.text_px, 32.);
            assert_eq!(st.typing.as_ref().unwrap().text, "abc");
        });
    });
}

fn button(hwnd: HWND, id: &str) {
    let p = state(|st| {
        let ed = st.editing.as_ref().unwrap();
        let (origin, rects, _, _) = bar_geometry(ed, st.width, st.height);
        let (origin, r) = if let Some(i) = ed.items.iter().position(|it| it.id == id) {
            (origin, rects[i])
        } else {
            let (o, items, rects, _, _) = options_geometry(st).unwrap();
            (o, rects[items.iter().position(|it| it.id == id).unwrap()])
        };
        (origin.0 + r.x + r.w / 2, origin.1 + r.y + r.h / 2)
    });
    click(hwnd, p);
}

fn editor(test: impl FnOnce(HWND)) {
    let header = FrameHeader {
        format: oxelis_ipc::PixelFormat::Bgra8TopDown,
        width: 720, height: 460, stride: 720 * 4, origin_x: 0, origin_y: 0,
        captured_at_unix_ms: 0, pixel_len: 720 * 460 * 4,
    };
    let pixels = vec![255; header.pixel_len as usize];
    let result = with_frame(&header, &pixels, OcrOptions { enabled: true, lang: None }, || unsafe {
        // An invisible window gives mouse capture and invalidation a private target.
        let hwnd = CreateWindowExW(0, wide("STATIC").as_ptr(), null(), WS_POPUP, 0, 0, 720, 460,
            null_mut(), null_mut(), GetModuleHandleW(null()), null());
        assert!(!hwnd.is_null());
        state(|st| { st.calm = true; st.extensions = Default::default(); });
        mouse(hwnd, WM_LBUTTONDOWN, (30, 30), false);
        mouse(hwnd, WM_MOUSEMOVE, (690, 330), false);
        mouse(hwnd, WM_LBUTTONUP, (690, 330), false);
        test(hwnd);
        DestroyWindow(hwnd);
        Outcome::Cancelled
    });
    assert!(matches!(result, Outcome::Cancelled));
}

#[test]
fn selection_and_resize_only_snap_with_control() {
    editor(|hwnd| {
        let target = Rect { x: 100, y: 100, w: 300, h: 150 };
        state(|st| {
            st.targets = vec![target];
            let a = (397, 246);
            let b = (101, 105);
            assert_eq!(selection_rect(st, a, b, MK_CONTROL), Some(target));
            assert_eq!(selection_rect(st, a, b, 0), Some(select::normalize(a, b)));
        });
        mouse(hwnd, WM_LBUTTONDOWN, (690, 330), false);
        mouse(hwnd, WM_MOUSEMOVE, (398, 248), false);
        mouse(hwnd, WM_LBUTTONUP, (398, 248), false);
        let rect = state(|st| st.editing.as_ref().unwrap().rect);
        assert_eq!((rect.right(), rect.bottom()), (398, 248));
        mouse(hwnd, WM_LBUTTONDOWN, (398, 248), false);
        unsafe { wndproc(hwnd, WM_LBUTTONUP, MK_CONTROL, 399 | (249 << 16)); }
        let rect = state(|st| st.editing.as_ref().unwrap().rect);
        assert_eq!((rect.right(), rect.bottom()), (400, 250));
    });
}

#[test]
fn ctrl_hover_follows_front_window_releases_and_confirms_with_one_click() {
    editor(|hwnd| unsafe {
        click(hwnd, (10, 100));
        assert!(selecting());
        let front = Rect { x: 130, y: 80, w: 200, h: 100 };
        let back = Rect { x: 50, y: 50, w: 520, h: 310 };
        state(|st| st.targets = vec![front, back]);
        mouse(hwnd, WM_MOUSEMOVE, (180, 120), false);
        wndproc(hwnd, WM_KEYDOWN, VK_CONTROL as usize, 0);
        assert_eq!(state(|st| st.shown), Some(front));
        wndproc(hwnd, WM_MOUSEMOVE, MK_CONTROL, 400 | (120 << 16));
        assert_eq!(state(|st| st.shown), Some(back));
        wndproc(hwnd, WM_KEYUP, VK_CONTROL as usize, 0);
        assert_eq!(state(|st| st.shown), None);
        wndproc(hwnd, WM_MOUSEMOVE, MK_CONTROL, 180 | (120 << 16));
        wndproc(hwnd, WM_LBUTTONDOWN, MK_CONTROL, 180 | (120 << 16));
        mouse(hwnd, WM_LBUTTONUP, (182, 121), false);
        assert_eq!(state(|st| st.editing.as_ref().unwrap().rect), front);
    });
}

#[test]
fn outside_click_keeps_marks_pixels_and_history() {
    editor(|hwnd| {
        button(hwnd, "shape");
        mouse(hwnd, WM_LBUTTONDOWN, (80, 80), false);
        mouse(hwnd, WM_LBUTTONUP, (240, 180), false);
        let picture = || state(|st| compose(st, st.editing.as_ref().unwrap().rect));
        let marked = picture();
        click(hwnd, (10, 10));
        assert!(editing());
        assert_eq!(picture(), marked);
        button(hwnd, "undo");
        click(hwnd, (705, 200));
        assert!(state(|st| st.doc.can_redo()));
        button(hwnd, "redo");
        assert_eq!(picture(), marked);
        button(hwnd, "clear");
        click(hwnd, (10, 10));
        button(hwnd, "undo");
        assert_eq!(picture(), marked);
    });
}

#[test]
fn outside_drag_can_reselect_a_blank_frame_but_cannot_discard_text() {
    editor(|hwnd| {
        mouse(hwnd, WM_LBUTTONDOWN, (10, 10), false);
        mouse(hwnd, WM_MOUSEMOVE, (680, 300), false);
        mouse(hwnd, WM_LBUTTONUP, (680, 300), false);
        let rect = state(|st| st.editing.as_ref().unwrap().rect);
        assert_eq!(rect, Rect { x: 10, y: 10, w: 670, h: 290 });
        button(hwnd, "text");
        click(hwnd, (100, 100));
        state(|st| st.typing.as_mut().unwrap().text.push_str("标注"));
        mouse(hwnd, WM_LBUTTONDOWN, (708, 80), false);
        mouse(hwnd, WM_MOUSEMOVE, (400, 200), false);
        mouse(hwnd, WM_LBUTTONUP, (400, 200), false);
        state(|st| {
            assert_eq!(st.editing.as_ref().unwrap().rect, rect);
            assert_eq!(st.typing.as_ref().unwrap().text, "标注");
        });
    });
}

#[test]
fn shift_recomputes_preview_without_mouse_motion_and_commits_the_release_point() {
    editor(|hwnd| {
        button(hwnd, "shape");
        let start = (364, 80); // within snapping distance of the selection centre line
        mouse(hwnd, WM_LBUTTONDOWN, start, true);
        mouse(hwnd, WM_LBUTTONUP, start, true);
        assert_eq!(state(|st| st.doc.items().len()), 0);
        mouse(hwnd, WM_LBUTTONDOWN, start, false);
        mouse(hwnd, WM_MOUSEMOVE, (444, 120), false);
        let preview = || state(|st| annot::bbox(&draft_annotation(st).unwrap()));
        assert_eq!(preview(), (360.0, 80.0, 444.0, 120.0));
        unsafe { wndproc(hwnd, WM_KEYDOWN, VK_SHIFT as usize, 0); }
        assert_eq!(preview(), (364.0, 80.0, 444.0, 160.0));
        unsafe { wndproc(hwnd, WM_KEYUP, VK_SHIFT as usize, 0); }
        assert_eq!(preview(), (360.0, 80.0, 444.0, 120.0));
        mouse(hwnd, WM_LBUTTONUP, (454, 120), true);
        state(|st| {
            assert_eq!(annot::bbox(&st.doc.items()[0]), (364.0, 80.0, 454.0, 170.0));
            assert_eq!(st.doc.items()[0].width, 2.0);
        });
        button(hwnd, "style:dashed");
        button(hwnd, "style:fill");
        assert_eq!(state(|st| st.doc.items()[0].style), Style::Filled);
        button(hwnd, "undo");
        assert_eq!(state(|st| st.doc.items()[0].style), Style::Dashed);
        button(hwnd, "redo");
        assert_eq!(state(|st| st.doc.items()[0].style), Style::Filled);
    });
}

#[test]
fn shift_draws_a_circle_locks_arrows_and_straightens_pen_samples() {
    editor(|hwnd| {
        button(hwnd, "shape");
        button(hwnd, "shape:ellipse");
        mouse(hwnd, WM_LBUTTONDOWN, (70, 70), true);
        mouse(hwnd, WM_LBUTTONUP, (142, 120), true);
        button(hwnd, "line");
        button(hwnd, "line:arrow");
        button(hwnd, "dash:dashed");
        mouse(hwnd, WM_LBUTTONDOWN, (180, 70), true);
        mouse(hwnd, WM_LBUTTONUP, (280, 90), true);
        button(hwnd, "pen");
        button(hwnd, "dash");
        mouse(hwnd, WM_LBUTTONDOWN, (300, 70), false);
        mouse(hwnd, WM_MOUSEMOVE, (355, 150), false);
        mouse(hwnd, WM_LBUTTONUP, (420, 110), true);
        state(|st| {
            let a = st.doc.items();
            assert_eq!(a[0].kind, Kind::Shape(ShapeKind::Ellipse, (70.0, 70.0), (142.0, 142.0), 0.0));
            assert_eq!(a[1].kind, Kind::Line { a: (180.0, 70.0), b: (280.0, 70.0), heads: 1, knots: Vec::new(), bend: (0.0, 0.0) });
            assert_eq!(a[1].style, Style::Dashed);
            assert_eq!(a[2].kind, Kind::Pen(vec![(300.0, 70.0), (420.0, 110.0)]));
            assert_eq!(a[2].style, Style::Solid);
        });
    });
}

#[test]
fn polygons_use_clicks_only_and_close_as_one_history_step() {
    editor(|hwnd| {
        button(hwnd, "shape");
        button(hwnd, "shape:polygon");
        click(hwnd, (80, 80));
        mouse(hwnd, WM_MOUSEMOVE, (100, 147), false);
        click(hwnd, (200, 80));
        click(hwnd, (220, 188));
        button(hwnd, "undo");
        assert_eq!(state(|st| st.polygon.len()), 2);
        click(hwnd, (200, 180));
        mouse(hwnd, WM_MOUSEMOVE, (370, 261), false);
        on_key(hwnd, VK_RETURN, false);
        let expected = Kind::Polygon(vec![(80.0, 80.0), (200.0, 80.0), (200.0, 180.0)]);
        assert_eq!(state(|st| st.doc.items()[0].kind.clone()), expected);
        on_key(hwnd, b'Z' as u16, true);
        assert!(state(|st| st.doc.items().is_empty()));
        for p in [(80, 80), (200, 80), (200, 180), (82, 83)] {
            click(hwnd, p);
        }
        assert_eq!(state(|st| st.doc.items()[0].kind.clone()), expected);
        click(hwnd, (300, 100));
        on_key(hwnd, VK_ESCAPE, false);
        assert!(state(|st| st.polygon.is_empty() && st.doc.items().len() == 1));
    });
}

#[test]
fn small_rectangle_can_be_rounded_without_resizing_first() {
    for (y, dot_y) in [(100, 82), (40, 78)] {
        editor(|hwnd| {
            button(hwnd, "shape");
            mouse(hwnd, WM_LBUTTONDOWN, (100, y), false);
            mouse(hwnd, WM_LBUTTONUP, (120, y + 20), false);
            mouse(hwnd, WM_LBUTTONDOWN, (100, dot_y), false);
            mouse(hwnd, WM_MOUSEMOVE, (110, dot_y), false);
            mouse(hwnd, WM_LBUTTONUP, (110, dot_y), false);
            state(|st| {
                assert_eq!(st.doc.items().len(), 1);
                let a = &st.doc.items()[0];
                assert_eq!(annot::bbox(a), (100., y as f32, 120., (y + 20) as f32));
                assert!(matches!(a.kind, Kind::Shape(ShapeKind::Rect, _, _, c) if c == 0.5));
            });
        });
    }
}

#[test]
fn first_shape_can_be_resized_and_moved_without_double_clicking() {
    editor(|hwnd| {
        button(hwnd, "shape");
        for (start, end) in [((80, 80), (240, 180)), ((240, 180), (270, 200)), ((160, 80), (170, 90))] {
            mouse(hwnd, WM_LBUTTONDOWN, start, false);
            mouse(hwnd, WM_MOUSEMOVE, end, false);
            mouse(hwnd, WM_LBUTTONUP, end, false);
        }
        state(|st| {
            assert_eq!(st.doc.items().len(), 1);
            assert_eq!(annot::bbox(&st.doc.items()[0]), (90., 90., 280., 210.));
        });
    });
}

#[test]
fn dragging_over_an_existing_mark_draws_until_double_click_selects_it() {
    editor(|hwnd| {
        button(hwnd, "shape");
        mouse(hwnd, WM_LBUTTONDOWN, (80, 80), false);
        mouse(hwnd, WM_LBUTTONUP, (240, 180), false);
        click(hwnd, (320, 220)); // Leave the first shape's automatic edit mode.
        mouse(hwnd, WM_LBUTTONDOWN, (80, 80), false);
        mouse(hwnd, WM_LBUTTONUP, (150, 230), false);
        assert!(!state(|st| st.editing_item));
        assert_eq!(state(|st| st.doc.items().len()), 2);
        let p = (200, 80);
        button(hwnd, "number");
        click(hwnd, p);
        mouse(hwnd, WM_LBUTTONDBLCLK, p, false);
        mouse(hwnd, WM_LBUTTONUP, p, false);
        assert!(state(|st| st.doc.items().len() == 2 && st.selected == Some(0) && st.editing_item));
        mouse(hwnd, WM_LBUTTONDOWN, p, false);
        mouse(hwnd, WM_MOUSEMOVE, (210, 90), false);
        mouse(hwnd, WM_LBUTTONUP, (210, 90), false);
        assert_eq!(state(|st| annot::bbox(&st.doc.items()[0])), (90., 90., 250., 190.));
    });
}

#[test]
fn lines_bend_in_both_directions_and_support_editable_s_curves() {
    editor(|hwnd| {
        button(hwnd, "line");
        mouse(hwnd, WM_LBUTTONDOWN, (90, 170), false);
        mouse(hwnd, WM_LBUTTONUP, (390, 170), false);
        button(hwnd, "bend");
        let track = state(|st| match &st.popup.as_ref().unwrap().kind {
            PopupKind::Slider { layout, .. } => layout.track,
            _ => panic!(),
        });
        for pct in [-50., 50., 0.] {
            click(hwnd, (picker::slider_knob(track, pct, -100., 100.), track.y));
            assert!((state(|st| bend_value(st)) - pct).abs() <= 1.);
        }
        click(hwnd, (50, 50));
        button(hwnd, "line:s");
        let count = || state(|st| match &st.doc.items()[0].kind {
            Kind::Line { knots, .. } => knots.len()+2,
            _ => panic!(),
        });
        assert_eq!(count(), 4);
        mouse(hwnd, WM_LBUTTONDOWN, (190, 116), false);
        mouse(hwnd, WM_MOUSEMOVE, (190, 90), false);
        mouse(hwnd, WM_LBUTTONUP, (190, 90), false);
        state(|st| {
            let line = &st.doc.items()[0];
            assert!(annot::hit(line, (190., 90.), 1.));
            assert!(annot::hit(line, (290., 224.), 1.));
            assert!(compose(st, st.editing.as_ref().unwrap().rect).contains(&0xe5));
        });
        button(hwnd, "line:add");
        assert_eq!(count(), 5);
        button(hwnd, "line:remove");
        assert_eq!(count(), 4);
        button(hwnd, "undo");
        assert_eq!(count(), 5);
    });
}

#[test]
fn shift_replaces_only_the_live_edge_of_a_freehand_shape() {
    editor(|hwnd| {
        button(hwnd, "shape");
        button(hwnd, "shape:free");
        mouse(hwnd, WM_LBUTTONDOWN, (60, 60), false);
        mouse(hwnd, WM_MOUSEMOVE, (90, 80), false);
        mouse(hwnd, WM_MOUSEMOVE, (110, 125), true);
        mouse(hwnd, WM_MOUSEMOVE, (210, 100), true);
        mouse(hwnd, WM_MOUSEMOVE, (190, 140), false);
        mouse(hwnd, WM_LBUTTONUP, (80, 160), false);
        let expected = vec![(60., 60.), (90., 80.), (210., 100.), (190., 140.), (80., 160.)];
        assert_eq!(state(|st| st.doc.items()[0].kind.clone()), Kind::Freeform(expected));
    });
}

#[test]
fn a_closed_freehand_stroke_survives_releasing_at_the_first_point() {
    editor(|hwnd| {
        state(|st| st.editing.as_mut().unwrap().rect.h = 430);
        button(hwnd, "shape");
        button(hwnd, "shape:free");
        mouse(hwnd, WM_LBUTTONDOWN, (60, 60), false);
        mouse(hwnd, WM_MOUSEMOVE, (140, 130), false);
        mouse(hwnd, WM_MOUSEMOVE, (65, 120), false);
        mouse(hwnd, WM_LBUTTONUP, (60, 60), false);
        assert!(state(|st| matches!(st.doc.items()[0].kind, Kind::Freeform(_))));
        button(hwnd, "text");
        assert_eq!(state(|st| st.tool), Some("text"));
    });
}

#[test]
fn changing_number_style_preserves_the_value_and_applies_to_the_next_number() {
    editor(|hwnd| {
        button(hwnd, "number");
        click(hwnd, (80, 80));
        button(hwnd, "number:frame");
        click(hwnd, (180, 80));
        state(|st| {
            assert_eq!(st.doc.numbers(), 2);
            for (index, item) in st.doc.items().iter().enumerate() {
                assert!(matches!(item.kind, Kind::Number { n, style: NumberStyle::Frame, .. } if n == index as u32 + 1));
            }
        });
        button(hwnd, "undo");
        button(hwnd, "undo");
        assert!(state(|st| matches!(st.doc.items()[0].kind, Kind::Number { n: 1, style: NumberStyle::Disc, .. })));
    });
}
