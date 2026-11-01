//! The plugin host of Oxelis. The app itself is a container: capture, layout, panels. Everything
//! else (translation engines, OCR engines, extra buttons) comes from plugins written in
//! JavaScript, one sandboxed QuickJS runtime each. See docs/design.md section 30.

pub mod manifest;
pub mod runtime;
pub mod state;
pub mod store;

pub use manifest::{Manifest, Permissions, Trust};
pub use runtime::{https_host, Limits, Plugin, PluginEngine, Registration};
pub use state::{fingerprint, read_settings, write_settings, Activation, State};
pub use store::{scan, Found};
