//! Full-screen region-selection overlay.
//!
//! Shows the frozen frame dimmed over the whole virtual desktop; dragging reveals the selected
//! part at full brightness. The frame was captured by the daemon *before* this window existed,
//! so transient UI (menus, tooltips) is already in the picture and cannot be lost here.
use crate::annot::{self, Annotation, Kind, NumberStyle, Style};
use crate::handles::{self, Handle};
use crate::pick;
use crate::picker;
use crate::snap;
use super::clip;
use super::textmask;
use crate::raster::Surface;
use crate::shapes::{Pt, ShapeKind};
use crate::toolbar;
use crate::select::{self, Rect};
use oxelis_ipc::FrameHeader;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{copy_nonoverlapping, null, null_mut};
use windows_sys::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    AlphaBlend, CreatePen, CreateSolidBrush, DeleteDC, Polygon, AC_SRC_OVER, BLENDFUNCTION, DeleteObject, Ellipse, GetStockObject, NULL_BRUSH, PS_SOLID, DrawTextW, EndPaint, FillRect, FrameRect, GetDC,
    InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor, SetViewportOrgEx, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CALCRECT,
    DT_CENTER, DT_END_ELLIPSIS, DT_EXPANDTABS, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, PAINTSTRUCT,
    SRCCOPY, SetDIBitsToDevice, TRANSPARENT, UpdateWindow,
};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Input::Ime::{ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT, COMPOSITIONFORM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, LoadCursorW,
    PostMessageW, PostQuitMessage, RegisterClassW, SetCursor, SetForegroundWindow, ShowWindow, TranslateMessage,
    IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, MSG, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_DESTROY, WM_ERASEBKGND,
    WM_APP, WM_TIMER, WM_CHAR, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR,
    CS_DBLCLKS, WM_LBUTTONDBLCLK, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub enum Outcome {
    /// `bgra` is the selected region, tightly packed (`rect.w * 4` bytes per row).
    /// `text` is the recognized text (layout preserved) when OCR ran and succeeded.
    Selected { rect: Rect, bgra: Vec<u8>, text: Option<String> },
    Cancelled,
    Failed(String),
}

pub struct OcrOptions {
    pub enabled: bool,
    /// Windows OCR language: "auto" (English + Chinese merged), "profile", or a BCP-47 tag.
    pub lang: Option<String>,
}

/// Posted by the OCR thread; `lparam` carries a `Box<OcrPayload>`.
const WM_OCR_DONE: u32 = WM_APP + 1;
const WM_TEXT_ACTION_DONE: u32 = WM_APP + 2;
mod result_panel;
#[cfg(test)]
mod tests;
/// Lines of recognized text (or the error) and how long recognition took.
type OcrPayload = (Result<Vec<String>, String>, Vec<Vec<crate::ocr::Mark>>, u128);
const CF_UNICODETEXT: u32 = 13;
mod edges;
mod memory;
use crate::capture::{self, Flag, Preferences};

const MK_CONTROL: WPARAM = 0x0008;
const MK_SHIFT: WPARAM = 0x0004;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Dimmed frame, crosshair, dragging.
    Selecting,
    /// A selection exists: handles, toolbar.
    Editing,
    /// Selection made, recognition running in the background.
    Recognizing,
    /// Recognized text shown next to the selection.
    Result,
}

struct Chosen {
    rect: Rect,
    bgra: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShapeTool {
    Regular(ShapeKind),
    Polygon,
    Freehand,
}

/// What the active drawing tool draws with.
#[derive(Clone, Copy)]
struct ToolOptions {
    shape: ShapeTool,
    corner: f32,
    shape_style: Style,
    line_style: Style,
    number_style: NumberStyle,
    /// Arrow heads of the line tool: 0, 1 or 2.
    heads: u8,
    bend_pct: f32,
    s_curve: bool,
    color: u32,
    /// The same colour as hue, saturation, value: the hue must survive a grey (which has none).
    hsv: picker::Hsv,
    width: f32,
    /// The sub-tool of "local": mosaic, lens, focus, marker.
    local: &'static str,
    /// Sizes: text height, numbered disc radius, eraser radius, mosaic block, lens radius, marker width.
    text_px: f32,
    /// A rectangle round typed text (off by default).
    text_border: bool,
    number_r: f32,
    erase_r: f32,
    block: f32,
    lens_r: f32,
    marker_w: f32,
}

impl Default for ToolOptions {
    fn default() -> Self {
        let color = toolbar::PALETTE[0];
        Self {
            shape: ShapeTool::Regular(ShapeKind::Rect), corner: 0., shape_style: Style::Solid,
            line_style: Style::Solid, number_style: NumberStyle::Disc,
            heads: 0, bend_pct: 0.0, s_curve: false, color, hsv: picker::rgb_to_hsv(color), width: 2.0, local: "mosaic",
            text_px: 24.0, text_border: false, number_r: 10.0, erase_r: 16.0,
            block: 10.0, lens_r: 70.0, marker_w: 18.0,
        }
    }
}

/// What a popup under a cell of the second row shows.
enum PopupKind {
    /// The colour square, hue bar and ready-made colours.
    Color(picker::ColorLayout),
    /// A slider with a preview: the size of what the tool draws.
    Slider { which: &'static str, layout: picker::SliderLayout },
}

struct Popup {
    kind: PopupKind,
    digits: Option<String>,
}

impl Popup {
    fn is_size(&self) -> bool {
        matches!(self.kind, PopupKind::Slider { which: "size", .. })
    }

    fn frame(&self) -> Rect {
        match &self.kind {
            PopupKind::Color(l) => l.frame,
            PopupKind::Slider { layout, .. } => layout.frame,
        }
    }
}

/// What the mouse is dragging inside a popup.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Grab {
    Square,
    Hue,
    Slider,
}

/// Retain the raw mouse-down point when toggling between guides and Shift constraints.
struct Draft {
    anchor: Pt,
    points: Vec<Pt>,
    straight_from: Option<usize>,
}

/// Text being typed on the picture.
struct Typing {
    at: (f32, f32),
    text: String,
    /// The first half of a character outside the Basic Multilingual Plane, waiting for its second half.
    high: Option<u16>,
}

/// A selected annotation held by the mouse: by a handle, or (no handle) by its body.
struct ItemDrag {
    index: usize,
    grip: Option<annot::Grip>,
    /// Where the mouse went down, and where the handle was.
    from: (f32, f32),
    anchor: (f32, f32),
    before: Annotation,
}

/// The colour picker's settings.
struct PickState {
    format: pick::Format,
    sample: pick::Sample,
    /// What was copied last, shown next to the loupe.
    copied: Option<String>,
}

/// The selection while it can still be changed (phase `Editing`).
struct Editing {
    rect: Rect,
    /// A handle being dragged: which, where the mouse was, what the selection was.
    drag: Option<(Handle, (i32, i32), Rect)>,
    hover_handle: Option<Handle>,
    hover_item: Option<usize>,
    /// The toolbar button the mouse went down on (it acts when the mouse comes up on it too).
    pressed: Option<usize>,
    items: Vec<toolbar::Item>,
    /// The toolbars are hidden (Tab): only the selection and its handles stay.
    hidden: bool,
}

const WHITE: u32 = rgb(0xFF, 0xFF, 0xFF);
const MIN_SELECTION: i32 = 4;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16 // COLORREF is 0x00BBGGRR
}

/// 0xRRGGBB (the palette) as a GDI COLORREF.
const fn cr(c: u32) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

/// A box of Oxelis's own chrome: palette fill, one-pixel line, two corners cut.
unsafe fn chrome_box(dc: HDC, st: &State, r: Rect) {
    panel_box(dc, st.pal, r, crate::chrome::CUT);
}

unsafe fn panel_box(dc: HDC, pal: crate::chrome::Palette, r: Rect, cut: i32) {
    let brush = CreateSolidBrush(cr(pal.bg));
    let pen = CreatePen(PS_SOLID, 1, cr(pal.line));
    let (ob, op) = (SelectObject(dc, brush), SelectObject(dc, pen));
    let pts = crate::chrome::cut_outline(r.x, r.y, r.right(), r.bottom(), cut).map(|(x, y)| POINT { x, y });
    Polygon(dc, pts.as_ptr(), pts.len() as i32);
    SelectObject(dc, ob);
    SelectObject(dc, op);
    DeleteObject(brush);
    DeleteObject(pen);
}

/// `color` (0xRRGGBB) at `alpha` (0..255) over the rectangle.
unsafe fn blend_rect(dc: HDC, r: Rect, color: u32, alpha: u8) {
    let src = CreateCompatibleDC(dc);
    let bmp = CreateCompatibleBitmap(dc, 1, 1);
    let old = SelectObject(src, bmp);
    let brush = CreateSolidBrush(cr(color));
    FillRect(src, &RECT { left: 0, top: 0, right: 1, bottom: 1 }, brush);
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: 0 };
    AlphaBlend(dc, r.x, r.y, r.w, r.h, src, 0, 0, 1, 1, blend);
    SelectObject(src, old);
    DeleteObject(bmp);
    DeleteObject(brush);
    DeleteDC(src);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

struct State {
    width: i32,
    height: i32,
    /// Top-left of the frame on the virtual desktop (physical pixels, may be negative).
    origin: (i32, i32),
    orig: Dib,
    dim: Dib,
    font: HFONT,
    hint_font: HFONT,
    numbers: HFONT,
    mono: HFONT,
    /// For CJK characters in the result grid: one face for all of them, so that no glyph comes from
    /// a different fallback font than its neighbours.
    cjk: HFONT,
    accent: HBRUSH,
    /// The colours of Oxelis's own chrome: graphite or ink, by the brightness of the screen.
    pal: crate::chrome::Palette,
    /// Frame count of the scan line, and whether the system wants no motion.
    scan: i32,
    /// Frames left of the toolbars' short slide into place.
    slide: i32,
    /// Frames left of the thick guide line after a snap.
    flash: i32,
    calm: bool,
    /// Label and handle colors: a dark band with a white center is visible on any background.
    dark: HBRUSH,
    white: HBRUSH,
    /// Cached one-pixel source for the translucent guides. Only the short arms are solid.
    guide_source: Option<Dib>,
    guide_dark: HBRUSH,
    guide_light: HBRUSH,
    extensions: crate::extensions::Extensions,
    /// Cursor in frame coordinates (we hide the system cursor and draw our own crosshair).
    cursor: (i32, i32),
    targets: Vec<Rect>,
    /// Original mouse-down point, before snapping.
    drag: Option<(i32, i32)>,
    /// Keep the Ctrl-click target stable through mouse-up and slight hand movement.
    window_click: Option<Rect>,
    /// Selection as last invalidated, so the next move repaints both old and new areas.
    shown: Option<Rect>,
    activated: bool,
    outcome: Option<Outcome>,
    phase: Phase,
    ocr: OcrOptions,
    chosen: Option<Chosen>,
    /// `None` until recognition has finished; then the lines (or the error) and the time taken.
    text: Option<(Result<Vec<String>, String>, u128)>,
    /// Per line of the text: the stretches (in cells) the recognition was not sure about.
    marks: Vec<Vec<crate::ocr::Mark>>,
    /// Show the placeholder for pictures (`ocr::ICON`) or leave their cells blank. Key `I`.
    icons: bool,
    /// Draw the character grid behind the text (key `G`).
    grid: bool,
    /// The selection being edited, in phase `Editing`.
    editing: Option<Editing>,
    /// What was drawn on the selection.
    doc: annot::Document,
    /// The drawing tool in use ("shape", "line", "pen").
    tool: Option<&'static str>,
    prefs: Preferences,
    memory: memory::Memory,
    opts: ToolOptions,
    /// The points of the stroke being drawn (frame coordinates).
    draft: Option<Draft>,
    /// Clicked vertices only. The hovering endpoint is never part of the saved polygon.
    polygon: Vec<Pt>,
    shift: bool,
    popup: Option<Popup>,
    grab: Option<Grab>,
    typing: Option<Typing>,
    pick: PickState,
    /// Guide lines to draw while a shape is dragged.
    guides: Vec<snap::Guide>,
    /// Where the panels were drawn last (a click on them is no click outside the selection).
    panel_rects: std::cell::RefCell<Vec<Rect>>,
    /// Short feedback such as "copied", shown in the panel.
    notice: Option<&'static str>,
    text_actions: Vec<super::text_actions::Button>,
    text_action_rects: std::cell::RefCell<Vec<Rect>>,
    text_action_reply: Option<result_panel::Pending>,
    text_panel_override: Option<(usize, Vec<String>)>,
    text_action_notice: String,
    /// First visible line of the result panel (mouse wheel).
    scroll: usize,
    /// How many lines the panel could show when it was last drawn.
    visible: Cell<usize>,
    /// Width of one character cell of the panel font, as measured when it was last drawn.
    cell_w: Cell<i32>,
    /// A one-line hint over the picture (toolbars hidden, colour picker on).
    hint: Option<String>,
    /// The annotation whose handles are shown: it can be moved, resized and restyled.
    selected: Option<usize>,
    /// Only the first editable mark in a capture starts with drag handles.
    first_edit_pending: bool,
    editing_item: bool,
    double_target: Option<(usize, usize)>,
    /// A selected annotation being moved or resized with the mouse.
    item_drag: Option<ItemDrag>,
    /// What the selected annotation was before the options changed it (one undo step when they stop).
    style_before: Option<(usize, Annotation)>,
    /// Typed text that is being typed again: the annotation as it was.
    retyping: Option<(usize, Annotation)>,
    /// The text caret is in its visible half of the blink.
    caret_on: bool,
    /// The list of shortcut keys is shown (F1 or ?).
    help: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// What a message handler decided; acted on *after* the state borrow is released, because
/// `DestroyWindow` re-enters the window procedure.
enum Action {
    None,
    Close,
    /// Redraw the whole window.
    Repaint,
}

unsafe fn make_dib(screen: HDC, w: i32, h: i32) -> Option<Dib> {
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h; // top-down
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        return None;
    }
    let dc = CreateCompatibleDC(screen);
    if dc.is_null() {
        DeleteObject(bmp);
        return None;
    }
    let old = SelectObject(dc, bmp);
    Some(Dib { dc, bmp, old, bits: bits as *mut u8 })
}

unsafe fn free_dib(d: &Dib) {
    SelectObject(d.dc, d.old);
    DeleteObject(d.bmp);
    DeleteDC(d.dc);
}

/// Runs the overlay until the user selects, cancels or something fails.
pub fn run(header: &FrameHeader, pixels: &[u8], spawned_ms: u64, ocr: OcrOptions) -> Outcome {
    with_frame(header, pixels, ocr, || {
        let values = oxelis_ipc::config::read_all();
        let saved = |key: &str| values.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let prior = saved(capture::OPTIONS).unwrap_or("");
        STATE.with(|s| {
            let mut state = s.borrow_mut();
            let st = state.as_mut().unwrap();
            st.prefs = Preferences::parse(&values);
            if st.prefs.on(Flag::Remember) {
                st.memory = memory::Memory::parse(prior);
                if let Some((format, sample)) = st.memory.picker {
                    st.pick.format = format;
                    st.pick.sample = sample;
                }
            }
            if saved(capture::GUIDE).is_some() || !st.extensions.has_guide_mode {
                use crate::extensions::GuideMode;
                st.extensions.guide_mode = [GuideMode::Hidden, GuideMode::Short, GuideMode::Full][st.prefs.guide];
            }
            if saved(capture::LAYOUT).is_some() { st.extensions.clear_toolbar(); }
        });
        let outcome = unsafe { show(header, spawned_ms) };
        STATE.with(|s| {
            let mut state = s.borrow_mut();
            let st = state.as_mut().unwrap();
            if st.prefs.on(Flag::Remember) {
                memory::switch(st, None);
                let next = st.memory.encode();
                if next != prior { let _ = oxelis_ipc::config::set(capture::OPTIONS, &next); }
            }
        });
        outcome
    })
}

/// Set up the editor and release its GDI resources after the window or off-screen test finishes.
fn with_frame(header: &FrameHeader, pixels: &[u8], ocr: OcrOptions, edit: impl FnOnce() -> Outcome) -> Outcome {
    unsafe {
        let (w, h) = (header.width as i32, header.height as i32);
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Outcome::Failed("GetDC(NULL) failed".into());
        }
        let orig = make_dib(screen, w, h);
        let dim = make_dib(screen, w, h);
        ReleaseDC(null_mut(), screen);
        let (Some(orig), Some(dim)) = (orig, dim) else {
            return Outcome::Failed("could not create the frame bitmaps".into());
        };

        // frame -> original bitmap (row by row: the frame may have padding), original -> dimmed
        let row = w as usize * 4;
        for y in 0..h as usize {
            copy_nonoverlapping(pixels.as_ptr().add(y * header.stride as usize), orig.bits.add(y * row), row);
        }
        copy_nonoverlapping(orig.bits, dim.bits, row * h as usize);
        select::dim_pixels(std::slice::from_raw_parts_mut(dim.bits, row * h as usize));

        let ui_font = |name: &str, px: i32| CreateFontW(
            -px, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0,
            wide(name).as_ptr(),
        );
        let face = if oxelis_i18n::current().starts_with("zh") { "Microsoft YaHei UI" } else { "Segoe UI" };
        let font = ui_font(face, crate::chrome::UI_PX);
        let hint_font = ui_font(face, crate::chrome::HINT_PX);
        let numbers = ui_font("Segoe UI", crate::chrome::UI_PX);
        let mono = ui_font("Consolas", 15);
        let cjk = ui_font("Microsoft YaHei UI", 15);
        let luma = crate::chrome::mean_luma(std::slice::from_raw_parts(orig.bits, (w * h * 4) as usize), w, h);
        let runtime = if oxelis_ipc::config::extensions_enabled() {
            std::fs::read_to_string(crate::ext::root().join("runtime.txt")).unwrap_or_default()
        } else {
            String::new()
        };
        crate::chrome::load_runtime(&runtime);
        let extensions = crate::extensions::Extensions::parse(&runtime);
        let pal = crate::chrome::for_luma(luma);
        let calm = reduced_motion();
        let light = extensions.guide_light.unwrap_or(pal.active);
        let guide_source = make_dib(orig.dc, 1, 1);
        if let Some(src) = &guide_source {
            src.bits.cast::<u32>().write(light | 0xff00_0000);
        }
        let state = State {
            width: w,
            height: h,
            origin: (header.origin_x, header.origin_y),
            orig,
            dim,
            font,
            hint_font,
            numbers,
            mono,
            cjk,
            accent: CreateSolidBrush(cr(crate::chrome::accent())),
            pal,
            scan: 0,
            slide: 0,
            flash: 0,
            calm,
            dark: CreateSolidBrush(rgb(0x10, 0x10, 0x10)),
            white: CreateSolidBrush(WHITE),
            guide_source,
            guide_dark: CreateSolidBrush(cr(extensions.guide_dark.unwrap_or(crate::chrome::GUIDE_SHADOW))),
            guide_light: CreateSolidBrush(cr(light)),
            extensions,
            cursor: (0, 0),
            drag: None,
            shown: None,
            window_click: None,
            targets: Vec::new(),
            activated: false,
            outcome: None,
            phase: Phase::Selecting,
            ocr,
            chosen: None,
            text: None,
            marks: Vec::new(),
            icons: true,
            grid: false,
            editing: None,
            doc: annot::Document::default(),
            tool: None,
            prefs: Preferences::parse(&[]),
            memory: memory::Memory::default(),
            opts: ToolOptions::default(),
            draft: None,
            polygon: Vec::new(),
            shift: false,
            popup: None,
            grab: None,
            typing: None,
            pick: PickState { format: pick::Format::Hex, sample: pick::Sample::One, copied: None },
            guides: Vec::new(),
            panel_rects: std::cell::RefCell::new(Vec::new()),
            notice: None,
            text_actions: super::text_actions::buttons(&runtime),
            text_action_rects: Default::default(),
            text_action_reply: None,
            text_panel_override: None,
            text_action_notice: String::new(),
            scroll: 0,
            visible: Cell::new(1),
            cell_w: Cell::new(9),
            hint: None,
            selected: None,
            first_edit_pending: true,
            editing_item: false,
            double_target: None,
            item_drag: None,
            style_before: None,
            retyping: None,
            caret_on: true,
            help: false,
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));

        let outcome = edit();

        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().take() {
                free_dib(&st.orig);
                free_dib(&st.dim);
                DeleteObject(st.font);
                DeleteObject(st.hint_font);
                DeleteObject(st.numbers);
                DeleteObject(st.mono);
                DeleteObject(st.cjk);
                DeleteObject(st.accent);
                DeleteObject(st.dark);
                DeleteObject(st.white);
                if let Some(src) = &st.guide_source {
                    free_dib(src);
                }
                DeleteObject(st.guide_dark);
                DeleteObject(st.guide_light);
            }
        });
        outcome
    }
}

unsafe fn show(header: &FrameHeader, spawned_ms: u64) -> Outcome {
    let hinst = GetModuleHandleW(null());
    let class = wide("OxelisSelectionOverlay");
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.style = CS_DBLCLKS;
    wc.hInstance = hinst;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_CROSS);
    if RegisterClassW(&wc) == 0 {
        return Outcome::Failed("RegisterClassW failed".into());
    }
    STATE.with(|s| {
        let mut state = s.borrow_mut();
        let st = state.as_mut().unwrap();
        if st.prefs.on(Flag::Windows) { st.targets = edges::collect(st.origin, st.width, st.height); }
    });
    // Covers the whole virtual desktop; top-most, no taskbar button.
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class.as_ptr(),
        wide("Oxelis").as_ptr(),
        WS_POPUP,
        header.origin_x,
        header.origin_y,
        header.width as i32,
        header.height as i32,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return Outcome::Failed("CreateWindowExW failed".into());
    }
    // Letters are shortcuts here (R, H, I, G): an input method must not take them. It is given
    // back only while text is being typed (see `ime_follow`).
    ime_off(hwnd);
    let mut pt = POINT { x: 0, y: 0 };
    if GetCursorPos(&mut pt) != 0 {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.cursor = (pt.x - header.origin_x, pt.y - header.origin_y);
                if GetKeyState(VK_CONTROL as i32) < 0 {
                    st.shown = window_at(st, st.cursor);
                }
            }
        });
    }
    ShowWindow(hwnd, SW_SHOW);
    UpdateWindow(hwnd); // paints synchronously, so the timing below is "on screen"
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    println!(
        "overlay on screen {} ms after capture ({} ms after worker start)",
        since.saturating_sub(header.captured_at_unix_ms),
        since.saturating_sub(spawned_ms)
    );

    let mut msg: MSG = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    STATE
        .with(|s| s.borrow_mut().as_mut().and_then(|st| st.outcome.take()))
        .unwrap_or(Outcome::Cancelled)
}

fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    ((lparam & 0xFFFF) as u16 as i16 as i32, ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32)
}

fn to_rect(r: Rect) -> RECT {
    RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn editing() -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.phase == Phase::Editing))
}

fn result_phase() -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| matches!(st.phase, Phase::Recognizing | Phase::Result)))
}

fn inside(r: Rect, p: (i32, i32)) -> bool {
    p.0 >= r.x && p.0 < r.right() && p.1 >= r.y && p.1 < r.bottom()
}

const TIMER_CARET: usize = 7;
const TIMER_SCAN: usize = 8;
const TIMER_SLIDE: usize = 9;

thread_local! {
    static CARET_TIMER: Cell<bool> = const { Cell::new(false) };
}

/// The blink timer runs only while text is being typed: a window that is not typing has no timer, so
/// an idle overlay costs nothing.
unsafe fn caret_timer(hwnd: HWND, typing: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
    CARET_TIMER.with(|on| {
        if typing && !on.get() {
            SetTimer(hwnd, TIMER_CARET, 530, None);
            on.set(true);
        } else if !typing && on.get() {
            KillTimer(hwnd, TIMER_CARET);
            on.set(false);
        }
    });
}

thread_local! {
    static SLIDE_TIMER: Cell<bool> = const { Cell::new(false) };
    static SCAN_TIMER: Cell<bool> = const { Cell::new(false) };
}

/// Does the system ask for no animations (Settings > Accessibility > Visual effects)?
fn reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut on: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut c_void, 0) };
    ok != 0 && on == 0
}

/// The 16 ms timer of the toolbars' slide exists for the six frames it takes.
unsafe fn slide_timer(hwnd: HWND, sliding: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
    SLIDE_TIMER.with(|on| {
        if sliding && !on.get() {
            SetTimer(hwnd, TIMER_SLIDE, 16, None);
            on.set(true);
        } else if !sliding && on.get() {
            KillTimer(hwnd, TIMER_SLIDE);
            on.set(false);
        }
    });
}

/// How far the toolbars are still off their place, in pixels: they glide in from the side of the
/// selection they are on, slowing down.
fn slide_offset(st: &State, below: bool) -> i32 {
    let d = st.slide * st.slide / 2;
    if below { d } else { -d }
}

/// The scan line runs only while something is being recognized: a 40 ms timer that exists for those
/// seconds and is gone when the result is there, so an idle overlay costs nothing.
unsafe fn scan_timer(hwnd: HWND, scanning: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
    SCAN_TIMER.with(|on| {
        if scanning && !on.get() {
            SetTimer(hwnd, TIMER_SCAN, 40, None);
            on.set(true);
        } else if !scanning && on.get() {
            KillTimer(hwnd, TIMER_SCAN);
            on.set(false);
            InvalidateRect(hwnd, null(), 0); // wipe the last frame of the line
        }
    });
}

thread_local! {
    /// The window's own input-method context while it is taken away, and whether it is attached now.
    static IME: Cell<(isize, isize, bool)> = const { Cell::new((0, 0, true)) };
}

/// Takes the input method away from the window, so that R, T, Y... reach it as plain keys.
unsafe fn ime_off(hwnd: HWND) {
    use windows_sys::Win32::UI::Input::Ime::ImmAssociateContext;
    let old = ImmAssociateContext(hwnd, null_mut());
    if !old.is_null() {
        IME.with(|c| c.set((hwnd as isize, old as isize, false)));
    }
}

/// Attaches the input method while text is typed and takes it away again afterwards.
unsafe fn ime_follow(typing: bool) {
    use windows_sys::Win32::UI::Input::Ime::ImmAssociateContext;
    IME.with(|c| {
        let (hwnd, himc, attached) = c.get();
        if himc != 0 && attached != typing {
            ImmAssociateContext(hwnd as HWND, if typing { himc as _ } else { null_mut() });
            c.set((hwnd, himc, typing));
        }
    });
}

/// Back to choosing a region on the same frozen picture: whatever was recognized
/// belonged to the old region and goes.
fn reset_to_selecting(st: &mut State, p: (i32, i32)) -> bool {
    // A click in the dimmed area must never discard work, including a cleared
    // document that can still be restored with Undo.
    if st.doc.can_undo() || st.doc.can_redo() || st.typing.is_some() || st.draft.is_some() || !st.polygon.is_empty() {
        return false;
    }
    st.popup = None;
    st.phase = Phase::Selecting;
    st.editing = None;
    st.chosen = None;
    st.text = None;
    st.marks.clear();
    st.notice = None;
    st.text_action_rects.get_mut().clear();
    st.text_action_reply = None;
    st.text_panel_override = None;
    st.text_action_notice.clear();
    st.scroll = 0;
    st.shown = None;
    st.cursor = p;
    st.drag = Some(p);
    st.window_click = None;
    true
}

fn selecting() -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.phase == Phase::Selecting))
}

/// The result to hand back when the overlay closes now: the selection (with whatever text has been
/// recognized so far) if one was made, otherwise "cancelled".
fn outcome_now(st: &mut State) -> Outcome {
    match st.chosen.take() {
        Some(c) => {
            let text = match &st.text {
                Some((Ok(lines), _)) if !lines.is_empty() => {
                    Some(lines.iter().map(|l| crate::ocr::show_icons(l, st.icons)).collect::<Vec<_>>().join("\n"))
                }
                _ => None,
            };
            Outcome::Selected { rect: c.rect, bgra: c.bgra, text }
        }
        None => Outcome::Cancelled,
    }
}

fn window_at(st: &State, p: (i32, i32)) -> Option<Rect> {
    // Top-level windows are in Z order, followed by monitor bounds.
    st.targets.iter().copied().find(|&r| r.w >= MIN_SELECTION && r.h >= MIN_SELECTION && inside(r, p))
}

fn selection_rect(st: &State, a: (i32, i32), p: (i32, i32), keys: WPARAM) -> Option<Rect> {
    if st.window_click.is_some() && (a.0 - p.0).abs().max((a.1 - p.1).abs()) < MIN_SELECTION {
        return st.window_click;
    }
    let r = select::clamp(select::normalize(a, p), st.width, st.height)?;
    if keys & MK_CONTROL == 0 || r.w < MIN_SELECTION || r.h < MIN_SELECTION { return Some(r); }
    Some(handles::snap_edges(r, None, &st.targets, st.width, st.height))
}

fn adjust_rect(start: Rect, handle: Handle, from: (i32, i32), p: (i32, i32), keys: WPARAM,
    targets: &[Rect], (w, h): (i32, i32)) -> Rect {
    let r = handles::drag(start, handle, p.0 - from.0, p.1 - from.1, keys & MK_SHIFT != 0, w, h);
    if keys & MK_CONTROL == 0 || keys & MK_SHIFT != 0 || p == from { return r; }
    handles::snap_edges(r, Some(handle), targets, w, h)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let double = msg == WM_LBUTTONDBLCLK;
    let msg = if double { WM_LBUTTONDOWN } else { msg };
    match msg {
        WM_ERASEBKGND => 1, // we paint every pixel ourselves
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_SETCURSOR => {
            if selecting() {
                let hidden = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.extensions.guide_mode == crate::extensions::GuideMode::Hidden));
                SetCursor(if hidden { LoadCursorW(null_mut(), IDC_ARROW) } else { null_mut() });
            } else {
                let shape = STATE.with(|s| {
                    let b = s.borrow();
                    let st = b.as_ref()?;
                    // a drawing tool is active and the mouse is over the picture: a crosshair
                    let (mut pt, tool) = (POINT { x: 0, y: 0 }, st.tool.is_some());
                    GetCursorPos(&mut pt);
                    let tool_cursor = tool && st.editing.as_ref().is_some_and(|e| inside(e.rect, (pt.x - st.origin.0, pt.y - st.origin.1)));
                    st.editing.as_ref().map(|ed| match (ed.drag.map(|d| d.0).or(ed.hover_handle), ed.hover_item) {
                        (Some(Handle::N | Handle::S), _) => IDC_SIZENS,
                        (Some(Handle::W | Handle::E), _) => IDC_SIZEWE,
                        (Some(Handle::NW | Handle::SE), _) => IDC_SIZENWSE,
                        (Some(Handle::NE | Handle::SW), _) => IDC_SIZENESW,
                        (Some(Handle::Move), _) => IDC_SIZEALL,
                        (None, Some(_)) => IDC_HAND,
                        (None, None) if tool_cursor => IDC_CROSS,
                        (None, None) => IDC_ARROW,
                    })
                });
                SetCursor(LoadCursorW(null_mut(), shape.unwrap_or(IDC_ARROW)));
            }
            1
        }
        WM_ACTIVATE => {
            let inactive = (wparam & 0xFFFF) as u32 == WA_INACTIVE;
            let action = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return Action::None };
                if !inactive {
                    st.activated = true;
                    Action::None
                } else if st.activated && st.outcome.is_none() {
                    st.outcome = Some(outcome_now(st)); // user switched away
                    Action::Close
                } else {
                    Action::None
                }
            });
            if matches!(action, Action::Close) {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_KEYDOWN | WM_KEYUP if wparam as u16 == VK_CONTROL && selecting() => {
            let keys = if msg == WM_KEYDOWN { MK_CONTROL } else { 0 };
            STATE.with(|s| {
                let mut state = s.borrow_mut();
                let Some(st) = state.as_mut() else { return };
                let next = match st.drag {
                    Some(a) => selection_rect(st, a, st.cursor, keys),
                    None if keys != 0 => window_at(st, st.cursor),
                    None => None,
                };
                if st.shown != next {
                    st.shown = next;
                    InvalidateRect(hwnd, null(), 0);
                }
            });
            0
        }
        WM_LBUTTONDOWN if selecting() => {
            let p = lparam_xy(lparam);
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.drag = Some(p);
                    st.cursor = p;
                    st.window_click = if wparam & MK_CONTROL != 0 { window_at(st, p) } else { None };
                    st.shown = st.window_click;
                }
            });
            SetCapture(hwnd);
            InvalidateRect(hwnd, null(), 0); // the hint text goes away
            0
        }
        WM_MOUSEMOVE if selecting() => {
            let p = lparam_xy(lparam);
            let dirty = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return Vec::new() };
                let (w, h) = (st.width, st.height);
                let old = std::mem::replace(&mut st.cursor, p);
                let mut out = Vec::new();
                match st.drag {
                    Some(anchor) => {
                        let now = selection_rect(st, anchor, p, wparam);
                        // repaint everything the old and the new selection can have drawn
                        match (st.shown, now) {
                            (Some(a), Some(b)) => {
                                out.push(select::dirty_rect(a, w));
                                out.push(select::dirty_rect(b, w));
                            }
                            (Some(a), None) => out.push(select::dirty_rect(a, w)),
                            (None, Some(b)) => out.push(select::dirty_rect(b, w)),
                            (None, None) => {}
                        }
                        st.shown = now;
                        out.push(select::arms_rect(old));
                        out.push(select::arms_rect(p));
                    }
                    None if wparam & MK_CONTROL != 0 || st.shown.is_some() => {
                        let next = if wparam & MK_CONTROL != 0 { window_at(st, p) } else { None };
                        if next != st.shown || next.is_none() {
                            st.shown = next;
                            out.push(Rect { x: 0, y: 0, w, h });
                        } else if old != p {
                            out.push(select::arms_rect(old));
                            out.push(select::arms_rect(p));
                        }
                    }
                    None => {
                        // Before the drag the crosshair follows the cursor: put back the dimmed picture
                        // where the old one was and draw the new one straight on the window, a few
                        // thousand pixels instead of a repaint of the whole screen. Going through
                        // WM_PAINT made the lines trail behind a fast mouse.
                        if old != p {
                            let hdc = GetDC(hwnd);
                            if hdc.is_null() {
                                out.push(select::Rect { x: 0, y: 0, w, h });
                            } else {
                                for r in select::crosshair_dirty(old, w, h) {
                                    BitBlt(hdc, r.x, r.y, r.w, r.h, st.dim.dc, r.x, r.y, SRCCOPY);
                                }
                                if st.prefs.on(Flag::Hints) { draw_label(hdc, st, &oxelis_i18n::t("ov.select_hint"), None); }
                                draw_crosshair(hdc, st);
                                ReleaseDC(hwnd, hdc);
                            }
                        }
                    }
                }
                out
            });
            for r in dirty {
                let rc = to_rect(r);
                InvalidateRect(hwnd, &rc, 0);
            }
            0
        }
        WM_LBUTTONUP if selecting() => {
            let action = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return Action::None };
                let Some(anchor) = st.drag.take() else { return Action::None };
                let selection = selection_rect(st, anchor, lparam_xy(lparam), wparam);
                st.window_click = None;
                match selection {
                    Some(r) if r.w >= MIN_SELECTION && r.h >= MIN_SELECTION => {
                        if st.ocr.enabled {
                            // the selection stays editable: handles and a toolbar; recognition starts
                            // with its button
                            let items = st.extensions.toolbar(st.prefs.arrange(toolbar::items()));
                            st.slide = if st.calm { 0 } else { 6 };
                            st.editing = Some(Editing {
                                rect: r,
                                drag: None,
                                hover_handle: None,
                                hover_item: None,
                                hidden: false,
                                pressed: None,
                                items,
                            });
                            st.phase = Phase::Editing;
                            st.shown = None;
                            Action::Repaint
                        } else {
                            let total = st.width as usize * 4 * st.height as usize;
                            let all = std::slice::from_raw_parts(st.orig.bits, total);
                            let bgra = select::crop(all, st.width as usize * 4, r);
                            st.outcome = Some(Outcome::Selected { rect: r, bgra, text: None });
                            Action::Close
                        }
                    }
                    _ => {
                        st.shown = None; // a plain click: keep the overlay open
                        Action::Repaint
                    }
                }
            });
            ReleaseCapture();
            match action {
                Action::Close => {
                    DestroyWindow(hwnd);
                }
                Action::Repaint => {
                    InvalidateRect(hwnd, null(), 0);
                }
                Action::None => {}
            }
            0
        }
        WM_LBUTTONDOWN if editing() => {
            let p = lparam_xy(lparam);
            let captured = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                let (w, h) = (st.width, st.height);
                // the button that hides the shortcut list
                let previous = st.double_target.take();
                if st.help && inside(help_card(st).1, p) {
                    st.help = false;
                    return false;
                }
                // an open popup takes the click first; the mouse stays with it while dragging
                if st.popup.is_some() {
                    popup_press(st, p);
                    return st.grab.is_some();
                }
                let second = options_geometry(st);
                let Some(ed) = st.editing.as_mut() else { return false };
                if let Some((origin, items, rects, _, _)) = second {
                    if let Some(k) = toolbar::hit(&rects, origin, p) {
                        let id = items[k].id;
                        ed.pressed = None;
                        apply_option(st, id);
                        if matches!(id, "line:add" | "line:s" | "bend") && st.selected.is_some() {
                            st.editing_item = true;
                        }
                        commit_style(st);
                        return false;
                    }
                }
                let Some(ed) = st.editing.as_mut() else { return false };
                let selection = ed.rect;
                let (origin, rects, _, _) = bar_geometry(ed, w, h);
                if let Some(k) = toolbar::hit(&rects, origin, p) {
                    ed.pressed = Some(k);
                } else if double && previous.is_some() && inside(ed.rect, p) {
                    let (i, count) = previous.unwrap();
                    if st.doc.items().len() == count + 1 && matches!(st.tool, Some("number" | "local")) {
                        st.doc.discard_click();
                    }
                    st.polygon.clear();
                    commit_typing(st);
                    select_item(st, i);
                    if st.tool == Some("text") { retype_selected(st); }
                    return false;
                } else if !st.polygon.is_empty() {
                    if inside(ed.rect, p) {
                        polygon_click(st, p, wparam & MK_SHIFT != 0);
                    }
                    return false;
                } else if let Some(handle) = handles::hit(selection, p) {
                    ed.drag = Some((handle, p, ed.rect));
                } else if grip_press(st, p) {
                    return true;
                } else if inside(selection, p) || (st.tool == Some("pick") && inside(Rect { x: 0, y: 0, w, h }, p)) {
                    let at = (p.0 as f32, p.1 as f32);
                    if item_press(st, p) {
                        return true;
                    }
                    deselect(st);
                    match st.tool {
                        Some("text") => {
                            // a click puts the text where it is clicked; what was typed before is kept
                            commit_typing(st);
                            // the click is where the caret stands: the left edge of the text at the click,
                            // the middle of the first line at the click's height (the mask has a 2 px margin)
                            let line_h = (textmask::render("Ag", st.opts.text_px as i32, false).h - 4) as f32;
                            st.typing = Some(Typing { at: (at.0 - 2.0, at.1 - 2.0 - line_h / 2.0), text: String::new(), high: None });
                            st.caret_on = true;
                            return false;
                        }
                        Some("number") => {
                            add_number(st, at);
                            return false;
                        }
                        Some("pick") => {
                            let color = {
                                let all = unsafe { std::slice::from_raw_parts(st.orig.bits, st.width as usize * 4 * st.height as usize) };
                                pick::sample(all, st.width, st.height, p.0, p.1, st.pick.sample)
                            };
                            let text = pick::format(color, st.pick.format);
                            st.pick.copied = Some(text.clone());
                            unsafe { clip::copy_text(hwnd, &text) };
                            return false;
                        }
                        Some(_) => {
                            commit_typing(st);
                            if st.tool == Some("shape") && st.opts.shape == ShapeTool::Polygon {
                                polygon_click(st, p, wparam & MK_SHIFT != 0);
                                return false;
                            }
                            st.draft = Some(Draft { anchor: at, points: vec![at], straight_from: None });
                            update_draft(st, p, wparam & MK_SHIFT != 0);
                        }
                        None => return false,
                    }
                } else {
                    return reset_to_selecting(st, p);
                }
                true
            });
            if captured {
                SetCapture(hwnd);
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MOUSEMOVE if editing() => {
            let p = lparam_xy(lparam);
            let dirty = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return Vec::new() };
                let (w, h) = (st.width, st.height);
                let shift = wparam & MK_SHIFT != 0;
                // dragging inside a popup
                if st.grab.is_some() {
                    popup_drag(st, p);
                    return vec![Rect { x: 0, y: 0, w, h }];
                }
                if st.item_drag.is_some() {
                    item_drag_to(st, p);
                    return vec![Rect { x: 0, y: 0, w, h }];
                }
                if st.draft.is_some() {
                    update_draft(st, p, shift);
                    return st.editing.iter().map(|e| e.rect).collect();
                }
                st.shift = shift;
                // the colour picker's loupe follows the mouse
                let old_cursor = std::mem::replace(&mut st.cursor, p);
                // wipe the panel where it was and draw it where it is now (no trail)
                let loupe_area = (st.tool == Some("pick")).then(|| loupe_frame(st, old_cursor).0.inflate(8).union(&loupe_frame(st, p).0.inflate(8)));
                let second = options_geometry(st);
                let Some(ed) = st.editing.as_mut() else { return Vec::new() };
                let before = edit_area(ed, w, h).union(&second.as_ref().map_or(ed.rect, |(o, _, _, bw, bh)| Rect { x: o.0 - 4, y: o.1 - 60, w: bw + 8, h: bh + 120 }));
                let mut tail: Vec<Rect> = if let Some((handle, from, start)) = ed.drag {
                    ed.rect = adjust_rect(start, handle, from, p, wparam, &st.targets, (w, h));
                    vec![before.union(&edit_area(ed, w, h))]
                } else if ed.pressed.is_some() {
                    Vec::new()
                } else {
                    let (origin, rects, _, _) = bar_geometry(ed, w, h);
                    let mut item = toolbar::hit(&rects, origin, p);
                    // the second row has its own hover (ids are offset by 1000)
                    if item.is_none() {
                        if let Some((o, _, r2, _, _)) = &second {
                            item = toolbar::hit(r2, *o, p).map(|k| 1000 + k);
                        }
                    }
                    let handle = if item.is_none() { handles::hit(ed.rect, p) } else { None };
                    if item != ed.hover_item || handle != ed.hover_handle {
                        ed.hover_item = item;
                        ed.hover_handle = handle;
                        vec![before]
                    } else {
                        Vec::new()
                    }
                };
                tail.extend(loupe_area);
                if !st.polygon.is_empty() {
                    tail.push(ed.rect);
                }
                tail
            });
            for r in dirty {
                let rc = to_rect(r);
                InvalidateRect(hwnd, &rc, 0);
            }
            0
        }
        WM_LBUTTONUP if editing() => {
            let p = lparam_xy(lparam);
            let action = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                let (w, h) = (st.width, st.height);
                if st.grab.take().is_some() {
                    commit_style(st);
                    return None;
                }
                if let Some(d) = st.item_drag.take() {
                    st.doc.commit_edit(d.index, d.before);
                    return None;
                }
                // a stroke is finished: it becomes an annotation
                if st.draft.is_some() {
                    update_draft(st, p, wparam & MK_SHIFT != 0);
                    commit_draft(st);
                    return None;
                }
                let ed = st.editing.as_mut()?;
                if let Some((handle, from, start)) = ed.drag.take() {
                    ed.rect = adjust_rect(start, handle, from, p, wparam, &st.targets, (w, h));
                    return None;
                }
                let pressed = ed.pressed.take()?;
                let (origin, rects, _, _) = bar_geometry(ed, w, h);
                let id = ed.items[pressed].id;
                let on = toolbar::hit(&rects, origin, p) == Some(pressed);
                let st = &*st;
                (on && item_enabled(st, id)).then_some(id)
            });
            ReleaseCapture();
            if let Some(id) = action {
                run_action(hwnd, id);
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONDOWN if result_phase() => {
            // a click outside the selection and its panels: choose another region
            let p = lparam_xy(lparam);
            let close_help = STATE.with(|s| {
                let mut b = s.borrow_mut();
                match b.as_mut() {
                    Some(st) if st.help && inside(help_card(st).1, p) => {
                        st.help = false;
                        true
                    }
                    _ => false,
                }
            });
            if close_help {
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            if result_panel::begin_text_action(hwnd, p) {
                return 0;
            }
            let restarted = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                let on_something = st.chosen.as_ref().is_some_and(|c| inside(c.rect, p)) || st.panel_rects.borrow().iter().any(|r| inside(*r, p));
                if on_something {
                    return false;
                }
                reset_to_selecting(st, p)
            });
            if restarted {
                SetCapture(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_TIMER if wparam == TIMER_CARET => {
            // blink: flip, and repaint only the caret's own rectangle
            let area = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                st.caret_on = !st.caret_on;
                caret_rect(st).map(|c| c.inflate(4))
            });
            if let Some(r) = area {
                let rc = to_rect(r);
                InvalidateRect(hwnd, &rc, 0);
            }
            0
        }
        WM_TIMER if wparam == TIMER_SLIDE => {
            let area = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                st.slide = (st.slide - 1).max(0);
                st.flash = (st.flash - 1).max(0);
                let ed = st.editing.as_ref()?;
                let (o, _, bw, bh) = bar_geometry(ed, st.width, st.height);
                let mut r = Rect { x: o.0, y: o.1, w: bw, h: bh };
                if let Some((o2, _, _, w2, h2)) = options_geometry(st) {
                    let r2 = Rect { x: o2.0, y: o2.1, w: w2, h: h2 };
                    let (x0, y0) = (r.x.min(r2.x), r.y.min(r2.y));
                    r = Rect { x: x0, y: y0, w: r.right().max(r2.right()) - x0, h: r.bottom().max(r2.bottom()) - y0 };
                }
                Some(Rect { x: r.x.min(ed.rect.x - 8), y: r.y.min(ed.rect.y - 8), w: 0, h: 0 }).map(|o| {
                    let (x1, y1) = (r.right().max(ed.rect.right() + 8), r.bottom().max(ed.rect.bottom() + 8));
                    Rect { x: o.x, y: o.y, w: x1 - o.x, h: y1 - o.y }.inflate(60)
                })
            });
            if let Some(r) = area {
                let rc = to_rect(r);
                InvalidateRect(hwnd, &rc, 0);
            }
            0
        }
        WM_TIMER if wparam == TIMER_SCAN => {
            let area = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let st = b.as_mut()?;
                st.scan = st.scan.wrapping_add(1);
                st.chosen.as_ref().map(|c| c.rect)
            });
            if let Some(r) = area {
                let rc = to_rect(r);
                InvalidateRect(hwnd, &rc, 0);
            }
            0
        }
        WM_CHAR => {
            // text typed with the text tool (an input method delivers its result here too)
            let c = wparam as u16;
            let changed = STATE.with(|s| {
                let mut b = s.borrow_mut();
                if let Some(st) = b.as_mut() {
                    if let Some(pop) = st.popup.as_mut().filter(|p| p.is_size()) {
                        match c {
                            13 => finish_size(st),
                            8 => { pop.digits.get_or_insert_with(String::new).pop(); }
                            48..=57 => {
                                let digits = pop.digits.get_or_insert_with(String::new);
                                if digits.len() < 3 { digits.push(c as u8 as char); }
                            }
                            _ => return false,
                        }
                        return true;
                    }
                    st.caret_on = true; // solid while typing
                }
                let Some(t) = b.as_mut().and_then(|st| st.typing.as_mut()) else { return false };
                match c {
                    8 => {
                        t.text.pop();
                    }
                    13 => t.text.push('\n'),
                    0..=31 => return false,
                    0xD800..=0xDBFF => {
                        t.high = Some(c);
                        return false;
                    }
                    _ => {
                        let ch = match t.high.take() {
                            Some(h) if (0xDC00..=0xDFFF).contains(&c) => char::decode_utf16([h, c]).next().and_then(|r| r.ok()),
                            _ => char::from_u32(c as u32),
                        };
                        if let Some(ch) = ch {
                            t.text.push(ch);
                        }
                    }
                }
                true
            });
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_IME_STARTCOMPOSITION => {
            // the input method's window opens where the text is typed
            let at = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.typing.as_ref().map(|t| (t.at, st.opts.text_px, t.text.clone()))));
            if let Some((at, px, text)) = at {
                let lines = text.split('\n').count() as f32;
                let last = text.rsplit('\n').next().unwrap_or("");
                let w = textmask::render(last, px as i32, false).w as f32;
                let himc = ImmGetContext(hwnd);
                if !himc.is_null() {
                    let form = COMPOSITIONFORM {
                        dwStyle: CFS_POINT,
                        ptCurrentPos: POINT { x: (at.0 + w) as i32, y: (at.1 + (lines - 1.0) * px * 1.3) as i32 },
                        rcArea: RECT { left: 0, top: 0, right: 0, bottom: 0 },
                    };
                    ImmSetCompositionWindow(himc, &form);
                    ImmReleaseContext(hwnd, himc);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_OCR_DONE => {
            // SAFETY: lparam is the pointer `post_result` leaked with Box::into_raw, delivered once.
            let (result, marks, ms) = *Box::from_raw(lparam as *mut OcrPayload);
            STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                if st.chosen.is_none() {
                    return; // the region was dropped while this was running
                }
                println!("ocr finished in {ms} ms");
                st.text = Some((result, ms));
                st.marks = marks;
                st.phase = Phase::Result;
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_TEXT_ACTION_DONE => {
            result_panel::finish_text_action(hwnd);
            0
        }
        WM_MOUSEWHEEL if editing() => {
            // the wheel over the picture is the width of the pen (docs/design.md 31.4)
            let notches = (((wparam >> 16) & 0xFFFF) as u16 as i16 as i32) / 120;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if st.tool.is_some() {
                        if let Some(pop) = st.popup.as_mut() { pop.digits = None; }
                        let (_, _, cur) = size_spec(st);
                        let step = if matches!(st.tool, Some("shape") | Some("line") | Some("pen")) { 1.0 } else { 2.0 };
                        set_size(st, cur + notches as f32 * step);
                        st.notice = None;
                    }
                }
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            // high word of wparam: wheel delta in multiples of 120; 3 lines per notch
            let notches = (((wparam >> 16) & 0xFFFF) as u16 as i16 as i32) / 120;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if st.phase == Phase::Result {
                        let total = match (&st.text_panel_override, &st.text) {
                            (Some((_, lines)), _) => lines.len(),
                            (_, Some((Ok(lines), _))) => lines.len(),
                            _ => 0,
                        };
                        let max_start = total.saturating_sub(st.visible.get().max(1)) as i32;
                        st.scroll = (st.scroll as i32 - notches * 3).clamp(0, max_start) as usize;
                    }
                }
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_RBUTTONUP => {
            cancel(hwnd);
            0
        }
        WM_KEYDOWN | WM_KEYUP if wparam as u16 == VK_SHIFT && editing() => {
            let down = msg == WM_KEYDOWN;
            let drawing = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                st.shift = down;
                if st.draft.is_some() {
                    update_draft(st, st.cursor, down);
                }
                st.draft.is_some() || !st.polygon.is_empty()
            });
            if drawing {
                InvalidateRect(hwnd, null(), 0);
            } else if down && lparam & (1 << 30) == 0 {
                on_key(hwnd, VK_SHIFT, false);
            }
            0
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
            on_key(hwnd, wparam as u16, ctrl);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn on_key(hwnd: HWND, key: u16, ctrl: bool) {
    unsafe {
        // TranslateMessage delivers digits, Backspace and Enter to WM_CHAR.
        if STATE.with(|s| {
            let mut state = s.borrow_mut();
            let Some(st) = state.as_mut() else { return false };
            if !st.popup.as_ref().is_some_and(Popup::is_size) { return false; }
            if key == VK_ESCAPE {
                st.popup = None;
                InvalidateRect(hwnd, null(), 0);
            }
            true
        }) { return; }
        // while text is being typed every key but these belongs to the text (it arrives as WM_CHAR)
        let typing = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.typing.is_some()));
        if typing {
            let leave = key == VK_ESCAPE;
            let done = key == VK_RETURN && ctrl;
            if leave || done {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        if done {
                            commit_typing(st);
                        } else {
                            cancel_typing(st);
                        }
                    }
                });
                InvalidateRect(hwnd, null(), 0);
            }
            return;
        }
        // the colour picker: Shift changes the format, the arrow keys move by one pixel
        let picking = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.tool == Some("pick") && st.phase == Phase::Editing));
        // 1 to 6: copy the colour under the cursor in that format
        if picking && (0x31..=0x36).contains(&key) {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.pick.format = pick::Format::ALL[(key - 0x31) as usize];
                    let all = std::slice::from_raw_parts(st.orig.bits, st.width as usize * 4 * st.height as usize);
                    let color = pick::sample(all, st.width, st.height, st.cursor.0, st.cursor.1, st.pick.sample);
                    let text = pick::format(color, st.pick.format);
                    st.pick.copied = Some(text.clone());
                    clip::copy_text(hwnd, &text);
                }
            });
            InvalidateRect(hwnd, null(), 0);
            return;
        }
        if picking && (key == VK_SHIFT || matches!(key, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN)) {
            if key == VK_SHIFT {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.pick.format = st.pick.format.next();
                    }
                });
            } else {
                let (dx, dy) = match key {
                    VK_LEFT => (-1, 0),
                    VK_RIGHT => (1, 0),
                    VK_UP => (0, -1),
                    _ => (0, 1),
                };
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(pt.x + dx, pt.y + dy);
            }
            InvalidateRect(hwnd, null(), 0);
            return;
        }
        if key == VK_ESCAPE {
            // Esc closes the shortcut list first, then leaves the colour picker, and only then the overlay
            let handled = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                if st.help {
                    st.help = false;
                    return true;
                }
                if !st.polygon.is_empty() {
                    st.polygon.clear();
                    return true;
                }
                if st.selected.is_some() {
                    deselect(st);
                    return true;
                }
                if st.tool == Some("pick") && st.phase == Phase::Editing {
                    memory::switch(st, None);
                    st.pick.copied = None;
                    if let Some(ed) = st.editing.as_mut() {
                        ed.hidden = false;
                    }
                    st.slide = if st.calm { 0 } else { 6 };
                    st.hint = None;
                    return true;
                }
                false
            });
            if handled {
                InvalidateRect(hwnd, null(), 0);
            } else {
                cancel(hwnd);
            }
        } else if key == 0x2E && editing() {
            // Delete: the selected annotation goes (Ctrl+Z brings it back)
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if let Some(i) = st.selected.take() {
                        commit_style(st);
                        st.doc.remove(i);
                    }
                }
            });
            InvalidateRect(hwnd, null(), 0);
        } else if key == 0x71 && editing() {
            // F2: the selected text is typed again
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    retype_selected(st);
                }
            });
            InvalidateRect(hwnd, null(), 0);
        } else if key == 0x70 || (key == 0xBF && GetKeyState(VK_SHIFT as i32) < 0) {
            // F1 or ?: the list of shortcut keys
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.help = !st.help;
                }
            });
            InvalidateRect(hwnd, null(), 0);
        } else if (key == VK_TAB || key == b'H' as u16) && !ctrl && editing() {
            // one key hides the toolbars (to see and work on the whole picture) and brings them back
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    let now = st.editing.as_ref().is_some_and(|e| !e.hidden);
                    if let Some(ed) = st.editing.as_mut() {
                        ed.hidden = now;
                    }
                    st.slide = if st.calm || now { 0 } else { 6 };
                    st.popup = None;
                    st.hint = now.then(|| oxelis_i18n::t("ov.bar_hidden"));
                }
            });
            InvalidateRect(hwnd, null(), 0);
        } else if key == b'R' as u16 && !ctrl && editing() {
            run_action(hwnd, "ocr");
        } else if key == VK_RETURN && editing() {
            let polygon = STATE.with(|s| {
                let mut b = s.borrow_mut();
                let Some(st) = b.as_mut().filter(|st| !st.polygon.is_empty()) else { return false };
                if st.polygon.len() >= 3 {
                    finish_polygon(st);
                }
                true
            });
            if polygon {
                InvalidateRect(hwnd, null(), 0);
            } else {
                run_action(hwnd, "copy");
            }
        } else if key == b'C' as u16 && ctrl && editing() && GetKeyState(VK_SHIFT as i32) >= 0 {
            // Ctrl+C is "copy" everywhere: here it copies the picture, as Enter does
            run_action(hwnd, "copy");
        } else if ctrl && (key == b'Z' as u16 || key == b'Y' as u16) && editing() {
            run_action(hwnd, if key == b'Z' as u16 { "undo" } else { "redo" });
            InvalidateRect(hwnd, null(), 0);
        } else if key == b'R' as u16 && ctrl && editing() {
            run_action(hwnd, "rotate");
        } else if key == b'S' as u16 && ctrl && editing() {
            run_action(hwnd, "save");
        } else if key == b'I' as u16 && !ctrl {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.icons = !st.icons;
                    st.notice = Some(if st.icons { "ov.notice.icons_on" } else { "ov.notice.icons_off" });
                }
            });
            InvalidateRect(hwnd, null(), 0);
        } else if key == b'G' as u16 && !ctrl {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.grid = !st.grid;
                    st.notice = Some(if st.grid { "ov.notice.grid_on" } else { "ov.notice.grid_off" });
                }
            });
            InvalidateRect(hwnd, null(), 0);
        } else if key == b'C' as u16 && ctrl {
            copy_result(hwnd);
        } else if key == VK_RETURN && copy_result(hwnd) {
            cancel(hwnd);
        }
    }
}

/// Closes the overlay; returns the selection (with any recognized text) if there is one.
unsafe fn cancel(hwnd: HWND) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            if st.outcome.is_none() {
                st.outcome = Some(outcome_now(st));
            }
        }
    });
    DestroyWindow(hwnd);
}

/// Copies the recognized text to the clipboard. `true` if there was text and it was copied.
unsafe fn copy_result(hwnd: HWND) -> bool {
    let text = STATE.with(|s| {
        let b = s.borrow();
        let st = b.as_ref()?;
        if let Some((_, lines)) = &st.text_panel_override {
            return (!lines.is_empty()).then(|| lines.join("\r\n"));
        }
        match &st.text {
            Some((Ok(lines), _)) if !lines.is_empty() => {
                Some(lines.iter().map(|l| crate::ocr::show_icons(l, st.icons)).collect::<Vec<_>>().join("\r\n"))
            }
            _ => None,
        }
    });
    let Some(text) = text else { return false };
    let ok = copy_text(hwnd, &text);
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.text_action_notice.clear();
            st.notice = Some(if ok { "ov.notice.copied" } else { "ov.notice.copy_failed" });
        }
    });
    InvalidateRect(hwnd, null(), 0);
    ok
}

unsafe fn copy_text(hwnd: HWND, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    if OpenClipboard(hwnd) == 0 {
        return false;
    }
    EmptyClipboard();
    let mem = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
    let mut ok = false;
    if !mem.is_null() {
        let dst = GlobalLock(mem) as *mut u16;
        if !dst.is_null() {
            copy_nonoverlapping(units.as_ptr(), dst, units.len());
            GlobalUnlock(mem);
            ok = !SetClipboardData(CF_UNICODETEXT, mem).is_null(); // the clipboard owns `mem` on success
        }
        if !ok {
            GlobalFree(mem);
        }
    }
    CloseClipboard();
    ok
}

/// Delivers a recognition result to the overlay's message loop (callable from any thread).
fn post_result(hwnd: isize, lines: Result<Vec<String>, String>, marks: Vec<Vec<crate::ocr::Mark>>, ms: u128) {
    let raw = Box::into_raw(Box::new((lines, marks, ms)));
    // SAFETY: plain message post; if the window is already gone, take the allocation back.
    unsafe {
        if PostMessageW(hwnd as HWND, WM_OCR_DONE, 0, raw as LPARAM) == 0 {
            drop(Box::from_raw(raw));
        }
    }
}

/// Windows OCR off the UI thread (the overlay must stay responsive).
fn spawn_ocr(hwnd: isize, bgra: Vec<u8>, w: i32, h: i32, lang: Option<String>, provider: Option<(String, String)>) {
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        if let Some(provider) = &provider {
            match super::text_actions::recognize(provider, &bgra, w as usize, h as usize, lang.as_deref()) {
                Ok(lines) => {
                    post_result(hwnd, Ok(lines), Vec::new(), started.elapsed().as_millis());
                    return;
                }
                Err(error) => eprintln!("OCR provider {}: {error}", provider.0),
            }
        }
        let (lines, marks) = match super::ocr_win::recognize_for(&bgra, w as usize, h as usize, lang.as_deref()) {
            Ok(words) => {
                let (lines, marks) = crate::ocr::layout_marked(&words, crate::ocr::LayoutMode::Words);
                (Ok(lines), marks)
            }
            Err(e) => (Err(e), Vec::new()),
        };
        post_result(hwnd, lines, marks, started.elapsed().as_millis());
    });
}

/// The second row: where it is, its items, their rectangles, its size.
type OptionsRow = ((i32, i32), Vec<toolbar::Item>, Vec<Rect>, i32, i32);

/// The second row (options of the active tool), under the first bar or above it.
fn options_geometry(st: &State) -> Option<OptionsRow> {
    let ed = st.editing.as_ref()?;
    if ed.hidden {
        return None;
    }
    let tool = st.tool?;
    let sub = match tool {
        "local" => st.opts.local,
        "line" if st.selected.is_some() => "selected",
        _ => "",
    };
    let items = toolbar::options(tool, sub);
    let (rects, w, h) = toolbar::layout(&items);
    let (origin, _, bw, bh) = bar_geometry(ed, st.width, st.height);
    let bar = Rect { x: origin.0, y: origin.1, w: bw, h: bh };
    let y = toolbar::options_y(bar, bar.y > ed.rect.y, h, st.height);
    let x = origin.0.min(st.width - w).max(0);
    Some(((x, y), items, rects, w, h))
}

/// Is the button usable now? (Undo and redo depend on what was drawn.)
fn item_enabled(st: &State, id: &str) -> bool {
    match id {
        "undo" => !st.polygon.is_empty() || st.doc.can_undo(),
        "redo" => st.polygon.is_empty() && st.doc.can_redo(),
        "clear" => !st.polygon.is_empty() || !st.doc.items().is_empty(),
        // an item the table does not list is usable
        other => toolbar::items().iter().find(|i| i.id == other).is_none_or(|i| i.enabled),
    }
}

/// The range and the current value of the "size" cell of the active tool: the width of a line, the
/// height of text, the radius of a disc, an eraser, a lens, the block of a mosaic, a marker.
fn size_spec(st: &State) -> (f32, f32, f32) {
    match (st.tool, st.opts.local) {
        (Some("text"), _) => (10.0, 96.0, st.opts.text_px),
        (Some("number"), _) => (8.0, 40.0, st.opts.number_r),
        (Some("eraser"), _) => (4.0, 80.0, st.opts.erase_r),
        (Some("local"), "mosaic") => (4.0, 40.0, st.opts.block),
        (Some("local"), "lens") => (30.0, 160.0, st.opts.lens_r),
        (Some("local"), "marker") => (6.0, 50.0, st.opts.marker_w),
        _ => (1.0, 40.0, st.opts.width),
    }
}

fn set_size(st: &mut State, v: f32) {
    let (min, max, _) = size_spec(st);
    let v = v.round().clamp(min, max);
    match (st.tool, st.opts.local) {
        (Some("text"), _) => st.opts.text_px = v,
        (Some("number"), _) => st.opts.number_r = v,
        (Some("eraser"), _) => st.opts.erase_r = v,
        (Some("local"), "mosaic") => st.opts.block = v,
        (Some("local"), "lens") => st.opts.lens_r = v,
        (Some("local"), "marker") => st.opts.marker_w = v,
        _ => st.opts.width = v,
    }
}

/// What a click on a second-row cell does.
fn apply_option(st: &mut State, id: &str) {
    match id {
        "shape:rect" | "shape:ellipse" | "shape:triangle" | "shape:star" | "shape:polygon" | "shape:free" => {
            let shape = match id {
                "shape:ellipse" => ShapeTool::Regular(ShapeKind::Ellipse),
                "shape:triangle" => ShapeTool::Regular(ShapeKind::Triangle),
                "shape:star" => ShapeTool::Regular(ShapeKind::Star),
                "shape:polygon" => ShapeTool::Polygon,
                "shape:free" => ShapeTool::Freehand,
                _ => ShapeTool::Regular(ShapeKind::Rect),
            };
            if shape != st.opts.shape {
                finish_polygon(st);
                if !matches!((st.opts.shape, shape), (ShapeTool::Regular(_), ShapeTool::Regular(_))) {
                    deselect(st);
                }
                st.opts.shape = shape;
                restyle(st, Change::Shape);
            }
        }
        "style:outline" | "style:dashed" | "style:fill" => {
            st.opts.shape_style = match id {
                "style:fill" => Style::Filled,
                "style:dashed" => Style::Dashed,
                _ => Style::Solid,
            };
            restyle(st, Change::Style);
        }
        "number:disc" | "number:ring" | "number:square" | "number:frame" => {
            st.opts.number_style = match id {
                "number:ring" => NumberStyle::Ring,
                "number:square" => NumberStyle::Square,
                "number:frame" => NumberStyle::Frame,
                _ => NumberStyle::Disc,
            };
            restyle(st, Change::Style);
        }
        "line:s" => {
            st.opts.s_curve = !s_active(st);
            st.opts.bend_pct = 0.0;
            restyle(st, Change::SCurve);
        }
        "line:add" => restyle(st, Change::AddPoint),
        "line:remove" => restyle(st, Change::RemovePoint),
        "line:plain" | "line:arrow" | "line:double" => {
            st.opts.heads = match id {
                "line:arrow" => 1,
                "line:double" => 2,
                _ => 0,
            };
            restyle(st, Change::Heads);
        }
        "dash" | "dash:dashed" => {
            st.opts.line_style = if id == "dash" { Style::Solid } else { Style::Dashed };
            restyle(st, Change::Style);
        }
        "border" => {
            st.opts.text_border = !st.opts.text_border;
            restyle(st, Change::Border);
        }
        "local:mosaic" | "local:lens" | "local:focus" | "local:marker" => {
            st.opts.local = match id {
                "local:lens" => "lens",
                "local:focus" => "focus",
                "local:marker" => "marker",
                _ => "mosaic",
            };
            // the marker is yellow unless the user chose a colour of his own
            if st.opts.local == "marker" && st.opts.color == toolbar::PALETTE[0] {
                st.opts.color = toolbar::PALETTE[2];
                st.opts.hsv = picker::rgb_to_hsv(st.opts.color);
            }
            st.popup = None;
        }
        "pick:format" => st.pick.format = st.pick.format.next(),
        "pick:sample" => st.pick.sample = st.pick.sample.next(),
        "color" | "width" | "size" | "bend" => {
            if let Some((origin, items, rects, _, _)) = options_geometry(st) {
                if let Some(k) = items.iter().position(|i| i.id == id) {
                    let anchor = Rect { x: origin.0 + rects[k].x, y: origin.1 + rects[k].y, w: rects[k].w, h: rects[k].h };
                    let kind = match id {
                        "color" => PopupKind::Color(picker::color_layout(anchor, toolbar::PALETTE.len(), st.width, st.height)),
                        _ => PopupKind::Slider { which: if id == "bend" { "bend" } else { "size" }, layout: picker::slider_layout(anchor, st.width, st.height) },
                    };
                    st.popup = Some(Popup { kind, digits: None });
                }
            }
        }
        _ => {}
    }
}

fn finish_size(st: &mut State) {
    if let Some(v) = st.popup.take().and_then(|p| p.digits).and_then(|s| s.parse::<f32>().ok()) {
        set_size(st, v);
        restyle(st, Change::Size);
        commit_style(st);
    }
}

/// A click while a popup is open. Returns true when the popup took the click (a click anywhere
/// else closes it and goes no further).
fn popup_press(st: &mut State, p: (i32, i32)) -> bool {
    let Some(pop) = &mut st.popup else { return false };
    let inside_popup = inside(pop.frame(), p);
    if !inside_popup && pop.is_size() {
        finish_size(st);
        return true;
    }
    let mut grab = None;
    let mut close = !inside_popup;
    let mut preset: Option<u32> = None;
    match &pop.kind {
        PopupKind::Color(l) => {
            if let Some(i) = l.presets.iter().position(|c| inside(*c, p)) {
                preset = Some(toolbar::PALETTE[i]);
                close = true;
            } else if inside(l.sv, p) {
                grab = Some(Grab::Square);
            } else if inside(l.hue.inflate(3), p) {
                grab = Some(Grab::Hue);
            }
        }
        PopupKind::Slider { layout, which } => {
            if inside(layout.track.inflate(6), p) {
                pop.digits = None;
                grab = Some(Grab::Slider);
            } else if *which == "size" && inside(layout.input(), p) {
                pop.digits = Some(String::new());
            }
        }
    }
    if let Some(rgb) = preset {
        st.opts.color = rgb;
        st.opts.hsv = picker::rgb_to_hsv(rgb);
        restyle(st, Change::Color);
        commit_style(st);
    }
    if close {
        st.popup = None;
        st.grab = None;
        return true;
    }
    st.grab = grab;
    if grab.is_some() {
        popup_drag(st, p);
    }
    true
}

/// The mouse moves while it holds a part of a popup.
fn popup_drag(st: &mut State, p: (i32, i32)) {
    let (Some(pop), Some(grab)) = (&st.popup, st.grab) else { return };
    match (&pop.kind, grab) {
        (PopupKind::Color(l), Grab::Square) => {
            let (s, v) = picker::sv_at(l.sv, p);
            st.opts.hsv = (st.opts.hsv.0, s, v);
            st.opts.color = picker::hsv_to_rgb(st.opts.hsv);
            restyle(st, Change::Color);
        }
        (PopupKind::Color(l), Grab::Hue) => {
            st.opts.hsv.0 = picker::hue_at(l.hue, p);
            st.opts.color = picker::hsv_to_rgb(st.opts.hsv);
            restyle(st, Change::Color);
        }
        (PopupKind::Slider { which: "bend", layout }, Grab::Slider) => {
            let pct = picker::slider_value(layout.track, p, -100.0, 100.0).round();
            st.opts.bend_pct = if pct.abs() <= 2.0 { 0.0 } else { pct };
            restyle(st, Change::Bend);
        }
        (PopupKind::Slider { layout, .. }, Grab::Slider) => {
            let (min, max, _) = size_spec(st);
            let v = picker::slider_value(layout.track, p, min, max);
            set_size(st, v);
            restyle(st, Change::Size);
        }
        _ => {}
    }
}

/// What an option changed, to be applied to the selected annotation.
#[derive(Clone, Copy)]
enum Change {
    SCurve,
    AddPoint,
    RemovePoint,
    Bend,
    Color,
    Style,
    Size,
    Shape,
    Heads,
    Border,
}

/// Selects annotation `i`: its handles show, and the options row takes its settings.
fn select_item(st: &mut State, i: usize) {
    commit_style(st);
    let Some(a) = st.doc.items().get(i).cloned() else { return };
    let tool = match &a.kind {
        Kind::Shape(..) | Kind::Freeform(_) | Kind::Polygon(_) => "shape",
        Kind::Line { .. } => "line",
        Kind::Pen(_) => "pen",
        Kind::Marker(_) | Kind::Mosaic { .. } | Kind::Focus { .. } | Kind::Magnifier { .. } => "local",
        Kind::Text { .. } => "text",
        Kind::Number { .. } => "number",
        Kind::Erase(_) => return,
    };
    memory::switch(st, Some(tool));
    let o = &mut st.opts;
    match &a.kind {
        Kind::Shape(kind, _, _, corner) => {
            if *kind == ShapeKind::Rect { o.corner = *corner; }
            o.shape = ShapeTool::Regular(*kind);
            o.width = a.width;
            o.shape_style = a.style;
        }
        Kind::Freeform(_) | Kind::Polygon(_) => {
            o.shape = if matches!(a.kind, Kind::Polygon(_)) { ShapeTool::Polygon } else { ShapeTool::Freehand };
            o.width = a.width;
            o.shape_style = a.style;
        }
        Kind::Line { heads, .. } => {
            o.heads = *heads;
            o.width = a.width;
            o.line_style = a.style;
        }
        Kind::Pen(_) => {
            o.width = a.width;
            o.line_style = a.style;
        }
        Kind::Marker(_) => {
            o.local = "marker";
            o.marker_w = a.width;
        }
        Kind::Mosaic { block, .. } => {
            o.local = "mosaic";
            o.block = *block as f32;
        }
        Kind::Focus { .. } => {
            o.local = "focus";
        }
        Kind::Magnifier { radius, .. } => {
            o.local = "lens";
            o.lens_r = *radius;
        }
        Kind::Text { border, .. } => {
            o.text_border = *border;
        }
        Kind::Number { radius, style, .. } => {
            o.number_r = *radius;
            o.number_style = *style;
        }
        Kind::Erase(_) => return,
    };
    if !matches!(a.kind, Kind::Mosaic { .. } | Kind::Focus { .. } | Kind::Magnifier { .. }) {
        o.color = a.color;
        let hsv = picker::rgb_to_hsv(a.color);
        // a grey has no hue: the hue the colour square had stays
        o.hsv = if hsv.1 > 0.0 { hsv } else { (o.hsv.0, hsv.1, hsv.2) };
    }
    st.popup = None;
    st.selected = Some(i);
    st.editing_item = true;
}

fn deselect(st: &mut State) {
    commit_style(st);
    st.selected = None;
    st.editing_item = false;
    st.item_drag = None;
}

/// Applies what an option just changed to the selected annotation (live; `commit_style` makes it one step).
fn restyle(st: &mut State, change: Change) {
    let Some(i) = st.selected else { return };
    let Some(cur) = st.doc.items().get(i).cloned() else { return };
    let before = cur.clone();
    let mut a = cur;
    let o = st.opts;
    match change {
        Change::SCurve | Change::AddPoint | Change::RemovePoint | Change::Bend => {
            if let Kind::Line { a, b, bend, knots, .. } = &mut a.kind {
                match change {
                    Change::SCurve => {
                        *bend = (0.0, 0.0);
                        *knots = if o.s_curve { s_points(*a, *b) } else { Vec::new() };
                    }
                    Change::AddPoint => annot::add_knot(*a, *b, *bend, knots),
                    Change::RemovePoint => { knots.pop(); }
                    _ => {
                        let next = line_bend(*a, *b, o.bend_pct);
                        let segments = (knots.len()+1) as f32;
                        for (i, p) in knots.iter_mut().enumerate() {
                            let t = (i+1) as f32 / segments;
                            let weight = 4.0*t*(1.0-t);
                            p.0 += weight*(next.0-bend.0);
                            p.1 += weight*(next.1-bend.1);
                        }
                        *bend = next;
                    }
                }
            }
        }
        Change::Color if !matches!(a.kind, Kind::Mosaic { .. } | Kind::Focus { .. } | Kind::Magnifier { .. }) => a.color = o.color,
        Change::Style => match &mut a.kind {
            Kind::Shape(..) | Kind::Polygon(_) | Kind::Freeform(_) => a.style = o.shape_style,
            Kind::Line { .. } | Kind::Pen(_) => a.style = o.line_style,
            Kind::Number { style, .. } => *style = o.number_style,
            _ => {}
        },
        Change::Size => match &mut a.kind {
            Kind::Shape(..) | Kind::Polygon(_) | Kind::Line { .. } | Kind::Freeform(_) | Kind::Pen(_) => a.width = o.width,
            Kind::Marker(_) => a.width = o.marker_w,
            Kind::Mosaic { block, .. } => *block = o.block as i32,
            Kind::Magnifier { radius, .. } => *radius = o.lens_r,
            Kind::Number { radius, mask, n, .. } => {
                *radius = o.number_r;
                *mask = textmask::render(&n.to_string(), (o.number_r * 1.15) as i32, true);
            }
            Kind::Text { text, mask, .. } => {
                *mask = textmask::render(text, o.text_px as i32, false);
                a.width = text_border_width(st);
            }
            _ => {}
        },
        Change::Shape => {
            if let (Kind::Shape(kind, ..), ShapeTool::Regular(next)) = (&mut a.kind, o.shape) {
                *kind = next;
            }
        }
        Change::Heads => {
            if let Kind::Line { heads, .. } = &mut a.kind {
                *heads = o.heads;
            }
        }
        Change::Border => {
            if let Kind::Text { border, .. } = &mut a.kind {
                *border = o.text_border;
            }
        }
        _ => {}
    }
    if a != before {
        if st.style_before.is_none() {
            st.style_before = Some((i, before));
        }
        st.doc.set_live(i, a);
    }
}

/// The options stopped changing the selected annotation: that was one step to undo.
fn commit_style(st: &mut State) {
    if let Some((i, before)) = st.style_before.take() {
        st.doc.commit_edit(i, before);
    }
}

/// Keep a tiny rectangle's external dot in the selection whenever possible.
/// Its logical anchor stays unchanged so pointer deltas still map to the same radius.
fn grip_position(st: &State, a: &Annotation, grip: annot::Grip, pos: Pt) -> Pt {
    if grip != annot::Grip::Radius { return pos; }
    let (l, t, r, b) = annot::bbox(a);
    if (r - l).min(b - t) >= annot::EXTERNAL_RADIUS_BELOW { return pos; }
    let Some(ed) = &st.editing else { return pos };
    let above_tight = pos.1 < ed.rect.y as f32 + 8.0;
    let below_fits = b + 26.0 <= ed.rect.bottom() as f32;
    let y = if pos.1 < 8.0 || (above_tight && below_fits) { b + 18.0 } else { pos.1 };
    let left = l.clamp(8.0, (st.width as f32 - 28.0).max(8.0));
    (left + (pos.0 - l), y)
}

fn grip_press(st: &mut State, p: (i32, i32)) -> bool {
    let at = (p.0 as f32, p.1 as f32);
    if let Some(i) = st.selected.filter(|_| st.editing_item) {
        if let Some(a) = st.doc.items().get(i) {
            for (grip, pos) in annot::grips(a) {
                let hit = grip_position(st, a, grip, pos);
                if (at.0 - hit.0).abs() <= 7.0 && (at.1 - hit.1).abs() <= 7.0 {
                    st.item_drag = Some(ItemDrag { index: i, grip: Some(grip), from: at, anchor: pos, before: a.clone() });
                    return true;
                }
            }
        }
    }
    false
}

fn item_press(st: &mut State, p: (i32, i32)) -> bool {
    let Some(rect) = st.editing.as_ref().map(|e| e.rect) else { return false };
    let at = (p.0 as f32, p.1 as f32);
    if !inside(rect, p) || matches!(st.tool, Some("eraser") | Some("pick")) {
        return false;
    }
    let Some(i) = st.doc.items().iter().rposition(|a| annot::hit(a, at, 6.0)) else { return false };
    st.double_target = Some((i, st.doc.items().len()));
    if st.tool.is_some() && !(st.editing_item && st.selected == Some(i)) {
        return false;
    }
    commit_typing(st);
    select_item(st, i);
    let before = st.doc.items()[i].clone();
    st.item_drag = Some(ItemDrag { index: i, grip: None, from: at, anchor: at, before });
    true
}

/// The mouse moves while it holds a selected annotation.
fn item_drag_to(st: &mut State, p: (i32, i32)) {
    let Some(d) = &st.item_drag else { return };
    let (dx, dy) = (p.0 as f32 - d.from.0, p.1 as f32 - d.from.1);
    let new = match d.grip {
        None => {
            let mut a = d.before.clone();
            annot::translate(&mut a, dx, dy);
            a
        }
        Some(g) => annot::drag_grip(&d.before, g, (d.anchor.0 + dx, d.anchor.1 + dy)),
    };
    let i = d.index;
    if d.grip == Some(annot::Grip::Radius) {
        if let Kind::Shape(_, _, _, corner) = &new.kind { st.opts.corner = *corner; }
    }
    st.doc.set_live(i, new);
    if d.grip == Some(annot::Grip::Bend) { st.opts.bend_pct = bend_value(st); }
}

/// Typed text is edited again: the annotation goes back into the text box, and its text is typed anew.
fn retype_selected(st: &mut State) {
    let Some(i) = st.selected else { return };
    let Some(a) = st.doc.items().get(i).cloned() else { return };
    let Kind::Text { at, text, .. } = &a.kind else { return };
    st.typing = Some(Typing { at: *at, text: text.clone(), high: None });
    // the old text is not drawn under the new
    let mut hidden = a.clone();
    if let Kind::Text { text, mask, .. } = &mut hidden.kind {
        text.clear();
        *mask = textmask::render("", st.opts.text_px as i32, false);
    }
    st.doc.set_live(i, hidden);
    st.selected = None;
    st.retyping = Some((i, a.clone()));
    st.caret_on = true;
}

fn s_active(st: &State) -> bool {
    match st.selected.and_then(|i| st.doc.items().get(i)).map(|item| &item.kind) {
        Some(Kind::Line { a, b, knots, .. }) => knots.len() == 2 && *knots == s_points(*a, *b),
        _ => st.opts.s_curve,
    }
}

fn s_points(a: Pt, b: Pt) -> Vec<Pt> {
    let offset = line_bend(a, b, 18.0);
    [1.0, -1.0].into_iter().map(|sign| {
        let t = 0.5 - sign / 6.0;
        (a.0 + t*(b.0-a.0) + sign*offset.0, a.1 + t*(b.1-a.1) + sign*offset.1)
    }).collect()
}

fn line_bend(a: Pt, b: Pt, pct: f32) -> Pt {
    ((b.1 - a.1) * pct / 100.0, (a.0 - b.0) * pct / 100.0)
}

fn bend_value(st: &State) -> f32 {
    if let Some(Kind::Line { a, b, bend, .. }) = st.selected.and_then(|i| st.doc.items().get(i)).map(|item| &item.kind) {
        let (x, y) = line_bend(*a, *b, 100.0);
        return (100.0 * (bend.0 * x + bend.1 * y) / (x*x + y*y).max(1.0)).round();
    }
    st.opts.bend_pct
}

/// Dragging, pressing/releasing Shift and releasing the mouse use the same endpoint.
fn update_draft(st: &mut State, p: (i32, i32), shift: bool) {
    let Some(rect) = st.editing.as_ref().map(|ed| ed.rect) else { return };
    let Some(mut start) = st.draft.as_ref().map(|d| d.anchor) else { return };
    st.cursor = p;
    st.shift = shift;
    let q = (p.0.clamp(rect.x, rect.right() - 1) as f32, p.1.clamp(rect.y, rect.bottom() - 1) as f32);
    let freehand = matches!(st.tool, Some("pen" | "eraser"))
        || (st.tool == Some("shape") && st.opts.shape == ShapeTool::Freehand)
        || (st.tool == Some("local") && st.opts.local == "marker");
    let (end, guides) = if freehand {
        (q, Vec::new())
    } else if shift && st.tool == Some("line") {
        (snap::line(start, q, rect), Vec::new())
    } else if shift && st.tool == Some("shape") && matches!(st.opts.shape, ShapeTool::Regular(ShapeKind::Rect | ShapeKind::Ellipse)) {
        (snap::square(start, q, rect), Vec::new())
    } else if !st.prefs.on(Flag::Align) {
        (q, Vec::new())
    } else {
        let (xs, ys) = snap_targets(st);
        start = snap::snap(start, &xs, &ys, 6.0).0;
        if st.tool == Some("local") && st.opts.local == "lens" {
            (q, Vec::new())
        } else {
            snap::snap(q, &xs, &ys, 6.0)
        }
    };
    if st.guides.is_empty() && !guides.is_empty() && !st.calm {
        st.flash = 5;
    }
    st.guides = guides;
    if let Some(draft) = st.draft.as_mut() {
        let pts = &mut draft.points;
        if !freehand {
            pts.truncate(1);
            pts[0] = start;
        } else if st.tool == Some("shape") {
            // Only the current edge follows the pointer. Keep earlier freehand segments.
            if shift {
                let keep = *draft.straight_from.get_or_insert(pts.len());
                pts.truncate(keep);
            } else {
                draft.straight_from = None;
            }
        }
        if pts.last() != Some(&end) {
            pts.push(end);
        }
    }
}

/// A click near the first vertex closes the polygon, even when Shift is held.
fn polygon_target(vertices: &[Pt], p: Pt, rect: Rect, shift: bool) -> Pt {
    if vertices.len() >= 3 && (vertices[0].0 - p.0).hypot(vertices[0].1 - p.1) <= 7.0 {
        return vertices[0];
    }
    match vertices.last() {
        Some(&prev) if shift => snap::line(prev, p, rect),
        _ => p,
    }
}

fn polygon_click(st: &mut State, p: (i32, i32), shift: bool) {
    let Some(ed) = &st.editing else { return };
    st.cursor = p;
    st.shift = shift;
    let q = polygon_target(&st.polygon, (p.0 as f32, p.1 as f32), ed.rect, shift);
    if st.polygon.first() == Some(&q) {
        if st.polygon.len() >= 3 {
            finish_polygon(st);
        }
    } else if st.polygon.last() != Some(&q) {
        st.polygon.push(q);
    }
}

fn finish_polygon(st: &mut State) {
    let vertices = std::mem::take(&mut st.polygon);
    if vertices.len() >= 3 {
        st.doc.add(Annotation { kind: Kind::Polygon(vertices), color: st.opts.color, width: st.opts.width, style: st.opts.shape_style });
        select_last(st);
    }
}

/// The stroke being drawn (or just finished) as an annotation.
fn draft_annotation(st: &State) -> Option<Annotation> {
    let o = &st.opts;
    if !st.polygon.is_empty() {
        let ed = st.editing.as_ref()?;
        let mut pts = st.polygon.clone();
        if inside(ed.rect, st.cursor) && ed.hover_item.is_none() && st.popup.is_none() {
            let q = polygon_target(&pts, (st.cursor.0 as f32, st.cursor.1 as f32), ed.rect, st.shift);
            if pts.last() != Some(&q) && pts.first() != Some(&q) {
                pts.push(q);
            }
        }
        let kind = if pts.len() >= 3 { Kind::Polygon(pts) } else { Kind::Pen(pts) };
        return Some(Annotation { kind, color: o.color, width: o.width, style: o.shape_style });
    }
    let pts = &st.draft.as_ref()?.points;
    let (first, last) = (*pts.first()?, *pts.last()?);
    let style = if st.tool == Some("shape") { o.shape_style } else { o.line_style };
    let plain = |kind: Kind| Annotation { kind, color: o.color, width: o.width, style };
    // Keep all samples so releasing Shift restores the original pen stroke.
    let stroke = || if st.shift { vec![first, last] } else { pts.clone() };
    Some(match st.tool? {
        "shape" => match o.shape {
            ShapeTool::Regular(kind) => plain(Kind::Shape(kind, first, last, if kind == ShapeKind::Rect { o.corner } else { 0. })),
            ShapeTool::Freehand => plain(Kind::Freeform(pts.clone())),
            ShapeTool::Polygon => return None,
        },
        "line" => {
            let bend = line_bend(first, last, if st.shift { 0.0 } else { o.bend_pct });
            let mut knots = if o.s_curve && !st.shift { s_points(first, last) } else { Vec::new() };
            for p in &mut knots {
                p.0 += bend.0 * 8.0 / 9.0;
                p.1 += bend.1 * 8.0 / 9.0;
            }
            plain(Kind::Line { a: first, b: last, heads: o.heads, knots, bend })
        }
        "pen" => plain(Kind::Pen(stroke())),
        "eraser" => Annotation { kind: Kind::Erase(pts.clone()), color: 0, width: o.erase_r * 2.0, style: Style::Solid },
        "local" => match o.local {
            "mosaic" => plain(Kind::Mosaic { a: first, b: last, block: o.block as i32 }),
            "focus" => plain(Kind::Focus { a: first, b: last }),
            "lens" => {
                let drag = ((last.0 - first.0).powi(2) + (last.1 - first.1).powi(2)).sqrt();
                plain(Kind::Magnifier { at: first, radius: if drag < 8.0 { o.lens_r } else { drag.max(20.0) }, zoom: 2.5 })
            }
            _ => Annotation { kind: Kind::Marker(stroke()), color: o.color, width: o.marker_w, style: Style::Solid },
        },
        _ => return None,
    })
}

/// The mouse went up: a stroke that is more than a click is kept (a lens and a click are one).
fn commit_draft(st: &mut State) {
    let long_enough = st.draft.as_ref().is_some_and(|draft| {
        let pts = &draft.points;
        let a = pts[0];
        let moved = |b: &Pt| (a.0 - b.0).abs() + (a.1 - b.1).abs() >= 3.0;
        // A freehand loop may finish exactly where it began.
        if st.shift && (st.tool == Some("pen") || (st.tool == Some("local") && st.opts.local == "marker")) {
            pts.last().is_some_and(moved)
        } else {
            pts.iter().any(moved)
        }
    }) || (st.tool == Some("local") && st.opts.local == "lens")
        || st.tool == Some("eraser"); // a click with the eraser is a dot
    if long_enough {
        if let Some(a) = draft_annotation(st) {
            st.doc.add(a);
            select_last(st);
        }
    }
    st.draft = None;
    st.guides.clear();
}

/// The text being typed, as an annotation. The caret is drawn separately (`caret_rect`), as a bar of
/// its own that blinks, not as a character.
fn typing_annotation(st: &State) -> Option<Annotation> {
    let t = st.typing.as_ref()?;
    let mask = textmask::render(&t.text, st.opts.text_px as i32, false);
    Some(Annotation { kind: Kind::Text { at: t.at, text: t.text.clone(), mask, border: st.opts.text_border }, color: st.opts.color, width: text_border_width(st), style: Style::Solid })
}

/// How thick the border of typed text is: a thin line that grows with the letters.
fn text_border_width(st: &State) -> f32 {
    (st.opts.text_px / 14.0).max(1.5)
}

/// The caret: a bar after the last typed character, as tall as the line, on the click's height.
fn caret_rect(st: &State) -> Option<Rect> {
    let t = st.typing.as_ref()?;
    let px = st.opts.text_px as i32;
    let (end_x, line_h, lines) = textmask::caret_metrics(&t.text, px);
    let top = t.at.1 + 2.0 + (lines as f32 - 1.0) * line_h as f32;
    let bar = (px / 12).max(2);
    let x = (t.at.0 + 2.0).round() as i32 + end_x;
    let y0 = (top + line_h as f32 * 0.08).round() as i32;
    let y1 = (top + line_h as f32 * 0.92).round() as i32;
    Some(Rect { x, y: y0, w: bar, h: (y1 - y0).max(8) })
}

/// Makes the text typed so far a part of the picture.
fn commit_typing(st: &mut State) {
    if let Some(t) = st.typing.take() {
        let mask = textmask::render(&t.text, st.opts.text_px as i32, false);
        let new = Annotation { kind: Kind::Text { at: t.at, text: t.text.clone(), mask, border: st.opts.text_border }, color: st.opts.color, width: text_border_width(st), style: Style::Solid };
        if let Some((i, before)) = st.retyping.take() {
            // typed again: one step that changes the text, or removes it when nothing is left
            if t.text.trim().is_empty() {
                st.doc.set_live(i, before);
                st.doc.remove(i);
            } else {
                st.doc.set_live(i, new);
                st.doc.commit_edit(i, before);
                st.selected = Some(i);
            }
        } else if !t.text.trim().is_empty() {
            st.doc.add(new);
            select_last(st);
        }
    }
}

/// Typing is given up: text typed again is as it was.
fn cancel_typing(st: &mut State) {
    st.typing = None;
    if let Some((i, before)) = st.retyping.take() {
        st.doc.set_live(i, before);
        st.selected = Some(i);
    }
}

/// Later marks can still be restyled, but leave dragging free for overlapping drawings.
fn select_last(st: &mut State) {
    st.editing_item = false;
    let n = st.doc.items().len();
    if n > 0 && !matches!(st.doc.items()[n - 1].kind, Kind::Pen(_) | Kind::Marker(_) | Kind::Erase(_)) {
        st.selected = Some(n - 1);
        st.editing_item = std::mem::take(&mut st.first_edit_pending);
    }
}

/// A numbered disc at `p`: the next number.
fn add_number(st: &mut State, p: (f32, f32)) {
    let n = st.doc.numbers() + 1;
    let r = st.opts.number_r;
    let mask = textmask::render(&n.to_string(), (r * 1.15) as i32, true);
    st.doc.add(Annotation { kind: Kind::Number { at: p, n, radius: r, mask, style: st.opts.number_style }, color: st.opts.color, width: 1.0, style: Style::Solid });
    select_last(st);
}

/// Where a dragged corner may snap to: the edges and middles of the selection and of what is drawn.
fn snap_targets(st: &State) -> (Vec<f32>, Vec<f32>) {
    let mut boxes: Vec<(f32, f32, f32, f32)> = st.doc.items().iter().filter(|a| !matches!(a.kind, Kind::Erase(_))).map(annot::bbox).collect();
    if let Some(ed) = &st.editing {
        boxes.push((ed.rect.x as f32, ed.rect.y as f32, ed.rect.right() as f32, ed.rect.bottom() as f32));
    }
    snap::targets(&boxes)
}

/// The pixels of `r`: the frozen picture with the annotations (and the stroke being drawn) on it.
fn compose(st: &State, r: Rect) -> Vec<u8> {
    // SAFETY: `orig.bits` points to the `width * height * 4` bytes of the frame, alive as long as the state
    let all = unsafe { std::slice::from_raw_parts(st.orig.bits, st.width as usize * 4 * st.height as usize) };
    let mut buf = select::crop(all, st.width as usize * 4, r);
    let mut surface = Surface { data: &mut buf, w: r.w, h: r.h };
    let extra: Vec<Annotation> = draft_annotation(st).into_iter().chain(typing_annotation(st)).collect();
    annot::render(&mut surface, st.doc.items(), &extra, (r.x, r.y));
    buf
}

/// Shows the selection: straight from the frozen picture, or composed with the annotations.
unsafe fn draw_content(dc: HDC, st: &State, r: Rect) {
    if st.doc.items().is_empty() && st.draft.is_none() && st.polygon.is_empty() && st.typing.is_none() {
        BitBlt(dc, r.x, r.y, r.w, r.h, st.orig.dc, r.x, r.y, SRCCOPY);
        return;
    }
    let buf = compose(st, r);
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: r.w,
        biHeight: -r.h, // top-down
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    SetDIBitsToDevice(dc, r.x, r.y, r.w as u32, r.h as u32, 0, 0, 0, r.h as u32, buf.as_ptr() as *const _, &bmi, DIB_RGB_COLORS);
}

/// Toolbar position and button rectangles (relative to the bar) for the selection being edited.
fn bar_geometry(ed: &Editing, width: i32, height: i32) -> ((i32, i32), Vec<Rect>, i32, i32) {
    if ed.hidden {
        // nothing to hit and nothing to draw: no buttons, a bar of no size far off the screen
        return ((-100_000, -100_000), Vec::new(), 0, 0);
    }
    let (rects, w, h) = toolbar::layout(&ed.items);
    (toolbar::place(ed.rect, w, h, width, height), rects, w, h)
}

/// Everything painted for the selection being edited: handles, size label, toolbar, tooltip.
fn edit_area(ed: &Editing, width: i32, height: i32) -> Rect {
    if ed.hidden {
        return handles::paint_area(ed.rect).union(&select::dirty_rect(ed.rect, width));
    }
    let (origin, _, w, h) = bar_geometry(ed, width, height);
    // the bar with room for its tooltip above or below it
    let bar = Rect { x: origin.0 - 4, y: origin.1 - 56, w: w + 8, h: h + 8 + 112 };
    handles::paint_area(ed.rect).union(&select::dirty_rect(ed.rect, width)).union(&bar)
}

/// Starts recognition of the selection being edited.
unsafe fn begin_recognition(hwnd: HWND) {
    let hwnd_val = hwnd as isize;
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let Some(st) = b.as_mut() else { return };
        let Some(ed) = st.editing.take() else { return };
        let r = ed.rect;
        let total = st.width as usize * 4 * st.height as usize;
        let all = std::slice::from_raw_parts(st.orig.bits, total);
        let bgra = select::crop(all, st.width as usize * 4, r);
        spawn_ocr(hwnd_val, bgra.clone(), r.w, r.h, st.ocr.lang.clone(), st.extensions.ocr.clone());
        st.chosen = Some(Chosen { rect: r, bgra });
        st.phase = Phase::Recognizing;
        st.shown = None;
    });
    InvalidateRect(hwnd, null(), 0);
}

/// Hands the selection (with its annotations) to a plugin; what the plugin prints is shown in the
/// result panel, like recognized text.
unsafe fn begin_plugin(hwnd: HWND, id: &str) {
    let Some(plugin) = crate::ext::installed().iter().find(|p| format!("ext:{}", p.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()) == id).cloned() else { return };
    let hwnd_val = hwnd as isize;
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let Some(st) = b.as_mut() else { return };
        let Some(ed) = st.editing.take() else { return };
        let r = ed.rect;
        let bgra = compose(st, r);
        let png = crate::png::encode_bgra(r.w as u32, r.h as u32, &bgra);
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let result = crate::ext::run(&plugin, png);
            let marks = result.as_ref().map(|l| vec![Vec::new(); l.len()]).unwrap_or_default();
            post_result(hwnd_val, result, marks, started.elapsed().as_millis());
        });
        st.chosen = Some(Chosen { rect: r, bgra });
        st.phase = Phase::Recognizing;
        st.shown = None;
    });
    InvalidateRect(hwnd, null(), 0);
}

/// The pixels of the selection being edited.
unsafe fn selection_pixels(hwnd: HWND) -> Option<(Rect, Vec<u8>)> {
    let _ = hwnd;
    STATE.with(|s| {
        let b = s.borrow();
        let st = b.as_ref()?;
        let r = st.editing.as_ref()?.rect;
        Some((r, compose(st, r)))
    })
}

/// Pins the selection (with its annotations) on the screen where it was: a small process of its own
/// shows it, so that the picture stays when this overlay is gone.
unsafe fn pin_selection(hwnd: HWND, rotate: bool) {
    let Some((r, bgra)) = selection_pixels(hwnd) else { return };
    let origin = STATE.with(|s| s.borrow().as_ref().map(|st| st.origin).unwrap_or((0, 0)));
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let file = std::env::temp_dir().join(format!("oxelis-pin-{}-{stamp}.raw", std::process::id()));
    if let Err(e) = std::fs::write(&file, super::pin::encode(r.w, r.h, &bgra, rotate)) {
        eprintln!("cannot write the pin file: {e}");
        return;
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("Oxelis.exe"));
    match std::process::Command::new(exe).arg("--pin").arg(&file).arg((origin.0 + r.x).to_string()).arg((origin.1 + r.y).to_string()).spawn() {
        Ok(_) => cancel(hwnd),
        Err(e) => eprintln!("cannot start the pin: {e}"),
    }
}

/// What a toolbar button does.
unsafe fn run_action(hwnd: HWND, id: &str) {
    if (matches!(id, "copy" | "save" | "pin" | "rotate" | "ocr") || id.starts_with("ext:")) {
        // Include pending text and only the clicked vertices of a polygon in the picture.
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                commit_typing(st);
                finish_polygon(st);
            }
        });
    }
    match id {
        "ocr" => begin_recognition(hwnd),
        _ if id.starts_with("ext:") => begin_plugin(hwnd, id),
        "copy" => {
            if let Some((r, bgra)) = selection_pixels(hwnd) {
                if clip::copy_image(hwnd, &bgra, r.w, r.h) {
                    cancel(hwnd);
                } else {
                    eprintln!("copying the image failed");
                }
            }
        }
        "save" => {
            if let Some((r, bgra)) = selection_pixels(hwnd) {
                match save_png(&bgra, r.w, r.h) {
                    Ok(path) => {
                        println!("saved {}", path.display());
                        cancel(hwnd);
                    }
                    Err(e) => eprintln!("saving failed: {e}"),
                }
            }
        }
        "cancel" => cancel(hwnd),
        "shape" | "line" | "pen" | "text" | "number" | "eraser" | "local" | "pick" => STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                let tool: &'static str = match id {
                    "shape" => "shape",
                    "line" => "line",
                    "text" => "text",
                    "number" => "number",
                    "eraser" => "eraser",
                    "local" => "local",
                    "pick" => "pick",
                    _ => "pen",
                };
                commit_typing(st);
                finish_polygon(st);
                deselect(st);
                memory::switch(st, (st.tool != Some(tool)).then_some(tool));
                st.popup = None;
                st.pick.copied = None;
                // picking a colour needs the whole screen: the toolbars step aside (Tab brings them back,
                // Esc leaves the picker)
                let picking = st.tool == Some("pick");
                if let Some(ed) = st.editing.as_mut() {
                    ed.hidden = picking;
                }
                st.hint = picking.then(|| oxelis_i18n::t("ov.pick_mode"));
            }
        }),
        "pin" | "rotate" => pin_selection(hwnd, id == "rotate"),
        "help" => STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.help = !st.help;
            }
        }),
        "undo" | "redo" | "clear" => STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                if !st.polygon.is_empty() {
                    match id {
                        "undo" => { st.polygon.pop(); return; }
                        "redo" => return,
                        _ => st.polygon.clear(),
                    }
                }
                deselect(st); // indices change
                match id {
                    "undo" => st.doc.undo(),
                    "redo" => st.doc.redo(),
                    _ => st.doc.clear(),
                };
            }
        }),
        other => eprintln!("button {other} does nothing"),
    }
}

/// The user's Pictures folder: asked of Windows (so a redirected folder is respected), with
/// `%USERPROFILE%\Pictures` as the fallback.
fn pictures_dir() -> Result<std::path::PathBuf, String> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath};
    // SAFETY: the returned string is owned by the shell until CoTaskMemFree; it is copied first
    let known = unsafe {
        let mut raw: *mut u16 = null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Pictures, 0, null_mut(), &mut raw);
        let path = if hr >= 0 && !raw.is_null() {
            let mut n = 0;
            while *raw.add(n) != 0 {
                n += 1;
            }
            Some(std::path::PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(raw, n))))
        } else {
            None
        };
        if !raw.is_null() {
            CoTaskMemFree(raw as _);
        }
        path
    };
    known.filter(|p| !p.as_os_str().is_empty()).map(Ok).unwrap_or_else(|| {
        std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join("Pictures")).ok_or_else(|| "no Pictures folder".to_string())
    })
}

/// `<Pictures>\Oxelis\Oxelis_YYYYMMDD_HHMMSS.png`, where <Pictures> is the user's Pictures folder as Windows
/// knows it (it follows a OneDrive redirection).
pub(super) fn save_png(bgra: &[u8], w: i32, h: i32) -> Result<std::path::PathBuf, String> {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let dir = pictures_dir()?.join("Oxelis");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // SAFETY: fills a plain struct
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    let path = dir.join(format!("Oxelis_{:04}{:02}{:02}_{:02}{:02}{:02}.png", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond));
    std::fs::write(&path, crate::png::encode_bgra(w as u32, h as u32, bgra)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Handles and size label are drawn by the caller; this draws the eight handles and the move handle.
unsafe fn draw_handles(dc: HDC, st: &State, ed: &Editing) {
    for h in [Handle::N, Handle::S, Handle::W, Handle::E, Handle::NW, Handle::NE, Handle::SW, Handle::SE] {
        let r = to_rect(handles::handle_rect(ed.rect, h));
        FillRect(dc, &r, st.accent);
        FrameRect(dc, &r, st.guide_dark);
    }
    let m = handles::handle_rect(ed.rect, Handle::Move);
    draw_icon(dc, "move", to_rect(m), st.pal.on_active, st.pal.active);
}


/// The frame and the handles of the selected annotation: squares, and a round dot for the corners of a rectangle.
unsafe fn draw_item_handles(dc: HDC, st: &State) {
    for (i, &(x, y)) in st.polygon.iter().enumerate() {
        let (x, y) = (x.round() as i32, y.round() as i32);
        let r = if i == 0 { 5 } else { 3 };
        let handle = RECT { left: x - r, top: y - r, right: x + r + 1, bottom: y + r + 1 };
        FillRect(dc, &handle, if i == 0 { st.white } else { st.accent });
        FrameRect(dc, &handle, if i == 0 { st.accent } else { st.white });
    }
    if !st.editing_item { return; }
    let Some(a) = st.selected.and_then(|i| st.doc.items().get(i)) else { return };
    let (l, t, r, b) = annot::bbox(a);
    let pad = 3;
    let frame = RECT { left: l as i32 - pad, top: t as i32 - pad, right: r as i32 + pad + 1, bottom: b as i32 + pad + 1 };
    if !matches!(a.kind, Kind::Line { .. }) {
        FrameRect(dc, &frame, st.accent);
    }
    for (grip, pos) in annot::grips(a) {
        let (x, y) = grip_position(st, a, grip, pos);
        let (x, y) = (x.round() as i32, y.round() as i32);
        if matches!(grip, annot::Grip::Radius | annot::Grip::Bend | annot::Grip::Knot(_)) {
            let old_pen = SelectObject(dc, CreatePen(PS_SOLID, 1, cr(st.pal.on_active)));
            let fill = if grip == annot::Grip::Bend { st.pal.bg } else { crate::chrome::accent() };
            let old_brush = SelectObject(dc, CreateSolidBrush(cr(fill)));
            Ellipse(dc, x - 6, y - 6, x + 6, y + 6);
            DeleteObject(SelectObject(dc, old_pen));
            DeleteObject(SelectObject(dc, old_brush));
        } else {
            let hr = RECT { left: x - 4, top: y - 4, right: x + 5, bottom: y + 5 };
            FillRect(dc, &hr, st.accent);
            FrameRect(dc, &hr, st.guide_dark);
        }
    }
}

/// Draws the icon `id` centred in `rc`, in `fg` on the button colour `bg` (both 0xRRGGBB); false when
/// there is none.
unsafe fn draw_icon(dc: HDC, id: &str, rc: RECT, fg: u32, bg: u32) -> bool {
    use crate::chrome::ICON_PX as SIZE;
    let Some(px) = crate::icons::render(id, SIZE, fg, bg) else { return false };
    blit(dc, (rc.left + rc.right - SIZE) / 2, (rc.top + rc.bottom - SIZE) / 2, SIZE, SIZE, &px);
    true
}

unsafe fn draw_toolbar_icon(dc: HDC, st: &State, it: &toolbar::Item, mut rc: RECT, fg: u32, bg: u32) {
    let fallback;
    let text = match st.extensions.icon(it.id) {
        Some(crate::extensions::Icon::Glyph(glyph)) => glyph,
        Some(crate::extensions::Icon::Mask(mask)) => {
            let mut pixels = [0u8; 16 * 16 * 4];
            let ink = (fg | 0xff00_0000).to_le_bytes();
            let paper = (bg | 0xff00_0000).to_le_bytes();
            for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
                pixel.copy_from_slice(if mask[i / 8] & (0x80 >> (i % 8)) != 0 { &ink } else { &paper });
            }
            blit(dc, (rc.left + rc.right - 16) / 2, (rc.top + rc.bottom - 16) / 2, 16, 16, &pixels);
            return;
        }
        None => {
            if draw_icon(dc, it.id, rc, fg, bg) { return; }
            fallback = oxelis_i18n::t(it.glyph);
            &fallback
        }
    };
    SetTextColor(dc, cr(fg));
    DrawTextW(dc, wide(text).as_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
}

/// Use the same clipped corners for hover, active buttons and their panels.
unsafe fn button_fill(dc: HDC, rc: &RECT, brush: HBRUSH) {
    let corners = crate::chrome::cut_outline(rc.left, rc.top, rc.right + 1, rc.bottom + 1, crate::chrome::CUT);
    let pts = corners.map(|(x, y)| POINT { x, y });
    let old_pen = SelectObject(dc, GetStockObject(windows_sys::Win32::Graphics::Gdi::NULL_PEN));
    let old_brush = SelectObject(dc, brush);
    Polygon(dc, pts.as_ptr(), pts.len() as i32);
    SelectObject(dc, old_brush);
    SelectObject(dc, old_pen);
}

/// Both rows use the same dividers between variants, styles and actions.
unsafe fn draw_bar_frame(dc: HDC, st: &State, bar: Rect, items: &[toolbar::Item], rects: &[Rect]) {
    chrome_box(dc, st, bar);
    let line = CreateSolidBrush(cr(st.pal.line));
    for (pair, cells) in items.windows(2).zip(rects.windows(2)) {
        if pair[0].group != pair[1].group {
            let x = bar.x + (cells[0].right() + cells[1].x) / 2;
            FillRect(dc, &RECT { left: x, top: bar.y + 10, right: x + 1, bottom: bar.bottom() - 10 }, line);
        }
    }
    DeleteObject(line);
}

/// The toolbar and a tooltip for the button under the mouse.
unsafe fn draw_toolbar(dc: HDC, st: &State, ed: &Editing) {
    if ed.hidden {
        return;
    }
    let (origin, rects, bw, bh) = bar_geometry(ed, st.width, st.height);
    let origin = (origin.0, origin.1 + slide_offset(st, origin.1 > ed.rect.y));
    let bar = Rect { x: origin.0, y: origin.1, w: bw, h: bh };
    draw_bar_frame(dc, st, bar, &ed.items, &rects);
    let old = SelectObject(dc, st.font);
    SetBkMode(dc, TRANSPARENT as i32);
    let hover = CreateSolidBrush(cr(st.pal.hover));
    let active = CreateSolidBrush(cr(st.pal.active));
    for (i, (it, r)) in ed.items.iter().zip(&rects).enumerate() {
        let rc = RECT { left: origin.0 + r.x, top: origin.1 + r.y, right: origin.0 + r.right(), bottom: origin.1 + r.bottom() };
        let enabled = item_enabled(st, it.id);
        let (mut bg, mut fg) = (st.pal.bg, st.pal.text);
        if it.primary || st.tool == Some(it.id) {
            button_fill(dc, &rc, active);
            (bg, fg) = (st.pal.active, st.pal.on_active);
        } else if ed.hover_item == Some(i) && enabled {
            button_fill(dc, &rc, hover);
            bg = st.pal.hover;
        }
        if !enabled {
            fg = st.pal.dim;
        }
        draw_toolbar_icon(dc, st, it, rc, fg, bg);
    }
    DeleteObject(hover);
    DeleteObject(active);
    SelectObject(dc, old);
    draw_options(dc, st, ed);
    if let Some(i) = ed.hover_item.filter(|&i| i < 1000 && st.prefs.on(Flag::Tips)) {
        let tip = if item_enabled(st, ed.items[i].id) { oxelis_i18n::t(ed.items[i].tip) } else { oxelis_i18n::tf("tb.not_ready", &[&oxelis_i18n::t(ed.items[i].tip)]) };
        let (wtext, lw, lh) = measure_label(dc, st, &tip, (select::LABEL_MAX_W, select::LABEL_MAX_H));
        let x = (origin.0 + rects[i].x).min(st.width - lw).max(0);
        // on the side away from the options row, so that no tip hides a button
        let second = options_geometry(st).map(|(o, _, _, w, h)| Rect { x: o.0, y: o.1, w, h });
        let y = toolbar::tip_y(bar, second, lh, st.height);
        paint_label(dc, st, &wtext, x, y, lw, lh);
    }
}

/// Guide lines, the eraser's ring, the colour picker's loupe.
unsafe fn draw_extras(dc: HDC, st: &State, ed: &Editing) {
    // guides: thin lines through the selection while a corner is dragged
    if !st.guides.is_empty() {
        let t = if st.flash > 0 { 3 } else { 1 };
        let r = ed.rect;
        for g in &st.guides {
            match *g {
                snap::Guide::V(x) => FillRect(dc, &RECT { left: x as i32 - t / 2, top: r.y, right: x as i32 - t / 2 + t, bottom: r.bottom() }, st.accent),
                snap::Guide::H(y) => FillRect(dc, &RECT { left: r.x, top: y as i32 - t / 2, right: r.right(), bottom: y as i32 - t / 2 + t }, st.accent),
            };
        }
    }
    // the eraser shows how far it reaches
    if st.tool == Some("eraser") && inside(ed.rect, st.cursor) {
        let r = st.opts.erase_r as i32;
        let pen = CreatePen(PS_SOLID, 1, 0x00FF_FFFF);
        let old_pen = SelectObject(dc, pen);
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        Ellipse(dc, st.cursor.0 - r, st.cursor.1 - r, st.cursor.0 + r, st.cursor.1 + r);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        DeleteObject(pen);
    }
    // the blinking caret of the text being typed
    if st.caret_on {
        if let Some(c) = caret_rect(st) {
            FillRect(dc, &to_rect(c.inflate(1)), st.dark);
            let b = CreateSolidBrush(colorref(st.opts.color));
            FillRect(dc, &to_rect(c), b);
            DeleteObject(b);
        }
    }
}

const LOUPE_CELLS: i32 = 11;
const LOUPE_CELL: i32 = 12;
const LOUPE_ROW: i32 = 22;
const LOUPE_LIST_W: i32 = 262;

/// Where the picker's panel is for a cursor at `cursor`: its frame, and the size of its inside. One
/// function for drawing and for repainting, so that the old panel is wiped exactly where it was.
fn loupe_frame(st: &State, cursor: (i32, i32)) -> (Rect, i32, i32) {
    let side = LOUPE_CELLS * LOUPE_CELL;
    let rows = pick::Format::ALL.len() as i32;
    let (w, h) = (side + 14 + LOUPE_LIST_W + 12, (side + 6 + 30).max(rows * LOUPE_ROW + 12 + 46));
    let mut avoid = Vec::new();
    if let Some(ed) = &st.editing {
        let (o, _, bw, bh) = bar_geometry(ed, st.width, st.height);
        avoid.push(Rect { x: o.0, y: o.1, w: bw, h: bh }.inflate(4));
        if let Some((o2, _, _, w2, h2)) = options_geometry(st) {
            avoid.push(Rect { x: o2.0, y: o2.1, w: w2, h: h2 }.inflate(4));
        }
    }
    let (px, py) = select::place_beside(cursor, w + 6, h + 6, 22, (st.width, st.height), &avoid);
    (Rect { x: px, y: py, w: w + 6, h: h + 6 }, w, h)
}

/// The shortcut keys that apply now, as (keys, what they do).
fn help_lines(st: &State) -> Vec<(String, String)> {
    let mut text = oxelis_i18n::t(if st.phase == Phase::Editing { "ov.help.edit" } else { "ov.help.result" });
    if st.phase == Phase::Editing && st.tool == Some("pick") {
        text = format!("{}\n{text}", oxelis_i18n::t("ov.help.pick"));
    }
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.split_once('\t') {
            Some((k, d)) => (k.trim().to_string(), d.trim().to_string()),
            None => (String::new(), l.trim().to_string()),
        })
        .collect()
}

const HELP_W: i32 = 474;
const HELP_ROW: i32 = 25;
const HELP_KEYS_W: i32 = 174;

/// The shortcut list's card (top right of the screen) and its close button.
fn help_card(st: &State) -> (Rect, Rect) {
    let rows = help_lines(st).len() as i32;
    let (w, h) = (HELP_W, 40 + rows * HELP_ROW + 12);
    // the card never covers what is being worked on when a corner of the screen is free
    let mut avoid = Vec::new();
    if let Some(ed) = &st.editing {
        avoid.push(ed.rect);
        if !ed.hidden {
            let (o, _, bw, bh) = bar_geometry(ed, st.width, st.height);
            avoid.push(Rect { x: o.0, y: o.1, w: bw, h: bh });
            if let Some((o2, _, _, w2, h2)) = options_geometry(st) {
                avoid.push(Rect { x: o2.0, y: o2.1, w: w2, h: h2 });
            }
        }
    } else if let Some(c) = &st.chosen {
        avoid.push(c.rect.inflate(300));
    }
    let (x, y) = select::place_corner(w, h, (st.width, st.height), 16, &avoid);
    let card = Rect { x, y, w, h };
    (card, Rect { x: card.right() - 36, y: card.y + 4, w: 32, h: 28 })
}

unsafe fn help_text(dc: HDC, text: &str, mut rect: RECT, flags: u32, color: u32) {
    SetTextColor(dc, cr(color));
    DrawTextW(dc, wide(text).as_ptr(), -1, &mut rect, flags | DT_VCENTER);
}

unsafe fn draw_help(dc: HDC, st: &State) {
    let (card, close) = help_card(st);
    chrome_box(dc, st, card);
    let old = SelectObject(dc, st.font);
    SetBkMode(dc, TRANSPARENT as i32);
    let one = DT_SINGLELINE | DT_NOPREFIX;
    let head = RECT { left: card.x + 14, top: card.y + 8, right: close.x, bottom: card.y + 34 };
    help_text(dc, &oxelis_i18n::t("ov.help.title"), head, one, st.pal.text);
    // the button that hides the list
    help_text(dc, "✕", to_rect(close), one | DT_CENTER | DT_VCENTER, st.pal.text);
    let lineb = CreateSolidBrush(cr(st.pal.line));
    FillRect(dc, &RECT { left: card.x + 8, top: card.y + 36, right: card.right() - 8, bottom: card.y + 37 }, lineb);
    DeleteObject(lineb);
    let face = CreateSolidBrush(cr(st.pal.hover));
    for (i, (keys, what)) in help_lines(st).iter().enumerate() {
        let y = card.y + 42 + i as i32 * HELP_ROW;
        if keys.is_empty() {
            // a heading: the kind of input the rows below belong to
            let rh = RECT { left: card.x + 14, top: y + 2, right: card.right() - 10, bottom: y + HELP_ROW + 2 };
            help_text(dc, what, rh, one, st.pal.dim);
            continue;
        }
        // the keys as keycaps, one box per key; "+" between the keys of a combination
        let mut kx = card.x + 14;
        for (a, alt) in crate::chrome::key_caps(keys).iter().enumerate() {
            if a > 0 {
                kx += 8;
            }
            for (k, key) in alt.iter().enumerate() {
                if k > 0 {
                    let rp = RECT { left: kx, top: y, right: kx + 12, bottom: y + HELP_ROW };
                    help_text(dc, "+", rp, one | DT_CENTER | DT_VCENTER, st.pal.dim);
                    kx += 12;
                }
                let kw = (text_size(dc, key).0 + 12).max(22);
                let cap = RECT { left: kx, top: y + 1, right: kx + kw, bottom: y + HELP_ROW - 2 };
                FillRect(dc, &cap, face);
                help_text(dc, key, cap, one | DT_CENTER | DT_VCENTER, st.pal.text);
                kx += kw;
            }
        }
        let rd = RECT { left: card.x + 14 + HELP_KEYS_W, top: y, right: card.right() - 10, bottom: y + HELP_ROW };
        help_text(dc, what, rd, one | DT_END_ELLIPSIS, st.pal.text);
    }
    DeleteObject(face);
    SelectObject(dc, old);
}

/// The picker's panel: the pixels around the cursor blown up, the colour under it in every format.
unsafe fn draw_loupe(dc: HDC, st: &State) {
    const CELLS: i32 = LOUPE_CELLS;
    const CELL: i32 = LOUPE_CELL;
    const ROW: i32 = LOUPE_ROW;
    let list_w = LOUPE_LIST_W;
    let (cx, cy) = st.cursor;
    if cx < 0 || cy < 0 || cx >= st.width || cy >= st.height {
        return;
    }
    let all = std::slice::from_raw_parts(st.orig.bits, st.width as usize * 4 * st.height as usize);
    let color = pick::sample(all, st.width, st.height, cx, cy, st.pick.sample);
    let side = CELLS * CELL;
    let rows = pick::Format::ALL.len() as i32;
    let (frame, _, h) = loupe_frame(st, (cx, cy));
    let (x, y) = (frame.x + 3, frame.y + 3);
    chrome_box(dc, st, frame);
    blit(dc, x, y, side, side, &pick::loupe(all, st.width, st.height, cx, cy, CELLS, CELL));
    // under the loupe: the colour itself and where it was taken
    let b = CreateSolidBrush(colorref(color));
    let swatch = RECT { left: x, top: y + side + 6, right: x + side, bottom: y + side + 30 };
    FillRect(dc, &swatch, b);
    FrameRect(dc, &swatch, st.white);
    DeleteObject(b);
    let old = SelectObject(dc, st.font);
    SetBkMode(dc, TRANSPARENT as i32);
    let sample = match st.pick.sample {
        pick::Sample::One => oxelis_i18n::t("ov.pick.sample1"),
        pick::Sample::Avg3 => oxelis_i18n::t("ov.pick.sample3"),
        pick::Sample::Avg5 => oxelis_i18n::t("ov.pick.sample5"),
    };
    SetTextColor(dc, cr(st.pal.dim));
    let mut r2 = RECT { left: x, top: y + side + 32, right: x + side, bottom: y + side + 52 };
    DrawTextW(dc, wide(&format!("({cx}, {cy})")).as_ptr(), -1, &mut r2, DT_SINGLELINE | DT_NOPREFIX);
    // Keep the active format legible on either palette.
    let lx = x + side + 14;
    let active = CreateSolidBrush(cr(st.pal.active));
    for (i, f) in pick::Format::ALL.iter().enumerate() {
        let ry = y + i as i32 * ROW;
        let selected = *f == st.pick.format;
        if selected {
            FillRect(dc, &RECT { left: lx - 4, top: ry, right: lx + list_w, bottom: ry + ROW - 2 }, active);
        }
        SetTextColor(dc, cr(if selected { st.pal.on_active } else { st.pal.dim }));
        let mut rl = RECT { left: lx, top: ry + 1, right: lx + 62, bottom: ry + ROW };
        DrawTextW(dc, wide(&format!("{} {}", i + 1, f.label())).as_ptr(), -1, &mut rl, DT_SINGLELINE | DT_NOPREFIX);
        SetTextColor(dc, cr(if selected { st.pal.on_active } else { st.pal.text }));
        let mut rv = RECT { left: lx + 66, top: ry + 1, right: lx + list_w, bottom: ry + ROW };
        DrawTextW(dc, wide(&pick::format(color, *f)).as_ptr(), -1, &mut rv, DT_SINGLELINE | DT_NOPREFIX);
    }
    DeleteObject(active);
    // feedback after a copy, or the hint
    let line = st.pick.copied.as_ref().map_or_else(|| format!("{sample}   {}", oxelis_i18n::t("ov.pick.hint")), |c| oxelis_i18n::tf("ov.pick.copied", &[&c]));
    SetTextColor(dc, cr(st.pal.dim));
    let mut rh = RECT { left: lx, top: y + rows * ROW + 6, right: lx + list_w, bottom: y + h - 4 };
    DrawTextW(dc, wide(&line).as_ptr(), -1, &mut rh, DT_NOPREFIX | DT_WORDBREAK);
    SelectObject(dc, old);
}

/// The second row: the options of the active tool, and the popup under the colour or width cell.
unsafe fn draw_options(dc: HDC, st: &State, ed: &Editing) {
    let Some((origin, items, rects, bw, bh)) = options_geometry(st) else { return };
    let origin = (origin.0, origin.1 + slide_offset(st, ed.rect.y < origin.1));
    let bar = Rect { x: origin.0, y: origin.1, w: bw, h: bh };
    draw_bar_frame(dc, st, bar, &items, &rects);
    let old = SelectObject(dc, st.font);
    SetBkMode(dc, TRANSPARENT as i32);
    let (hover, active) = (CreateSolidBrush(cr(st.pal.hover)), CreateSolidBrush(cr(st.pal.active)));
    let swatch_frame = CreateSolidBrush(cr(st.pal.dim));
    for (i, (it, r)) in items.iter().zip(&rects).enumerate() {
        let mut rc = RECT { left: origin.0 + r.x, top: origin.1 + r.y, right: origin.0 + r.right(), bottom: origin.1 + r.bottom() };
        let on = match it.id {
            "shape:rect" => st.opts.shape == ShapeTool::Regular(ShapeKind::Rect),
            "shape:ellipse" => st.opts.shape == ShapeTool::Regular(ShapeKind::Ellipse),
            "shape:triangle" => st.opts.shape == ShapeTool::Regular(ShapeKind::Triangle),
            "shape:star" => st.opts.shape == ShapeTool::Regular(ShapeKind::Star),
            "shape:polygon" => st.opts.shape == ShapeTool::Polygon,
            "shape:free" => st.opts.shape == ShapeTool::Freehand,
            "style:outline" => st.opts.shape_style == Style::Solid,
            "style:dashed" => st.opts.shape_style == Style::Dashed,
            "style:fill" => st.opts.shape_style == Style::Filled,
            "number:disc" => st.opts.number_style == NumberStyle::Disc,
            "number:ring" => st.opts.number_style == NumberStyle::Ring,
            "number:square" => st.opts.number_style == NumberStyle::Square,
            "number:frame" => st.opts.number_style == NumberStyle::Frame,
            "line:plain" => st.opts.heads == 0,
            "line:arrow" => st.opts.heads == 1,
            "line:double" => st.opts.heads == 2,
            "bend" => bend_value(st) != 0.0,
            "line:s" => s_active(st),
            "dash" => st.opts.line_style == Style::Solid,
            "dash:dashed" => st.opts.line_style == Style::Dashed,
            "border" => st.opts.text_border,
            "local:mosaic" => st.opts.local == "mosaic",
            "local:lens" => st.opts.local == "lens",
            "local:focus" => st.opts.local == "focus",
            "local:marker" => st.opts.local == "marker",
            _ => false,
        };
        if on {
            button_fill(dc, &rc, active);
        } else if ed.hover_item == Some(1000 + i) {
            button_fill(dc, &rc, hover);
        }
        SetTextColor(dc, cr(if on { st.pal.on_active } else { st.pal.text }));
        match it.id {
            "color" => {
                // the colour itself, in a frame
                let sw = RECT { left: rc.left + 7, top: rc.top + 7, right: rc.right - 7, bottom: rc.bottom - 7 };
                let b = CreateSolidBrush(rgb((st.opts.color >> 16) as u8, (st.opts.color >> 8) as u8, st.opts.color as u8));
                FillRect(dc, &sw, b);
                FrameRect(dc, &sw, swatch_frame);
                DeleteObject(b);
            }
            "pick:format" | "pick:sample" => {
                let text = if it.id == "pick:format" {
                    st.pick.format.label()
                } else {
                    match st.pick.sample {
                        pick::Sample::One => "1px",
                        pick::Sample::Avg3 => "3×3",
                        pick::Sample::Avg5 => "5×5",
                    }
                };
                DrawTextW(dc, wide(text).as_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            }
            "width" | "size" => {
                let previous = SelectObject(dc, st.numbers);
                let size = format!("{} px", size_spec(st).2 as i32);
                DrawTextW(dc, wide(&size).as_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                SelectObject(dc, previous);
            }
            _ => {
                let (fg, bg) = if on { (st.pal.on_active, st.pal.active) } else if ed.hover_item == Some(1000 + i) { (st.pal.text, st.pal.hover) } else { (st.pal.text, st.pal.bg) };
                if !draw_icon(dc, it.id, rc, fg, bg) {
                    DrawTextW(dc, wide(&oxelis_i18n::t(it.glyph)).as_ptr(), -1, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                }
            }
        }
    }
    DeleteObject(hover);
    DeleteObject(active);
    DeleteObject(swatch_frame);
    SelectObject(dc, old);
    if let Some(k) = ed.hover_item.and_then(|i| i.checked_sub(1000)).filter(|&k| k < items.len() && st.prefs.on(Flag::Tips)) {
        let (wtext, lw, lh) = measure_label(dc, st, &oxelis_i18n::t(items[k].tip), (select::LABEL_MAX_W, select::LABEL_MAX_H));
        let x = (origin.0 + rects[k].x).min(st.width - lw).max(0);
        let (main_origin, _, main_w, main_h) = bar_geometry(ed, st.width, st.height);
        let main_bar = Rect { x: main_origin.0, y: main_origin.1, w: main_w, h: main_h };
        let y = toolbar::tip_y(bar, Some(main_bar), lh, st.height);
        paint_label(dc, st, &wtext, x, y, lw, lh);
    }
    if let Some(pop) = &st.popup {
        draw_popup(dc, st, pop);
    }
}

/// Pixels (BGRA, top-down) to the window at (x, y).
unsafe fn blit(dc: HDC, x: i32, y: i32, w: i32, h: i32, bgra: &[u8]) {
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    SetDIBitsToDevice(dc, x, y, w as u32, h as u32, 0, 0, 0, h as u32, bgra.as_ptr() as *const _, &bmi, DIB_RGB_COLORS);
}

fn colorref(c: u32) -> u32 {
    rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// The colour square, hue bar and ready-made colours; or a slider with a live preview.
unsafe fn draw_popup(dc: HDC, st: &State, pop: &Popup) {
    let frame = pop.frame();
    chrome_box(dc, st, frame);
    match &pop.kind {
        PopupKind::Color(l) => {
            let (hue, s, v) = st.opts.hsv;
            blit(dc, l.sv.x, l.sv.y, l.sv.w, l.sv.h, &picker::sv_pixels(hue, l.sv.w, l.sv.h));
            blit(dc, l.hue.x, l.hue.y, l.hue.w, l.hue.h, &picker::hue_pixels(l.hue.w, l.hue.h));
            // where the colour is: a ring in the square (white with a dark edge), a stroke on the bar
            let (mx, my) = picker::sv_marker(l.sv, s, v);
            FrameRect(dc, &RECT { left: mx - 5, top: my - 5, right: mx + 6, bottom: my + 6 }, st.dark);
            FrameRect(dc, &RECT { left: mx - 4, top: my - 4, right: mx + 5, bottom: my + 5 }, st.white);
            let hx = picker::hue_marker(l.hue, hue);
            FillRect(dc, &RECT { left: hx - 2, top: l.hue.y - 2, right: hx + 3, bottom: l.hue.bottom() + 2 }, st.dark);
            FillRect(dc, &RECT { left: hx - 1, top: l.hue.y - 2, right: hx + 2, bottom: l.hue.bottom() + 2 }, st.white);
            for (i, c) in l.presets.iter().enumerate() {
                let col = toolbar::PALETTE[i];
                let b = CreateSolidBrush(colorref(col));
                let r = RECT { left: c.x + 2, top: c.y + 2, right: c.right() - 2, bottom: c.bottom() - 2 };
                FillRect(dc, &r, b);
                FrameRect(dc, &r, if col == st.opts.color { st.white } else { st.dark });
                DeleteObject(b);
            }
        }
        PopupKind::Slider { layout, which } => {
            let t = layout.track;
            let bending = *which == "bend";
            let (min, max, value) = if bending { (-100.0, 100.0, bend_value(st)) } else { size_spec(st) };
            let knob = picker::slider_knob(t, value, min, max);
            let groove = CreateSolidBrush(cr(st.pal.line));
            let mid = t.y + t.h / 2;
            FillRect(dc, &RECT { left: t.x, top: mid - 2, right: t.right(), bottom: mid + 2 }, groove);
            let start = if bending { picker::slider_knob(t, 0.0, min, max) } else { t.x };
            FillRect(dc, &RECT { left: start.min(knob), top: mid - 2, right: start.max(knob), bottom: mid + 2 }, st.accent);
            if bending {
                FillRect(dc, &RECT { left: start - 1, top: mid - 6, right: start + 1, bottom: mid + 6 }, st.accent);
            }
            DeleteObject(groove);
            FillRect(dc, &RECT { left: knob - 4, top: t.y, right: knob + 5, bottom: t.bottom() }, st.dark);
            FillRect(dc, &RECT { left: knob - 3, top: t.y + 1, right: knob + 4, bottom: t.bottom() - 1 }, st.white);
            // the preview: the stroke as it will be drawn
            let pw = layout.preview.w - if bending { 0 } else { layout.input().w + 6 };
            let ph = layout.preview.h;
            let mut buf = vec![0u8; (pw * ph * 4) as usize];
            for px in buf.chunks_exact_mut(4) {
                px.copy_from_slice(&[st.pal.bg as u8, (st.pal.bg >> 8) as u8, (st.pal.bg >> 16) as u8, 255]); // the panel colour, as BGRA
            }
            let mut surface = Surface { data: &mut buf, w: pw, h: ph };
            let a = if bending {
                let dy = value.clamp(-100.0, 100.0) * 0.20;
                let y = (ph as f32 + dy) / 2.0;
                let kind = Kind::Line { a: (12.0, y), b: (pw as f32 - 60.0, y), heads: st.opts.heads, knots: Vec::new(), bend: (0.0, -dy) };
                Annotation { kind, color: st.opts.color, width: st.opts.width.min(4.0), style: st.opts.line_style }
            } else if st.tool == Some("number") {
                let radius = value.min(ph as f32 / 2.0 - 2.0);
                let mask = textmask::render("1", (radius * 1.15) as i32, true);
                let kind = Kind::Number { at: (pw as f32 / 2.0, ph as f32 / 2.0), n: 1, radius, mask, style: st.opts.number_style };
                Annotation { kind, color: st.opts.color, width: 1.0, style: Style::Solid }
            } else if matches!(st.tool, Some("text" | "eraser")) || (st.tool == Some("local") && st.opts.local != "marker") {
                if st.tool == Some("text") {
                    let mask = textmask::render(&oxelis_i18n::t("ov.text_sample"), (st.opts.text_px as i32).min(ph - 6), false);
                    Annotation { kind: Kind::Text { at: (12.0, (ph - mask.h) as f32 / 2.0), text: String::new(), mask, border: false }, color: st.opts.color, width: 1.0, style: Style::Solid }
                } else {
                    let r = (value / 2.0).clamp(2.0, ph as f32 / 2.0 - 2.0);
                    let pts: Vec<(f32, f32)> = (0..40).map(|i| (pw as f32 / 2.0 + r * (std::f32::consts::TAU * i as f32 / 40.0).cos(), ph as f32 / 2.0 + r * (std::f32::consts::TAU * i as f32 / 40.0).sin())).collect();
                    Annotation { kind: Kind::Freeform(pts), color: if st.tool == Some("eraser") { 0xFFFFFF } else { st.opts.color }, width: 2.0, style: Style::Solid }
                }
            } else {
                let w = if st.tool == Some("local") { value / 2.0 } else { value };
                let style = if st.tool == Some("shape") { st.opts.shape_style } else { st.opts.line_style };
                let mut a = Annotation { kind: Kind::Line { a: (14.0, ph as f32 / 2.0), b: (pw as f32 - 14.0, ph as f32 / 2.0), heads: 0, knots: Vec::new(), bend: (0.0, 0.0) }, color: st.opts.color, width: w.min(ph as f32 - 4.0), style };
                if st.tool == Some("local") {
                    a.kind = Kind::Marker(vec![(14.0, ph as f32 / 2.0), (pw as f32 - 14.0, ph as f32 / 2.0)]);
                }
                a
            };
            annot::draw(&mut surface, &a, (0, 0));
            blit(dc, layout.preview.x, layout.preview.y, pw, ph, &buf);
            // the value
            let old = SelectObject(dc, st.numbers);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, cr(st.pal.text));
            let mut lr = to_rect(layout.input());
            let label = if bending {
                lr.right -= 4;
                format!("{}%", value as i32)
            } else {
                FrameRect(dc, &lr, if pop.digits.is_some() { st.accent } else { st.dark });
                match &pop.digits {
                    Some(digits) => format!("{digits}| px"),
                    None => format!("{} px", value as i32),
                }
            };
            let align = if bending { DT_RIGHT } else { DT_CENTER };
            DrawTextW(dc, wide(&label).as_ptr(), -1, &mut lr, align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, old);
        }
    }
}

unsafe fn paint(hwnd: HWND) {
    // the input method follows the text tool: attached while text is typed, away otherwise
    let typing = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.typing.is_some() && !st.popup.as_ref().is_some_and(Popup::is_size)));
    ime_follow(typing);
    caret_timer(hwnd, typing);
    let scanning = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| !st.calm && st.chosen.is_some() && st.phase == Phase::Recognizing));
    scan_timer(hwnd, scanning);
    let sliding = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.slide > 0 || st.flash > 0));
    slide_timer(hwnd, sliding);
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps); // may send WM_ERASEBKGND, so no state borrow is held yet
    let pr = ps.rcPaint;
    let (pw, ph) = (pr.right - pr.left, pr.bottom - pr.top);
    if pw > 0 && ph > 0 {
        STATE.with(|s| {
            let b = s.borrow();
            let Some(st) = b.as_ref() else { return };
            // Draw into an off-screen bitmap of the dirty area, then copy it over in one go.
            let mem = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, pw, ph);
            let old = SelectObject(mem, bmp);
            SetViewportOrgEx(mem, -pr.left, -pr.top, null_mut());

            BitBlt(mem, pr.left, pr.top, pw, ph, st.dim.dc, pr.left, pr.top, SRCCOPY);
            let reveal = |sel: Rect| {
                draw_content(mem, st, sel);
                // Keep the overlay border visible even for a maximized window.
                let border = select::clamp(sel.inflate(1), st.width, st.height).unwrap_or(sel);
                FrameRect(mem, &to_rect(border), st.guide_light);
            };
            match st.phase {
                Phase::Selecting => {
                    match st.shown {
                        Some(sel) => {
                            reveal(sel);
                            draw_label(mem, st, &select::label_text(sel, st.origin), Some(sel));
                        }
                        None if st.drag.is_none() && st.prefs.on(Flag::Hints) => {
                            draw_label(mem, st, &oxelis_i18n::t("ov.select_hint"), None);
                        }
                        None => {}
                    }
                    draw_crosshair(mem, st);
                }
                Phase::Editing => {
                    if let Some(ed) = &st.editing {
                        reveal(ed.rect);
                        draw_label(mem, st, &select::label_text(ed.rect, st.origin), Some(ed.rect));
                        draw_extras(mem, st, ed);
                        draw_handles(mem, st, ed);
                        draw_item_handles(mem, st);
                        draw_toolbar(mem, st, ed);
                        st.panel_rects.borrow_mut().clear();
                        // the picker's panel last: nothing may cover it
                        if st.tool == Some("pick") {
                            draw_loupe(mem, st);
                        }
                    }
                }
                Phase::Recognizing | Phase::Result => {
                    if let Some(c) = &st.chosen {
                        reveal(c.rect);
                        if !st.calm && st.phase == Phase::Recognizing {
                            draw_scan(mem, st, c.rect);
                        }
                        draw_label(mem, st, &select::label_text(c.rect, st.origin), Some(c.rect));
                        let panel = result_panel::draw_panel(mem, st, c.rect);
                        *st.panel_rects.borrow_mut() = vec![panel];
                    }
                }
            }

            if st.help && st.phase != Phase::Selecting {
                draw_help(mem, st);
            }
            if let (Some(text), true) = (&st.hint, st.phase != Phase::Selecting && st.prefs.on(Flag::Hints)) {
                draw_label(mem, st, text, None);
            }
            BitBlt(hdc, pr.left, pr.top, pw, ph, mem, pr.left, pr.top, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bmp);
            DeleteDC(mem);
        });
    }
    EndPaint(hwnd, &ps);
}

/// Draws `text` at (x, y), left aligned, in one call.
unsafe fn draw_run(dc: HDC, text: &str, x: i32, y: i32, line_h: i32) {
    let w = wide(text);
    let mut r = RECT { left: x, top: y, right: x + 100_000, bottom: y + line_h };
    DrawTextW(dc, w.as_ptr(), -1, &mut r, DT_SINGLELINE | DT_NOPREFIX | DT_EXPANDTABS);
}

/// One line of the result panel on a fixed grid of `cell_w`-wide cells. Runs of narrow characters
/// are drawn together (the font is monospaced, so they fall on the grid by themselves); every CJK
/// character is placed on its own, two cells wide, because the fallback font a CJK glyph comes from
/// has no relation to the width of a Latin character and would shift everything after it.
unsafe fn draw_grid_line(dc: HDC, line: &str, (x, y): (i32, i32), (cell_w, line_h): (i32, i32), (latin, cjk): (HFONT, HFONT)) {
    // every piece sits at its own cell column; spaces are not drawn, so indentation cannot collapse
    for run in crate::ocr::grid_runs(line) {
        SelectObject(dc, if run.wide { cjk } else { latin });
        draw_run(dc, &run.text, x + run.col * cell_w, y, line_h);
    }
    SelectObject(dc, latin);
}

unsafe fn text_size(dc: HDC, text: &str) -> (i32, i32) {
    let w = wide(text);
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    DrawTextW(dc, w.as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX | DT_EXPANDTABS);
    (r.right - r.left, r.bottom - r.top)
}

/// The scan line: a bar of the accent colour that sweeps down the selection, with a short fading
/// trail above it, while the text is being recognized.
unsafe fn draw_scan(dc: HDC, st: &State, sel: Rect) {
    let period = sel.h.max(1) + 24;
    let y = sel.y + (st.scan * 7) % period - 12;
    for k in 0..10 {
        let band = Rect { x: sel.x, y: y - 3 * (k + 1), w: sel.w, h: 3 };
        let (top, bottom) = (band.y.max(sel.y), band.bottom().min(sel.bottom()));
        if bottom > top {
            blend_rect(dc, Rect { y: top, h: bottom - top, ..band }, crate::chrome::accent(), (0x58 - k * 7) as u8);
        }
    }
    let (top, bottom) = (y.max(sel.y), (y + 2).min(sel.bottom()));
    if bottom > top {
        blend_rect(dc, Rect { x: sel.x, y: top, w: sel.w, h: bottom - top }, crate::chrome::accent(), 0xE0);
    }
}

/// Measures a (possibly multi-line) label and returns `(text, width, height)` including padding.
unsafe fn measure_label(dc: HDC, st: &State, text: &str, max: (i32, i32)) -> (Vec<u16>, i32, i32) {
    let old_font = SelectObject(dc, st.hint_font);
    let wtext = wide(text);
    // wrapped at the widest the label may be, so that a long line becomes two instead of being cut
    let mut measure = RECT { left: 0, top: 0, right: (max.0 - 16).max(40), bottom: 0 };
    DrawTextW(dc, wtext.as_ptr(), -1, &mut measure, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
    SelectObject(dc, old_font);
    // Never exceed the sizes the repaint areas assume, whatever the font measured: an oversize
    // label would leave a ghost behind when it moves (the text is clipped instead).
    let lw = (measure.right - measure.left + 16).min(max.0);
    let lh = (measure.bottom - measure.top + 6).min(max.1);
    (wtext, lw, lh)
}

unsafe fn paint_label(dc: HDC, st: &State, wtext: &[u16], x: i32, y: i32, lw: i32, lh: i32) {
    let old_font = SelectObject(dc, st.hint_font);
    let pal = crate::chrome::DARK;
    panel_box(dc, pal, Rect { x, y, w: lw, h: lh }, crate::chrome::CUT);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, cr(pal.text));
    let mut r = RECT { left: x + 8, top: y + 3, right: x + lw - 8, bottom: y + lh - 3 };
    DrawTextW(dc, wtext.as_ptr(), -1, &mut r, DT_CENTER | DT_WORDBREAK | DT_NOPREFIX);
    SelectObject(dc, old_font);
}

/// A small dark box with white text: next to the selection, or centered near the top when
/// there is no selection yet. The text may have several lines.
unsafe fn draw_label(dc: HDC, st: &State, text: &str, sel: Option<Rect>) {
    if sel.is_some() && !st.prefs.on(Flag::Dimensions) { return; }
    let (wtext, lw, lh) = measure_label(dc, st, text, (select::LABEL_MAX_W, select::LABEL_MAX_H));
    let (x, y) = match sel {
        Some(sel) => select::label_position(sel, lw, lh, st.width, st.height),
        None => ((st.width - lw) / 2, 48),
    };
    paint_label(dc, st, &wtext, x, y, lw, lh);
}

/// A fine, translucent guide over the dimmed frame. Stronger contrast stays near the pointer.
unsafe fn draw_crosshair(dc: HDC, st: &State) {
    use crate::extensions::GuideMode;
    let (cx, cy) = st.cursor;
    let gap = 4;
    let arm = select::ARM;
    if st.drag.is_none() && st.shown.is_none() && st.extensions.guide_mode == GuideMode::Full {
        if let Some(src) = &st.guide_source {
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 58, AlphaFormat: 0 };
            for (x, y, w, h) in [
                (0, cy, cx - arm, 1),
                (cx + arm + 1, cy, st.width - cx - arm - 1, 1),
                (cx, 0, 1, cy - arm),
                (cx, cy + arm + 1, 1, st.height - cy - arm - 1),
            ] {
                if w > 0 && h > 0 {
                    AlphaBlend(dc, x, y, w, h, src.dc, 0, 0, 1, 1, blend);
                }
            }
        }
    }
    if st.drag.is_none() && st.shown.is_none() && st.prefs.on(Flag::Coordinates) {
        let text = format!("{}, {}", st.origin.0 + cx, st.origin.1 + cy);
        let (wtext, tw, th) = measure_label(dc, st, &text, (select::TAG_MAX_W, select::TAG_MAX_H));
        let (tx, ty) = select::tag_position((cx, cy), tw, th, st.width, st.height);
        paint_label(dc, st, &wtext, tx, ty, tw, th);
    }
    if st.extensions.guide_mode == GuideMode::Hidden { return; }
    // A one-pixel shadow keeps the arms visible against bright pixels during a drag.
    for (offset, brush) in [(1, st.guide_dark), (0, st.guide_light)] {
        for (start, end) in [(-arm, -gap), (gap + 1, arm + 1)] {
            FillRect(dc, &RECT { left: cx + start, top: cy + offset, right: cx + end, bottom: cy + offset + 1 }, brush);
            FillRect(dc, &RECT { left: cx + offset, top: cy + start, right: cx + offset + 1, bottom: cy + end }, brush);
        }
    }
}
