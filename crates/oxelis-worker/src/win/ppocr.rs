//! PP-OCR on its own thread. The models start loading as soon as the overlay appears, so by the
//! time the user has dragged a selection the engine is usually ready.
use super::overlay::{post_result, Source};
use crate::ocr::{layout_marked, mark_icons, LayoutMode, Word};
use oxelis_ppocr::{Config, Engine, ModelPaths};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::time::Instant;

pub struct Assets {
    pub models: ModelPaths,
    pub ort_lib: PathBuf,
}

/// Looks for `<dir>/models/ppocr/{det.onnx,rec.onnx,dict.txt}` and `<dir>/onnxruntime.dll`, where
/// `<dir>` is `dir` if given, otherwise the folder of this executable. `None` unless all four exist.
pub fn find_assets(dir: Option<&Path>) -> Option<Assets> {
    let base = match dir {
        Some(d) => d.to_path_buf(),
        None => std::env::current_exe().ok()?.parent()?.to_path_buf(),
    };
    let ppocr = base.join("models").join("ppocr");
    let assets = Assets {
        models: ModelPaths { det: ppocr.join("det.onnx"), rec: ppocr.join("rec.onnx"), dict: ppocr.join("dict.txt") },
        ort_lib: base.join("onnxruntime.dll"),
    };
    let all = [&assets.models.det, &assets.models.rec, &assets.models.dict, &assets.ort_lib];
    all.iter().all(|p| p.is_file()).then_some(assets)
}

pub struct Job {
    pub hwnd: isize,
    pub bgra: Vec<u8>,
    pub w: usize,
    pub h: usize,
}

/// Starts the engine thread; send it jobs, results come back as window messages.
pub fn start(assets: Assets) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    std::thread::spawn(move || {
        let t = Instant::now();
        let mut engine = Engine::new(&assets.models, &assets.ort_lib, Config::default()).map_err(|e| e.to_string());
        match &mut engine {
            Ok(e) => {
                println!("ppocr engine loaded in {} ms", t.elapsed().as_millis());
                let t = Instant::now();
                match e.warm_up() {
                    Ok(()) => println!("ppocr engine warmed up in {} ms", t.elapsed().as_millis()),
                    Err(err) => eprintln!("ppocr warm-up failed (continuing): {err}"),
                }
            }
            Err(e) => eprintln!("ppocr engine failed to load: {e}"),
        }
        for job in rx {
            let started = Instant::now();
            let lines = match &mut engine {
                Ok(e) => e.recognize(&job.bgra, job.w, job.h).map_err(|e| e.to_string()).map(|boxes| {
                    let t = e.last;
                    eprintln!(
                        "ppocr: {}x{} px, {} boxes: detect {} ms, read {} ms, gaps {} ms",
                        job.w, job.h, boxes.len(), t.detect, t.read, t.gaps
                    );
                    let mut words: Vec<Word> = boxes
                        .iter()
                        .map(|b| Word { text: b.text.clone(), x: b.x, y: b.y, w: b.w, h: b.h, score: b.score })
                        .collect();
                    mark_icons(&mut words);
                    layout_marked(&words, LayoutMode::Lines)
                }),
                Err(e) => Err(e.clone()),
            };
            let (lines, marks) = match lines {
                Ok((lines, marks)) => (Ok(lines), marks),
                Err(e) => (Err(e), Vec::new()),
            };
            post_result(job.hwnd, Source::Accurate, lines, marks, started.elapsed().as_millis());
        }
    });
    tx
}
