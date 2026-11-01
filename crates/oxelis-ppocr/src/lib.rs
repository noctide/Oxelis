//! PP-OCR on ONNX Runtime: detect text lines, then recognize each one.
//!
//! Built for screen text: boxes are axis-aligned, there is no angle classifier, and the detector
//! never enlarges its input. See docs/design.md for the measurements behind those choices.
pub mod det;
pub mod gaps;
pub mod image;
pub mod post;
pub mod rec;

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
    /// Grow detected boxes sideways over ink right next to them (a `///` the box left out).
    pub extend_boxes: bool,
    /// Turn full-width punctuation into ASCII on lines without Chinese/Japanese/Korean letters.
    pub ascii_punctuation: bool,
    pub rec_height: usize,
    pub rec_min_width: usize,
    pub rec_batch: usize,
    pub threads: usize,
    /// ONNX Runtime's CPU memory pool. It makes repeated runs faster but keeps freed memory around;
    /// here the process is short-lived, so turning it off lowers the peak.
    pub arena: bool,
}

impl Default for Config {
    fn default() -> Self {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(4);
        Self { det: det::DetParams::default(), text_score: 0.5, lone_symbol_score: 0.3, single_char_score: 0.95, gap_score: 0.6, fill_gaps: true, extend_boxes: true, ascii_punctuation: true, rec_height: 48, rec_min_width: 320, rec_batch: 1, threads, arena: false }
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
    chars: Vec<String>,
    cfg: Config,
}

impl Engine {
    /// `ort_lib` is the path of the ONNX Runtime library (onnxruntime.dll / libonnxruntime.so).
    pub fn new(models: &ModelPaths, ort_lib: &Path, cfg: Config) -> Result<Self, Error> {
        let env = ort::init_from(ort_lib)
            .map_err(err("cannot load ONNX Runtime"))?
            .with_name("oxelis")
            .build()
            .map_err(err("cannot start ONNX Runtime"))?;
        let load = |path: &Path| -> Result<Session, Error> {
            let ctx = |e: String| Error(format!("cannot load model {}: {e}", path.display()));
            let mut builder = Session::builder(&env).map_err(|e| ctx(e.to_string()))?;
            builder = builder.with_intra_threads(cfg.threads).map_err(|e| ctx(e.to_string()))?;
            // the input size changes with every image: planning memory for one fixed shape only costs time
            builder = builder.with_memory_pattern(false).map_err(|e| ctx(e.to_string()))?;
            builder = builder
                .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(cfg.arena).build()])
                .map_err(|e| ctx(e.to_string()))?;
            builder.commit_from_file(path).map_err(|e| ctx(e.to_string()))
        };
        let det = load(&models.det)?;
        let rec = load(&models.rec)?;
        let dict = std::fs::read_to_string(&models.dict)
            .map_err(|e| Error(format!("cannot read {}: {e}", models.dict.display())))?;
        Ok(Self { last: Timings::default(), _env: env, det, rec, chars: rec::load_chars(&dict), cfg })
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
        self.recognize_crops(&[(image::crop(&img, w, 0, 0, 320, 48), 320, 48)])?;
        Ok(())
    }

    /// Recognizes the text in a BGRA image (`w * h * 4` bytes, rows top-down).
    pub fn recognize(&mut self, bgra: &[u8], w: usize, h: usize) -> Result<Vec<TextBox>, Error> {
        if w == 0 || h == 0 || bgra.len() < w * h * 4 {
            return Err(Error(format!("bad image: {w}x{h}, {} bytes", bgra.len())));
        }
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
        let detect = t.elapsed().as_millis();
        let t = std::time::Instant::now();
        let mut out = self.read(bgra, w, h, &boxes)?;
        let read = t.elapsed().as_millis();
        let t = std::time::Instant::now();
        if self.cfg.fill_gaps {
            out.extend(self.fill_gaps(bgra, w, h, &boxes)?);
        }
        self.last = Timings { detect, read, gaps: t.elapsed().as_millis() };
        if self.cfg.ascii_punctuation {
            for b in &mut out {
                b.text = post::ascii_punctuation(&b.text);
            }
        }
        out.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)).then(a.x.total_cmp(&b.x)));
        Ok(out)
    }

    /// Reads regions that have ink but no detected box. Only confident results are kept.
    fn fill_gaps(&mut self, bgra: &[u8], w: usize, h: usize, boxes: &[det::DetBox]) -> Result<Vec<TextBox>, Error> {
        let regions = gaps::uncovered_ink(bgra, w, h, boxes);
        if regions.is_empty() {
            return Ok(Vec::new());
        }
        let crops: Vec<(Vec<u8>, usize, usize)> = regions
            .iter()
            .map(|r| (image::crop(bgra, w, r.x0, r.y0, r.x1, r.y1), r.x1 - r.x0, r.y1 - r.y0))
            .collect();
        let read = self.recognize_crops(&crops)?;
        Ok(regions
            .iter()
            .zip(read)
            .filter(|(_, (text, score))| !text.trim().is_empty() && *score >= self.cfg.gap_score)
            .map(|(r, (text, score))| TextBox {
                x: r.x0 as f32,
                y: r.y0 as f32,
                w: (r.x1 - r.x0) as f32,
                h: (r.y1 - r.y0) as f32,
                text,
                score,
            })
            .collect())
    }

    fn detect(&mut self, bgra: &[u8], w: usize, h: usize) -> Result<Vec<det::DetBox>, Error> {
        let (dw, dh) = det::target_size(w, h, self.cfg.det.limit_side);
        let input = image::resize_normalize_chw(bgra, w, h, dw, dh, 0.5, 0.5);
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
        Ok(det::boxes_from_prob(&flat, mw, mh, w, h, &self.cfg.det))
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
        let mut crops: Vec<(Vec<u8>, usize, usize)> = Vec::with_capacity(boxes.len());
        let mut kept: Vec<&det::DetBox> = Vec::with_capacity(boxes.len());
        for b in boxes {
            let small = (b.x1 - b.x0) < 1.5 * typ && (b.y1 - b.y0) < typ;
            let (px, py) = if small { (0.3 * typ, 0.15 * typ) } else { (0.0, 0.0) };
            let (x0, y0) = ((b.x0 - px).floor().max(0.0) as usize, (b.y0 - py).floor().max(0.0) as usize);
            let (x1, y1) = (((b.x1 + px).ceil() as usize).min(w), ((b.y1 + py).ceil() as usize).min(h));
            if x1 > x0 && y1 > y0 {
                crops.push((image::crop(bgra, w, x0, y0, x1, y1), x1 - x0, y1 - y0));
                kept.push(b);
            }
        }
        let results = self.recognize_crops(&crops)?;

        // Is a lone symbol a UI element (a submenu arrow far right of its label)? See post::keep_result.
        let items: Vec<post::RowItem> =
            kept.iter().zip(&results).map(|(b, (text, _))| post::RowItem { x0: b.x0, x1: b.x1, y0: b.y0, y1: b.y1, text }).collect();
        let mut out = Vec::new();
        for (i, (b, (text, score))) in kept.iter().zip(&results).enumerate() {
            let cfg = &self.cfg;
            let ui_symbol = post::beside_label(&items, i);
            if post::keep_result(text, *score, ui_symbol, cfg.text_score, cfg.lone_symbol_score, cfg.single_char_score) {
                out.push(TextBox { x: b.x0, y: b.y0, w: b.x1 - b.x0, h: b.y1 - b.y0, text: text.clone(), score: *score });
            }
        }
        Ok(out)
    }

    /// Recognizes already cut-out BGRA crops; results are in the order of `crops`.
    fn recognize_crops(&mut self, crops: &[(Vec<u8>, usize, usize)]) -> Result<Vec<(String, f32)>, Error> {
        let ratios: Vec<f32> = crops.iter().map(|(_, cw, ch)| *cw as f32 / *ch as f32).collect();
        let mut results: Vec<(String, f32)> = vec![(String::new(), 0.0); crops.len()];
        let classes = self.chars.len();

        for batch in rec::plan_batches(&ratios, self.cfg.rec_height, self.cfg.rec_min_width, self.cfg.rec_batch) {
            let refs: Vec<rec::Crop> = batch
                .indices
                .iter()
                .map(|&i| rec::Crop { bgra: &crops[i].0, w: crops[i].1, h: crops[i].2 })
                .collect();
            let data = rec::fill_batch(&refs, self.cfg.rec_height, batch.width);
            let arr = Array4::from_shape_vec((batch.indices.len(), 3, self.cfg.rec_height, batch.width), data)
                .map_err(err("recognizer input"))?;
            let outputs = self
                .rec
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
            for (k, &i) in batch.indices.iter().enumerate() {
                results[i] = rec::ctc_decode(&flat[k * steps * classes..(k + 1) * steps * classes], steps, classes, &self.chars);
            }
        }
        Ok(results)
    }
}
