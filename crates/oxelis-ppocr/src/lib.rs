//! Inference runner for the PP-OCR models published with PaddleOCR (PaddlePaddle authors, Baidu;
//! Apache-2.0; https://github.com/PaddlePaddle/PaddleOCR), executed with ONNX Runtime (Microsoft;
//! MIT). Text lines are detected first and each line is then recognized.
//!
//! The models are the work of the PaddleOCR authors. They are not part of this repository and are
//! supplied by the `paddleocr` plugin. See THIRD_PARTY_NOTICES.md.
//!
//! Built for screen text: boxes are axis-aligned, there is no angle classifier, and the detector
//! never enlarges its input. See docs/design.md for the measurements behind those choices.
pub mod det;
pub mod gaps;
pub mod image;
pub mod post;
pub mod rec;
pub mod slant;

use ndarray::Array4;
use ort::session::Session;
use ort::value::TensorRef;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn err<E: fmt::Display>(what: &'static str) -> impl FnOnce(E) -> Error {
    move |e| Error(format!("{what}: {e}"))
}

/// A recognized line of text and where it is in the input image (pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub text: String,
    pub score: f32,
}

pub struct ModelPaths {
    pub det: PathBuf,
    pub rec: PathBuf,
    /// One character per line, as PaddleOCR distributes it.
    pub dict: PathBuf,
}

pub struct Config {
    pub det: det::DetParams,
    /// Recognition results below this mean character probability are dropped.
    pub text_score: f32,
    /// A lone `{ } [ ] ( ) ;` on a line of its own only has to reach this lower score.
    pub lone_symbol_score: f32,
    /// Any other single character must reach this score (menu icons read as stray characters).
    pub single_char_score: f32,
    /// Text recognized in regions the detector missed must reach this score.
    pub gap_score: f32,
    /// Look for text the detector missed (lone braces and the like).
    pub fill_gaps: bool,
    /// Boxes of one line closer than this many text heights are read as one (0 = off).
    pub merge_gap: f32,
    /// A line read with a score below this is read again with some margin around it; the better
    /// reading wins (0 = off).
    pub retry_below: f32,
    /// Check the first glyphs of every line for a run of slashes read as `1`, `|`, `I` (see `slant`).
    pub fix_slashes: bool,
    /// Grow detected boxes sideways over ink right next to them (a `///` the box left out).
    pub extend_boxes: bool,
    /// Lines wider than this many text heights are cut at blank columns and recognized in pieces
    /// (the recognizer loses characters on very long lines). 0 turns it off.
    pub max_line_ratio: f32,
    /// Background border added around the image before detection, in pixels. Off by default: it
    /// does find text that touches the image edge, but it also changes what the detector sees of
    /// small things like lone brackets, and cost more than it gained on the test images. Text at the
    /// edge is found by the gap pass instead.
    pub det_pad: usize,
    /// Turn full-width punctuation into ASCII on lines without Chinese/Japanese/Korean letters.
    pub ascii_punctuation: bool,
    pub rec_height: usize,
    pub rec_min_width: usize,
    pub rec_batch: usize,
    pub threads: usize,
    /// Recognizer sessions run side by side (the threads are shared between them).
    pub rec_workers: usize,
    /// ONNX Runtime's CPU memory pool. It makes repeated runs faster but keeps freed memory around;
    /// here the process is short-lived, so turning it off lowers the peak.
    pub arena: bool,
}

impl Default for Config {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        // Recognizer sessions side by side: one session cannot use many cores (measured on an
        // i7-12700H, 20 logical cores: read 2063 ms with one, 1333 / 1088 / 714 ms with 2 / 3 / 4),
        // but each costs about 35-40 MB while the panel is open. More sessions only on machines
        // with the cores for them.
        let workers = std::env::var("OXELIS_REC_WORKERS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(match cores {
                0..=7 => 1,
                8..=11 => 2,
                12..=15 => 3,
                _ => 4,
            });
        let threads = std::env::var("OXELIS_OCR_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| (2 * workers).max(cores.min(4)));
        Self { det: det::DetParams::default(), text_score: 0.5, lone_symbol_score: 0.3, single_char_score: 0.95, gap_score: 0.6, fill_gaps: true, merge_gap: 0.12, retry_below: 0.97, fix_slashes: true, extend_boxes: true, max_line_ratio: 14.0, det_pad: 0, ascii_punctuation: true, rec_height: 48, rec_min_width: 320, rec_batch: 1, threads, rec_workers: workers, arena: false }
    }
}

/// Where the time of the last `recognize` call went, in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    pub detect: u128,
    pub read: u128,
    pub gaps: u128,
}

pub struct Engine {
    /// Timings of the most recent `recognize` call.
    pub last: Timings,
    // kept alive for as long as the sessions use it
    _env: ort::environment::Environment,
    det: Session,
    rec: Session,
    /// More recognizer sessions on the same model, for running batches at the same time.
    rec_extra: Vec<Session>,
    chars: Vec<String>,
    cfg: Config,
    rejected: Vec<(f32, f32, f32, f32, String, f32)>,
}

impl Engine {
    /// `ort_lib` is the path of the ONNX Runtime library (onnxruntime.dll / libonnxruntime.so).
    pub fn new(models: &ModelPaths, ort_lib: &Path, cfg: Config) -> Result<Self, Error> {
        let env = ort::init_from(ort_lib)
            .map_err(err("cannot load ONNX Runtime"))?
            .with_name("oxelis")
            .build()
            .map_err(err("cannot start ONNX Runtime"))?;
        let load = |path: &Path, threads: usize| -> Result<Session, Error> {
            let ctx = |e: String| Error(format!("cannot load model {}: {e}", path.display()));
            let mut builder = Session::builder(&env).map_err(|e| ctx(e.to_string()))?;
            builder = builder.with_intra_threads(threads).map_err(|e| ctx(e.to_string()))?;
            // the input size changes with every image: planning memory for one fixed shape only costs time
            builder = builder.with_memory_pattern(false).map_err(|e| ctx(e.to_string()))?;
            builder = builder
                .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(cfg.arena).build()])
                .map_err(|e| ctx(e.to_string()))?;
            builder.commit_from_file(path).map_err(|e| ctx(e.to_string()))
        };
        let det = load(&models.det, cfg.threads)?;
        let workers = cfg.rec_workers.max(1);
        let per_session = (cfg.threads / workers).max(1);
        let rec = load(&models.rec, per_session)?;
        let rec_extra = (1..workers).map(|_| load(&models.rec, per_session)).collect::<Result<Vec<_>, _>>()?;
        let dict = std::fs::read_to_string(&models.dict)
            .map_err(|e| Error(format!("cannot read {}: {e}", models.dict.display())))?;
        Ok(Self { last: Timings::default(), _env: env, det, rec, rec_extra, chars: rec::load_chars(&dict), cfg, rejected: Vec::new() })
    }

    /// Runs both models once on dummy data so the first real image does not pay for ONNX Runtime's
    /// one-time setup (memory allocation, thread pool start). Call it while the user is busy.
    pub fn warm_up(&mut self) -> Result<(), Error> {
        let (w, h) = (640usize, 96usize);
        let mut img = vec![255u8; w * h * 4];
        for (i, p) in img.chunks_exact_mut(4).enumerate() {
            // some structure so the detector has something to look at
            let v = if (i % w / 8 + i / w / 8) % 2 == 0 { 40 } else { 220 };
            p[..3].fill(v);
        }
        self.detect(&img, w, h)?;
        // one crop per session, so each of them gets its first run now
        let crop = (image::crop(&img, w, 0, 0, 320, 48), 320, 48);
        let crops: Vec<_> = (0..self.rec_extra.len() + 1).map(|_| crop.clone()).collect();
        self.recognize_crops(&crops)?;
        Ok(())
    }

    /// Recognizes the text in a BGRA image (`w * h * 4` bytes, rows top-down).
    pub fn recognize(&mut self, bgra: &[u8], w: usize, h: usize) -> Result<Vec<TextBox>, Error> {
        if w == 0 || h == 0 || bgra.len() < w * h * 4 {
            return Err(Error(format!("bad image: {w}x{h}, {} bytes", bgra.len())));
        }
        self.rejected.clear();
        let t = std::time::Instant::now();
        let mut boxes = self.detect(bgra, w, h)?;
        if self.cfg.extend_boxes && !boxes.is_empty() {
            let bg = gaps::background(bgra, w, h);
            let grown: Vec<det::DetBox> = (0..boxes.len())
                .map(|i| {
                    let others: Vec<det::DetBox> = boxes.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, b)| *b).collect();
                    gaps::extend_over_ink(bgra, w, h, &boxes[i], &others, bg)
                })
                .collect();
            boxes = grown;
        }
        boxes = gaps::clip_overlaps(boxes);
        if self.cfg.merge_gap > 0.0 && boxes.len() > 1 {
            let joinable = self.slash_stubs(bgra, w, h, &boxes)?;
            boxes = gaps::merge_neighbours(boxes, &joinable, self.cfg.merge_gap);
        }
        let detect = t.elapsed().as_millis();
        let t = std::time::Instant::now();
        let mut out = self.read(bgra, w, h, &boxes)?;
        let read = t.elapsed().as_millis();
        let t = std::time::Instant::now();
        if self.cfg.fill_gaps {
            let extra = self.fill_gaps(bgra, w, h, &boxes, &out)?;
            out.extend(extra);
        }
        out.extend(self.icons(&out));
        self.last = Timings { detect, read, gaps: t.elapsed().as_millis() };
        if self.cfg.ascii_punctuation {
            for b in &mut out {
                b.text = post::ascii_punctuation(&b.text);
            }
        }
        out.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)).then(a.x.total_cmp(&b.x)));
        Ok(out)
    }

    /// The pictures next to text that were found and thrown away as unreadable: menu icons and
    /// submenu arrows. Returned as `post::ICON` boxes so the layout can keep their place.
    fn icons(&self, found: &[TextBox]) -> Vec<TextBox> {
        if found.is_empty() || self.rejected.is_empty() {
            return Vec::new();
        }
        let mut hs: Vec<f32> = found.iter().map(|t| t.h).collect();
        hs.sort_by(|a, b| a.total_cmp(b));
        let typ = hs[hs.len() / 2];
        let labels: Vec<post::RowItem> =
            found.iter().map(|t| post::RowItem { x0: t.x, x1: t.x + t.w, y0: t.y, y1: t.y + t.h, text: &t.text }).collect();
        let mut out: Vec<TextBox> = Vec::new();
        for (x0, y0, x1, y1, text, score) in &self.rejected {
            let (x0, y0, x1, y1) = (*x0, *y0, *x1, *y1);
            let r = (x0, y0, x1, y1);
            // a plus or a minus read with some confidence is a symbol of its own (the zoom buttons
            // of a menu): shown as it is, as a picture it would turn into a placeholder
            let t = text.trim();
            if *score >= 0.3 && t.chars().count() == 1 && t.chars().all(|c| matches!(c, '+' | '-' | '−' | '–' | '—' | '×' | '=' | '*')) {
                out.push(TextBox { x: x0, y: y0, w: x1 - x0, h: y1 - y0, text: t.to_string(), score: *score });
                continue;
            }
            let readable = post::reads_as_text(text, *score);
            if !readable && post::icon_like(r, typ, &labels) && !out.iter().any(|o| o.x < r.2 && r.0 < o.x + o.w && o.y < r.3 && r.1 < o.y + o.h) {
                out.push(TextBox { x: r.0, y: r.1, w: r.2 - r.0, h: r.3 - r.1, text: post::ICON.to_string(), score: 1.0 });
            }
        }
        out
    }

    /// Reads regions that have ink but no detected box (lone braces, lines the detector missed,
    /// text at the very edge). The same rules as for detected boxes apply, with the stricter gap score.
    fn fill_gaps(&mut self, bgra: &[u8], w: usize, h: usize, boxes: &[det::DetBox], found: &[TextBox]) -> Result<Vec<TextBox>, Error> {
        let regions: Vec<gaps::Region> =
            gaps::uncovered_ink(bgra, w, h, boxes).into_iter().filter(|r| !boxes.iter().any(|b| gaps::encloses(r, b))).collect();
        if regions.is_empty() {
            return Ok(Vec::new());
        }
        let bg = gaps::background(bgra, w, h);
        if std::env::var_os("PPOCR_DEBUG").is_some() {
            for r in &regions {
                eprintln!("gap region {},{} - {},{}", r.x0, r.y0, r.x1, r.y1);
            }
        }
        let crops: Vec<(Vec<u8>, usize, usize)> = regions
            .iter()
            .map(|r| (image::crop(bgra, w, r.x0, r.y0, r.x1, r.y1), r.x1 - r.x0, r.y1 - r.y0))
            .collect();
        let inks: Vec<Vec<bool>> = regions
            .iter()
            .map(|r| (r.x0..r.x1).map(|x| (r.y0..r.y1).any(|y| gaps::is_ink(bgra, y * w + x, bg))).collect())
            .collect();
        let read = self.recognize_split(&crops, &inks)?;

        // a gap result is judged next to what was already found
        let mut items: Vec<post::RowItem> = found.iter().map(|t| post::RowItem { x0: t.x, x1: t.x + t.w, y0: t.y, y1: t.y + t.h, text: &t.text }).collect();
        let base = items.len();
        items.extend(regions.iter().zip(&read).map(|(r, (text, _))| post::RowItem { x0: r.x0 as f32, x1: r.x1 as f32, y0: r.y0 as f32, y1: r.y1 as f32, text }));
        let mut out = Vec::new();
        for (i, (r, (text, score))) in regions.iter().zip(&read).enumerate() {
            let cfg = &self.cfg;
            let ui_symbol = post::beside_label(&items, base + i);
            if post::keep_result(text, *score, ui_symbol, cfg.gap_score, cfg.lone_symbol_score, cfg.single_char_score) {
                out.push(TextBox { x: r.x0 as f32, y: r.y0 as f32, w: (r.x1 - r.x0) as f32, h: (r.y1 - r.y0) as f32, text: text.clone(), score: *score });
            } else {
                self.rejected.push((r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32, text.clone(), *score));
            }
        }
        Ok(out)
    }


    fn detect(&mut self, bgra: &[u8], w: usize, h: usize) -> Result<Vec<det::DetBox>, Error> {
        // Text that touches the image edge is missed by the detector: it wants some background around
        // it, as it had in its training pictures. Add a border and shift the boxes back afterwards.
        let pad = self.cfg.det_pad;
        let owned;
        let (img, iw, ih): (&[u8], usize, usize) = if pad > 0 {
            let (p, nw, nh) = image::pad(bgra, w, h, pad, gaps::background(bgra, w, h));
            owned = p;
            (&owned, nw, nh)
        } else {
            (bgra, w, h)
        };
        let (dw, dh) = det::target_size(iw, ih, self.cfg.det.limit_side);
        let input = image::resize_normalize_chw(img, iw, ih, dw, dh, 0.5, 0.5);
        let arr = Array4::from_shape_vec((1, 3, dh, dw), input).map_err(err("detector input"))?;
        let outputs = self
            .det
            .run(ort::inputs![TensorRef::from_array_view(&arr).map_err(err("detector input"))?])
            .map_err(err("detector"))?;
        let prob = outputs[0].try_extract_array::<f32>().map_err(err("detector output"))?;
        let shape = prob.shape().to_vec();
        if shape.len() != 4 {
            return Err(Error(format!("unexpected detector output shape {shape:?}")));
        }
        let (mh, mw) = (shape[2], shape[3]);
        let flat: Vec<f32> = prob.iter().copied().collect();
        let p = pad as f32;
        let (fw, fh) = (w as f32, h as f32);
        Ok(det::boxes_from_prob(&flat, mw, mh, iw, ih, &self.cfg.det)
            .into_iter()
            .map(|b| det::DetBox { x0: (b.x0 - p).clamp(0.0, fw), y0: (b.y0 - p).clamp(0.0, fh), x1: (b.x1 - p).clamp(0.0, fw), y1: (b.y1 - p).clamp(0.0, fh), ..b })
            .filter(|b| b.x1 - b.x0 > 3.0 && b.y1 - b.y0 > 3.0)
            .collect())
    }

    fn read(&mut self, bgra: &[u8], w: usize, h: usize, boxes: &[det::DetBox]) -> Result<Vec<TextBox>, Error> {
        if boxes.is_empty() {
            return Ok(Vec::new());
        }
        let mut heights: Vec<f32> = boxes.iter().map(|b| b.y1 - b.y0).collect();
        heights.sort_by(|a, b| a.total_cmp(b));
        let typ = heights[heights.len() / 2];

        // Cut every box out of the image. A box around a tiny glyph (a lone `{`) hugs it; the
        // recognizer was trained on crops with some margin and reads a hugging crop wrongly (`{` as
        // `「`), so small boxes get a little background around them.
        let bg = gaps::background(bgra, w, h);
        let mut crops: Vec<(Vec<u8>, usize, usize)> = Vec::with_capacity(boxes.len());
        let mut inks: Vec<Vec<bool>> = Vec::with_capacity(boxes.len());
        let mut kept: Vec<&det::DetBox> = Vec::with_capacity(boxes.len());
        for b in boxes {
            let small = (b.x1 - b.x0) < 1.5 * typ && (b.y1 - b.y0) < typ;
            let (px, py) = if small { (0.3 * typ, 0.15 * typ) } else { (0.0, 0.0) };
            let (x0, y0) = ((b.x0 - px).floor().max(0.0) as usize, (b.y0 - py).floor().max(0.0) as usize);
            let (x1, y1) = (((b.x1 + px).ceil() as usize).min(w), ((b.y1 + py).ceil() as usize).min(h));
            if x1 > x0 && y1 > y0 {
                crops.push((image::crop(bgra, w, x0, y0, x1, y1), x1 - x0, y1 - y0));
                inks.push((x0..x1).map(|x| (y0..y1).any(|y| gaps::is_ink(bgra, y * w + x, bg))).collect());
                kept.push(b);
            }
        }
        let mut results = self.recognize_split(&crops, &inks)?;
        if self.cfg.retry_below > 0.0 {
            self.retry_weak(bgra, w, h, &kept, typ, &mut results)?;
        }

        if self.cfg.fix_slashes {
            for (b, r) in kept.iter().zip(results.iter_mut()) {
                if let Some(fixed) = slant::fix_slash_prefix(bgra, w, h, bg, (b.x0, b.y0, b.x1, b.y1), &r.0) {
                    r.0 = fixed;
                }
            }
        }

        // Is a lone symbol a UI element (a submenu arrow far right of its label)? See post::keep_result.
        let items: Vec<post::RowItem> =
            kept.iter().zip(&results).map(|(b, (text, _))| post::RowItem { x0: b.x0, x1: b.x1, y0: b.y0, y1: b.y1, text }).collect();
        let mut out = Vec::new();
        let mut rejected: Vec<(f32, f32, f32, f32, String, f32)> = Vec::new();
        for (i, (b, (text, score))) in kept.iter().zip(&results).enumerate() {
            let cfg = &self.cfg;
            let ui_symbol = post::beside_label(&items, i);
            if post::keep_result(text, *score, ui_symbol, cfg.text_score, cfg.lone_symbol_score, cfg.single_char_score) {
                out.push(TextBox { x: b.x0, y: b.y0, w: b.x1 - b.x0, h: b.y1 - b.y0, text: text.clone(), score: *score });
            } else {
                rejected.push((b.x0, b.y0, b.x1, b.y1, text.clone(), *score));
            }
        }
        self.rejected = rejected;
        Ok(out)
    }

    /// Which boxes are short stubs that read as nothing but slash-like characters (`///` read as
    /// `III`, `1|1`): the start of a comment that the detector cut off from the rest of its line.
    fn slash_stubs(&mut self, bgra: &[u8], w: usize, h: usize, boxes: &[det::DetBox]) -> Result<Vec<bool>, Error> {
        let mut hs: Vec<f32> = boxes.iter().map(|b| b.y1 - b.y0).collect();
        hs.sort_by(|a, b| a.total_cmp(b));
        let typ = hs[hs.len() / 2];
        let mut flags = vec![false; boxes.len()];
        let mut crops = Vec::new();
        let mut which = Vec::new();
        for (i, b) in boxes.iter().enumerate() {
            let touching = boxes.iter().enumerate().any(|(j, o)| {
                j != i && o.x0 >= b.x0 && o.x0 - b.x1 <= self.cfg.merge_gap * (b.y1 - b.y0) && o.y1.min(b.y1) - o.y0.max(b.y0) > 0.6 * (b.y1 - b.y0).min(o.y1 - o.y0)
            });
            if !touching || (b.x1 - b.x0) > 4.0 * (b.y1 - b.y0) {
                continue;
            }
            let (px, py) = (0.3 * typ, 0.15 * typ);
            let (x0, y0) = ((b.x0 - px).floor().max(0.0) as usize, (b.y0 - py).floor().max(0.0) as usize);
            let (x1, y1) = (((b.x1 + px).ceil() as usize).min(w), ((b.y1 + py).ceil() as usize).min(h));
            if x1 > x0 && y1 > y0 {
                crops.push((image::crop(bgra, w, x0, y0, x1, y1), x1 - x0, y1 - y0));
                which.push(i);
            }
        }
        if crops.is_empty() {
            return Ok(flags);
        }
        for (&i, (text, _)) in which.iter().zip(self.recognize_crops(&crops)?) {
            let t = text.trim();
            flags[i] = !t.is_empty() && t.chars().all(|c| matches!(c, '1' | '|' | 'l' | 'I' | '!' | '/' | '\'' | '`' | '\\'));
        }
        Ok(flags)
    }

    /// Reads the lines with a weak score once more, with a margin of background around the box.
    /// The recognizer is sensitive to how tight the crop is; a different margin often fixes a
    /// glyph (`|//` -> `///`) and the score tells which reading is better.
    fn retry_weak(&mut self, bgra: &[u8], w: usize, h: usize, kept: &[&det::DetBox], typ: f32, results: &mut [(String, f32)]) -> Result<(), Error> {
        let weak: Vec<usize> = (0..results.len()).filter(|&i| results[i].1 < self.cfg.retry_below && !results[i].0.trim().is_empty()).collect();
        if weak.is_empty() {
            return Ok(());
        }
        let (px, py) = (0.35 * typ, 0.25 * typ);
        let bg = gaps::background(bgra, w, h);
        let mut crops = Vec::with_capacity(weak.len());
        let mut inks = Vec::with_capacity(weak.len());
        for &i in &weak {
            let b = kept[i];
            let (x0, y0) = ((b.x0 - px).floor().max(0.0) as usize, (b.y0 - py).floor().max(0.0) as usize);
            let (x1, y1) = (((b.x1 + px).ceil() as usize).min(w), ((b.y1 + py).ceil() as usize).min(h));
            crops.push((image::crop(bgra, w, x0, y0, x1, y1), x1 - x0, y1 - y0));
            inks.push((x0..x1).map(|x| (y0..y1).any(|y| gaps::is_ink(bgra, y * w + x, bg))).collect::<Vec<bool>>());
        }
        let again = self.recognize_split(&crops, &inks)?;
        for (&i, r) in weak.iter().zip(again) {
            if r.1 > results[i].1 {
                results[i] = r;
            }
        }
        Ok(())
    }

    /// Recognizes crops; a very wide one is cut at blank columns and recognized in pieces that are
    /// joined again (see `rec::split_columns`). `inks[i]` says which columns of crop `i` have ink.
    fn recognize_split(&mut self, crops: &[(Vec<u8>, usize, usize)], inks: &[Vec<bool>]) -> Result<Vec<(String, f32)>, Error> {
        let mut pieces: Vec<(Vec<u8>, usize, usize)> = Vec::new();
        let mut owner: Vec<usize> = Vec::new();
        for (i, ((crop, cw, ch), ink)) in crops.iter().zip(inks).enumerate() {
            let cuts = rec::split_columns(ink, *ch, self.cfg.max_line_ratio);
            let mut from = 0;
            for end in cuts.iter().copied().chain(std::iter::once(*cw)) {
                if end > from {
                    pieces.push((image::crop(crop, *cw, from, 0, end, *ch), end - from, *ch));
                    owner.push(i);
                }
                from = end;
            }
        }
        let read = self.recognize_crops(&pieces)?;
        let mut out = Vec::with_capacity(crops.len());
        for i in 0..crops.len() {
            let mine: Vec<&(String, f32)> = read.iter().zip(&owner).filter(|(_, &o)| o == i).map(|(r, _)| r).collect();
            let weight: f32 = mine.iter().map(|r| r.0.chars().count() as f32).sum::<f32>().max(1.0);
            let score = mine.iter().map(|r| r.1 * r.0.chars().count() as f32).sum::<f32>() / weight;
            out.push((rec::join_pieces(&mine.iter().map(|r| r.0.clone()).collect::<Vec<_>>()), score));
        }
        Ok(out)
    }

    /// Recognizes already cut-out BGRA crops; results are in the order of `crops`.
    ///
    /// With several recognizer sessions (`Config::rec_workers`) the batches are spread over them
    /// and run at the same time: a single session does not use many cores well, because every
    /// run is a few small matrices.
    fn recognize_crops(&mut self, crops: &[(Vec<u8>, usize, usize)]) -> Result<Vec<(String, f32)>, Error> {
        let ratios: Vec<f32> = crops.iter().map(|(_, cw, ch)| *cw as f32 / *ch as f32).collect();
        let mut results: Vec<(String, f32)> = vec![(String::new(), 0.0); crops.len()];
        let mut batches = rec::plan_batches(&ratios, self.cfg.rec_height, self.cfg.rec_min_width, self.cfg.rec_batch);
        let height = self.cfg.rec_height;
        let chars = &self.chars;

        let mut sessions: Vec<&mut Session> = std::iter::once(&mut self.rec).chain(self.rec_extra.iter_mut()).collect();
        if sessions.len() == 1 || batches.len() < 2 {
            for batch in &batches {
                for (i, r) in run_batch(sessions[0], height, chars, crops, batch)? {
                    results[i] = r;
                }
            }
            return Ok(results);
        }
        // widest first, each to the session with the least work so far
        batches.sort_by_key(|b| std::cmp::Reverse(b.width * b.indices.len()));
        let mut load = vec![0usize; sessions.len()];
        let mut plan: Vec<Vec<&rec::Batch>> = vec![Vec::new(); sessions.len()];
        for b in &batches {
            let k = (0..load.len()).min_by_key(|&k| load[k]).unwrap_or(0);
            load[k] += b.width * b.indices.len();
            plan[k].push(b);
        }
        let outcomes: Vec<BatchOutcome> = std::thread::scope(|scope| {
            let handles: Vec<_> = sessions
                .iter_mut()
                .zip(&plan)
                .filter(|(_, work)| !work.is_empty())
                .map(|(session, work)| {
                    scope.spawn(move || {
                        let mut done = Vec::new();
                        for batch in work {
                            done.extend(run_batch(session, height, chars, crops, batch)?);
                        }
                        Ok(done)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(Error("recognizer thread panicked".into())))).collect()
        });
        for outcome in outcomes {
            for (i, r) in outcome? {
                results[i] = r;
            }
        }
        Ok(results)
    }
}

/// The recognized texts of one batch, with the index of the crop each belongs to.
type BatchOutcome = Result<Vec<(usize, (String, f32))>, Error>;

/// Runs one batch of crops through a recognizer session and decodes it.
fn run_batch(
    session: &mut Session,
    height: usize,
    chars: &[String],
    crops: &[(Vec<u8>, usize, usize)],
    batch: &rec::Batch,
) -> BatchOutcome {
    let classes = chars.len();
    let refs: Vec<rec::Crop> =
        batch.indices.iter().map(|&i| rec::Crop { bgra: &crops[i].0, w: crops[i].1, h: crops[i].2 }).collect();
    let data = rec::fill_batch(&refs, height, batch.width);
    let arr = Array4::from_shape_vec((batch.indices.len(), 3, height, batch.width), data).map_err(err("recognizer input"))?;
    let outputs = session
        .run(ort::inputs![TensorRef::from_array_view(&arr).map_err(err("recognizer input"))?])
        .map_err(err("recognizer"))?;
    let out = outputs[0].try_extract_array::<f32>().map_err(err("recognizer output"))?;
    let shape = out.shape().to_vec();
    if shape.len() != 3 || shape[2] != classes {
        return Err(Error(format!(
            "recognizer has {} output classes but the dictionary gives {classes}: wrong dictionary for this model? (shape {shape:?})",
            shape.get(2).copied().unwrap_or(0)
        )));
    }
    let flat: Vec<f32> = out.iter().copied().collect();
    let steps = shape[1];
    Ok(batch
        .indices
        .iter()
        .enumerate()
        .map(|(k, &i)| (i, rec::ctc_decode(&flat[k * steps * classes..(k + 1) * steps * classes], steps, classes, chars)))
        .collect())
}
