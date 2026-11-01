//! On-demand worker. Today it only proves the hand-off: it opens the frozen frame the daemon
//! captured, and writes it to a BMP so a human can check that transient UI (e.g. a browser
//! menu) survived the capture. OCR, translation and the overlay UI will live here later.

#[cfg(any(windows, test))]
mod bmp;
#[cfg(any(windows, test))]
mod png;
#[cfg_attr(not(windows), allow(dead_code))]
mod ocr;
#[cfg_attr(not(windows), allow(dead_code))]
mod annot;
#[cfg_attr(not(windows), allow(dead_code))]
mod handles;
#[cfg_attr(not(windows), allow(dead_code))]
mod pick;
#[cfg_attr(not(windows), allow(dead_code))]
mod picker;
#[cfg_attr(not(windows), allow(dead_code))]
mod raster;
#[cfg_attr(not(windows), allow(dead_code))]
mod select;
#[cfg_attr(not(windows), allow(dead_code))]
mod shapes;
#[cfg_attr(not(windows), allow(dead_code))]
mod snap;
#[cfg_attr(not(windows), allow(dead_code))]
mod toolbar;
#[cfg_attr(not(windows), allow(dead_code))]
mod uiext;
#[cfg_attr(not(windows), allow(dead_code))]
mod mcp;
#[cfg_attr(not(windows), allow(dead_code))]
mod pinreq;

#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    std::process::exit(win::run());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("oxelis-worker currently supports Windows only");
    std::process::exit(1);
}
