//! Windows.Media.Ocr (the OCR that ships with Windows): no model files, no extra memory to load.
//! Measured on the sample set: fast (tens to hundreds of ms) and good for English UI text,
//! weak on code symbols and on Chinese (docs/design.md, section 21).
use crate::ocr::{downscale, merge_languages, Word};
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
    let max = OcrEngine::MaxImageDimension().map_err(err("MaxImageDimension"))? as usize;
    let factor = w.max(h).div_ceil(max.max(1)).max(1);
    let (pixels, sw, sh) = downscale(bgra, w, h, factor);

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

    let scale = factor as f32;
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
