//! On-demand worker process. It receives the frozen frame captured by the daemon and provides the
//! selection overlay and editor, text recognition (the system OCR) and the pinned-picture host.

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
mod chrome;
#[cfg_attr(not(windows), allow(dead_code))]
mod icons;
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
pub mod capture;
#[cfg_attr(not(windows), allow(dead_code))]
mod ext;
#[cfg(any(windows, test))]
mod extensions;
#[cfg_attr(not(windows), allow(dead_code))]
mod pinreq;

#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::run;
