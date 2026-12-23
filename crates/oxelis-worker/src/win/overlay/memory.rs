//! Per-tool defaults. Only user choices survive a capture, never annotation content.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Memory {
    tools: BTreeMap<&'static str, ToolOptions>,
    pub(super) picker: Option<(pick::Format, pick::Sample)>,
}

const SHAPES: [ShapeTool; 6] = [
    ShapeTool::Regular(ShapeKind::Rect), ShapeTool::Regular(ShapeKind::Ellipse),
    ShapeTool::Regular(ShapeKind::Triangle), ShapeTool::Regular(ShapeKind::Star),
    ShapeTool::Polygon, ShapeTool::Freehand,
];
const STYLES: [Style; 3] = [Style::Solid, Style::Dashed, Style::Filled];
const NUMBERS: [NumberStyle; 4] = [NumberStyle::Disc, NumberStyle::Ring, NumberStyle::Square, NumberStyle::Frame];
const LOCAL: [&str; 4] = ["mosaic", "lens", "focus", "marker"];

fn index<T: PartialEq>(items: &[T], value: T) -> usize {
    items.iter().position(|v| *v == value).unwrap_or(0)
}

impl Memory {
    pub(super) fn parse(text: &str) -> Self {
        let mut memory = Self::default();
        for record in text.split(';') {
            let mut fields = record.split(',');
            let Some(id) = fields.next() else { continue };
            if id == "pick" {
                let index = |v: Option<&str>| v.and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
                let format = pick::Format::ALL.get(index(fields.next())).copied().unwrap_or(pick::Format::Hex);
                let sample = match fields.next() { Some("1") => pick::Sample::Avg3, Some("2") => pick::Sample::Avg5, _ => pick::Sample::One };
                memory.picker = Some((format, sample));
                continue;
            }
            let Some(tool) = ["shape","line","pen","text","number","eraser","local"].into_iter().find(|v| *v == id) else { continue };
            let mut o = ToolOptions::default();
            let mut read = |default: f32, lo: f32, hi: f32| {
                fields.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite() && (lo..=hi).contains(v)).unwrap_or(default)
            };
            o.color = read(o.color as f32, 0., 16777215.) as u32;
            o.hsv = picker::rgb_to_hsv(o.color);
            match tool {
                "shape" => {
                    o.width = read(o.width, 1., 40.);
                    o.shape = SHAPES[read(0., 0., 5.) as usize];
                    o.shape_style = STYLES[read(0., 0., 2.) as usize];
                    o.corner = read(0., 0., 1.);
                }
                "line" | "pen" => {
                    o.width = read(o.width, 1., 40.);
                    o.line_style = STYLES[read(0., 0., 1.) as usize];
                    o.heads = read(0., 0., 2.) as u8;
                    o.bend_pct = read(0., -100., 100.);
                    o.s_curve = read(0., 0., 1.) == 1.;
                }
                "text" => {
                    o.text_px = read(o.text_px, 10., 96.);
                    o.text_border = read(0., 0., 1.) == 1.;
                }
                "number" => {
                    o.number_r = read(o.number_r, 8., 40.);
                    o.number_style = NUMBERS[read(0., 0., 3.) as usize];
                }
                "eraser" => o.erase_r = read(o.erase_r, 4., 80.),
                "local" => {
                    o.local = LOCAL[read(0., 0., 3.) as usize];
                    o.block = read(o.block, 4., 40.);
                    o.lens_r = read(o.lens_r, 30., 160.);
                    o.marker_w = read(o.marker_w, 6., 50.);
                }
                _ => unreachable!(),
            }
            memory.tools.insert(tool, o);
        }
        memory
    }

    pub(super) fn encode(&self) -> String {
        let mut records = self.tools.iter().map(|(&id, o)| {
            let values = match id {
                "shape" => format!("{},{},{},{}", o.width, index(&SHAPES, o.shape), index(&STYLES, o.shape_style), o.corner),
                "line" | "pen" => format!("{},{},{},{},{}", o.width, index(&STYLES, o.line_style), o.heads, o.bend_pct, o.s_curve as u8),
                "text" => format!("{},{}", o.text_px, o.text_border as u8),
                "number" => format!("{},{}", o.number_r, index(&NUMBERS, o.number_style)),
                "eraser" => o.erase_r.to_string(),
                _ => format!("{},{},{},{}", index(&LOCAL, o.local), o.block, o.lens_r, o.marker_w),
            };
            format!("{id},{},{}", o.color, values)
        }).collect::<Vec<_>>();
        if let Some((format, sample)) = self.picker {
            records.push(format!("pick,{},{}", index(&pick::Format::ALL, format), sample as u8));
        }
        records.join(";")
    }
}

pub(super) fn switch(st: &mut State, next: Option<&'static str>) {
    if st.tool == Some("pick") {
        st.memory.picker = Some((st.pick.format, st.pick.sample));
    } else if let Some(id) = st.tool {
        st.memory.tools.insert(id, st.opts);
    }
    st.tool = next;
    if let Some(id) = next {
        st.opts = st.memory.tools.get(id).copied().unwrap_or_default();
    }
}
