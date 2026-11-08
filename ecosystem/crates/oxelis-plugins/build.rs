// The manager window uses native controls; the manifest asks Windows for the current look
// (common controls version 6). Only the manager gets it, and only for the MSVC linker.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=oxelis-plugins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=oxelis-plugins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
