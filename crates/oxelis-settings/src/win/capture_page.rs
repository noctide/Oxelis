use super::*;
use oxelis_ipc::config;

pub(super) struct Drag {
    pub id: &'static str,
    pub x: f32,
    pub y: f32,
    pub moved: bool,
}

impl App {
    pub(super) fn capture_page(&self, b: &mut B, col: &mut Vec<NodeId>) {
        let title = b.text(13.5, true, false, &tr("bar.layout"));
        let reset = b.leaf(Some(118.), 30., Kind::ResetToolbar, &tr("bar.reset"));
        let header = b.padded_row(vec![title], reset, 9.);
        let hint = b.text(12., false, true, &tr("bar.drag"));
        let tools = self.prefs.layout.iter().map(|&(id, _)| {
            b.leaf(Some(34.), 34., Kind::Tool(id), &tr(&format!("tb.{id}")))
        }).collect();
        let tools = b.choices(tools);
        let status = if let Some((key, error)) = self.capture_status {
            b.message(&tr(key), error)
        } else if let Some(Kind::Tool(id)) = self.hover {
            let visible = self.prefs.layout.contains(&(id, true));
            b.message(&format!("{}   ·   {}", tr(&format!("tb.{id}")), tr(if visible { "bar.visible" } else { "bar.hidden" })), false)
        } else {
            b.message(&tr("bar.next"), false)
        };
        let editor = b.stacked(vec![hint, tools, status]);
        col.push(b.card(vec![header, editor]));

        let title = b.text(13.5, true, false, &tr("bar.display"));
        col.push(title);
        let mut rows = Vec::new();
        let title = b.text(13., false, false, &tr("bar.guide"));
        let modes = ["bar.off", "bar.short", "bar.full"].iter().enumerate()
            .map(|(i, key)| b.leaf(Some(66.), 28., Kind::Guide(i), &tr(key))).collect();
        let choices = b.choices(modes);
        rows.push(b.padded_row(vec![title], choices, 8.));
        for flag in Flag::ALL {
            let label = tr(flag.key());
            let title = b.text(13., false, false, &label);
            let toggle = b.leaf(Some(38.), 20., Kind::CaptureFlag(flag), &label);
            let right = if flag == Flag::Remember {
                let reset = b.leaf(Some(100.), 28., Kind::ResetTools, &tr("bar.clear"));
                b.choices(vec![reset, toggle])
            } else { toggle };
            rows.push(b.padded_row(vec![title], right, 8.));
        }
        col.push(b.card(rows));
    }

    pub(super) fn capture_action(&mut self, kind: Kind) {
        self.capture_status = None;
        let result = match kind {
            Kind::Tool("cancel") => {
                self.capture_status = Some(("bar.locked", false));
                return;
            }
            Kind::Tool(id) => {
                if let Some((_, visible)) = self.prefs.layout.iter_mut().find(|t| t.0 == id) {
                    *visible = !*visible;
                }
                config::set(capture::LAYOUT, &self.prefs.layout_text())
            }
            Kind::Guide(i) => config::set(capture::GUIDE, &i.to_string()).map(|_| self.prefs.guide = i),
            Kind::CaptureFlag(flag) => self.prefs.toggle(flag),
            Kind::ResetToolbar => config::set(capture::LAYOUT, "").map(|_| self.prefs = Preferences::load()),
            Kind::ResetTools => config::set(capture::OPTIONS, "").map(|_| self.capture_status = Some(("bar.cleared", false))),
            _ => return,
        };
        if result.is_err() { self.capture_error(); }
    }

    fn capture_error(&mut self) {
        self.prefs = Preferences::load();
        self.capture_status = Some(("bar.error", true));
    }

    pub(super) fn drop_tool(&mut self, x: f32, y: f32) -> bool {
        let Some(drag) = self.tool_drag.take() else { return false };
        let target = self.hits.iter().find(|(l,t,w,h,_)| x >= *l && x < l+w && y >= *t && y < t+h);
        if let Some(&(_,_,_,_,Kind::Tool(id))) = target {
            if drag.id == id {
                if !drag.moved { self.capture_action(Kind::Tool(id)); }
            } else {
                self.capture_status = None;
                let layout = &mut self.prefs.layout;
                let index = |id| layout.iter().position(|t| t.0 == id);
                if let (Some(from), Some(to)) = (index(drag.id), index(id)) {
                    let entry = layout.remove(from);
                    layout.insert(to, entry);
                    if config::set(capture::LAYOUT, &self.prefs.layout_text()).is_err() { self.capture_error(); }
                }
            }
        }
        true
    }
}

pub(super) fn tile(pm: &mut Pixmap, p: &Pal, (x,y,w,h): (f32,f32,f32,f32), scale: f32,
    id: &str, visible: bool, hover: bool, source: bool) {
    let color = |rgb: u32| c((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    let bg = if source || hover { p.accent } else if visible { color(capture::PREVIEW.bg) } else { p.bg };
    let fg = if source || hover { p.on_accent } else if visible { color(capture::PREVIEW.text) } else { p.sec };
    rrect(pm, x,y,w,h,6.*scale, if visible { bg } else { p.border });
    rrect(pm, x+scale,y+scale,w-2.*scale,h-2.*scale,5.*scale,bg);
    let size = (capture::ICON_SIZE as f32 * scale).round() as i32;
    let rgb = |color: Color| {
        let v = color.to_color_u8();
        u32::from_be_bytes([0,v.red(),v.green(),v.blue()])
    };
    let Some(mut pixels) = capture::render_icon(id,size,rgb(fg),rgb(bg)) else { return };
    for px in pixels.chunks_exact_mut(4) { px.swap(0,2); }
    let icon = tiny_skia::PixmapRef::from_bytes(&pixels,size as u32,size as u32).unwrap();
    pm.draw_pixmap((x+(w-size as f32)/2.).round() as i32, (y+(h-size as f32)/2.).round() as i32,
        icon,&tiny_skia::PixmapPaint::default(),Transform::identity(),None);
    if !visible { hline(pm,x+8.*scale,y+h/2.,w-16.*scale,1.5*scale,fg); }
}
