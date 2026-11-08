//! The plugin host of Oxelis. The app itself is a container: capture, layout, panels. Everything
//! else (translation engines, OCR engines, extra buttons) comes from plugins written in
//! JavaScript, one sandboxed QuickJS runtime each. See docs/design.md section 30.

pub mod appconfig;
pub mod apply;
pub mod browse;
pub mod catalog;
pub mod form;
pub mod manifest;
pub mod protocol;
pub mod readme;
pub mod ml;
pub mod runtime;
pub mod source;
pub mod state;
pub mod store;

pub use manifest::{Credit, LanguagePack, Manifest, OcrPack, Permissions, SettingDef, SettingKind, Trust};
pub use runtime::{https_host, request_host, Limits, Plugin, PluginEngine, Registration};
pub use state::{fingerprint, install_protector, read_settings, unsaved_keys, write_settings, Activation, Protector, State};
pub use store::{language_packs, ocr_packs, scan, Found, LanguageFiles, OcrFiles};
