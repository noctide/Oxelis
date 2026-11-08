//! Windows.Media.Ocr (the OCR that ships with Windows): no model files, no extra memory to load.
//! Measured on the sample set: fast (tens to hundreds of ms) and good for English UI text,
//! weak on code symbols and on Chinese (docs/design.md, section 21).
use crate::ocr::{downscale, merge_languages, upscale, Word};
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

fn err<E: std::fmt::Display>(what: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// Recognizes `bgra` (tightly packed, `w * h * 4` bytes). `lang` is a BCP-47 tag such as
/// "en-US" or "zh-Hans-CN"; `None` uses the languages of the user profile.
/// Word boxes are returned in the coordinates of the input image.
pub fn recognize(bgra: &[u8], w: usize, h: usize, lang: Option<&str>) -> Result<Vec<Word>, String> {
    unsafe {
        // The worker thread has no COM apartment yet. "Already initialized" is fine.
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    let engine = match lang {
        Some(tag) => {
            let language = Language::CreateLanguage(&HSTRING::from(tag)).map_err(err("invalid language tag"))?;
            OcrEngine::TryCreateFromLanguage(&language)
                .map_err(|e| format!("no OCR engine for '{tag}' (is the language pack installed?): {e}"))?
        }
        None => OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|e| format!("no OCR engine for the user's languages (install an OCR language pack): {e}"))?,
    };

    // The engine refuses images above a maximum side length; shrink by an integer factor if needed.
    // Small selections go the other way: a line of code or a tooltip is a few dozen pixels high and
    // the engine returns nothing for it until it is enlarged (measured: 0 words at 1x, a clean read
    // at 2x-3x).
    let max = OcrEngine::MaxImageDimension().map_err(err("MaxImageDimension"))? as usize;
    let down = w.max(h).div_ceil(max.max(1)).max(1);
    let up = if down > 1 { 1 } else { enlargement(w, h) };
    let mut words = read(&engine, bgra, w, h, down, up)?;
    if words.is_empty() && up < 3 && enlargement_fits(w, h, 3) {
        words = read(&engine, bgra, w, h, down, 3)?;
    } else if down == 1 && up == 1 {
        // Ordinary screen text (UI labels, code) has words 9-14 px high and the engine reads it
        // best at about twice that: it keeps the shortcuts ("Ctrl+Shift+N") and the `"--short"`
        // that the first pass drops or garbles. The second pass leads; words only the first pass
        // found are added.
        let typical = typical_height(&words);
        let f = if typical <= 7.0 { 3 } else { 2 };
        if typical < 20.0 && enlargement_fits(w, h, f) {
            let second = read(&engine, bgra, w, h, down, f)?;
            if second.len() * 10 >= words.len() * 8 {
                words = merge_passes(second, words);
            }
        }
    }
    Ok(words)
}

fn typical_height(words: &[Word]) -> f32 {
    let mut hs: Vec<f32> = words.iter().map(|w| w.h).collect();
    hs.sort_by(|a, b| a.total_cmp(b));
    hs.get(hs.len() / 2).copied().unwrap_or(f32::MAX)
}

/// Score of a word the two passes read differently, and of one that only one pass found. The
/// engine gives no confidence of its own; these are what a disagreement between the passes is
/// worth (below `ocr::DOUBTFUL`, so the panel marks them).
const DISAGREE: f32 = 0.7;
const ALONE: f32 = 0.8;

/// The letters and digits of a word, lower case: what two readings are compared by.
fn core(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// `lead` plus the words of `extra` that sit on no word of `lead`. A word of `lead` that the
/// other pass read as something else is doubtful, and so is one that only `extra` found.
fn merge_passes(mut lead: Vec<Word>, extra: Vec<Word>) -> Vec<Word> {
    let hits = |a: &Word, b: &Word| {
        let ix = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
        let iy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
        ix > 0.0 && iy > 0.0 && ix * iy > 0.2 * (a.w * a.h).min(b.w * b.h)
    };
    for l in lead.iter_mut() {
        let lc = core(&l.text);
        let differs = extra.iter().any(|e| {
            let ec = core(&e.text);
            hits(l, e) && !ec.is_empty() && !lc.is_empty() && !lc.contains(&ec) && !ec.contains(&lc)
        });
        if differs {
            l.score = l.score.min(DISAGREE);
        }
    }
    let add: Vec<Word> = extra.into_iter().filter(|e| !lead.iter().any(|l| hits(l, e))).map(|mut e| {
        e.score = e.score.min(ALONE);
        e
    }).collect();
    lead.extend(add);
    lead
}

/// Pixels the enlarged image may have at most (keeps the session's memory bounded).
const ENLARGED_PIXELS: usize = 6_000_000;

fn enlargement_fits(w: usize, h: usize, f: usize) -> bool {
    w * h * f * f <= ENLARGED_PIXELS
}

/// How much to enlarge an image so that its short side reaches about 100 px; 1 for anything that
/// is already big enough (a screenful reads best untouched).
fn enlargement(w: usize, h: usize) -> usize {
    let short = w.min(h).max(1);
    let mut f = 100usize.div_ceil(short).clamp(1, 4);
    while f > 1 && !enlargement_fits(w, h, f) {
        f -= 1;
    }
    f
}

fn read(engine: &OcrEngine, bgra: &[u8], w: usize, h: usize, down: usize, up: usize) -> Result<Vec<Word>, String> {
    let (pixels, sw, sh) = if up > 1 { upscale(bgra, w, h, up) } else { downscale(bgra, w, h, down) };

    let writer = DataWriter::new().map_err(err("DataWriter"))?;
    writer.WriteBytes(&pixels).map_err(err("WriteBytes"))?;
    let buffer = writer.DetachBuffer().map_err(err("DetachBuffer"))?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        sw as i32,
        sh as i32,
        BitmapAlphaMode::Ignore,
    )
    .map_err(err("SoftwareBitmap"))?;

    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(err("RecognizeAsync"))?
        .join()
        .map_err(err("recognition"))?;

    let scale = down as f32 / up as f32;
    let mut words = Vec::new();
    for line in result.Lines().map_err(err("Lines"))? {
        for word in line.Words().map_err(err("Words"))? {
            let r = word.BoundingRect().map_err(err("BoundingRect"))?;
            words.push(Word {
                text: word.Text().map_err(err("Text"))?.to_string(),
                x: r.X * scale,
                y: r.Y * scale,
                w: r.Width * scale,
                h: r.Height * scale,
                score: 1.0,
            });
        }
    }
    Ok(words)
}

/// The BCP-47 tags of the OCR languages installed in Windows.
pub fn installed_languages() -> Result<Vec<String>, String> {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let list = OcrEngine::AvailableRecognizerLanguages().map_err(err("AvailableRecognizerLanguages"))?;
    Ok(list.into_iter().filter_map(|l| l.LanguageTag().ok().map(|t| t.to_string())).collect())
}

/// Entry point used by the overlay.
/// - `None` or "auto": run the English and the Chinese engine and merge them, because an engine
///   reads only its own language (see `merge_languages`). If one language pack is missing, the
///   other engine's result is used.
/// - "profile": the engine for the user's Windows profile languages.
/// - any other value: that BCP-47 tag only, e.g. "en-US" or "zh-Hans-CN".
pub fn recognize_for(bgra: &[u8], w: usize, h: usize, lang: Option<&str>) -> Result<Vec<Word>, String> {
    match lang {
        None | Some("auto") => recognize_auto(bgra, w, h),
        Some("profile") => recognize(bgra, w, h, None),
        Some(tag) => recognize(bgra, w, h, Some(tag)),
    }
}

fn recognize_auto(bgra: &[u8], w: usize, h: usize) -> Result<Vec<Word>, String> {
    let en = recognize(bgra, w, h, Some("en-US"));
    let zh = recognize(bgra, w, h, Some("zh-Hans-CN"));
    match (en, zh) {
        (Ok(en), Ok(zh)) => Ok(merge_languages(en, zh)),
        (Ok(only), Err(e)) => {
            eprintln!("note: Chinese OCR unavailable, English only ({e})");
            Ok(only)
        }
        (Err(e), Ok(only)) => {
            eprintln!("note: English OCR unavailable, Chinese only ({e})");
            Ok(only)
        }
        (Err(e), Err(_)) => recognize(bgra, w, h, None).map_err(|_| e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_selections_are_enlarged_big_ones_are_not() {
        assert_eq!(enlargement(170, 34), 3); // one line of code
        assert_eq!(enlargement(160, 40), 3);
        assert_eq!(enlargement(20, 10), 4); // capped
        assert_eq!(enlargement(348, 749), 1);
        assert_eq!(enlargement(1186, 171), 1);
        assert_eq!(enlargement(1920, 1080), 1);
    }

    #[test]
    fn second_pass_leads_and_the_first_fills_gaps() {
        let w = |t: &str, x: f32| Word { text: t.into(), x, y: 0.0, w: 40.0, h: 10.0, score: 1.0 };
        let merged = merge_passes(vec![w("Ctrl+Shift+N", 100.0)], vec![w("Ctrl", 102.0), w("hello", 0.0)]);
        let texts: Vec<&str> = merged.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(texts, ["Ctrl+Shift+N", "hello"]);
        // "Ctrl" inside "Ctrl+Shift+N" is no disagreement; "hello" alone is doubtful
        assert_eq!(merged[0].score, 1.0);
        assert_eq!(merged[1].score, ALONE);
        let merged = merge_passes(vec![w("rnodel", 0.0)], vec![w("model", 1.0)]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].score, DISAGREE);
    }

    #[test]
    fn enlargement_respects_the_pixel_budget() {
        // a thin but very long strip: short side small, long side huge
        let f = enlargement(4000, 30);
        assert!(4000 * 30 * f * f <= ENLARGED_PIXELS, "f = {f}");
        assert!(f >= 1);
    }
}
