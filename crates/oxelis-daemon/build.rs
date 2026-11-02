//! Stamps the build with the short git commit, so that a tester can always tell which build is
//! running (the tray tooltip and the plugin manager title show it).
fn main() {
    let hash = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "dev".to_string());
    println!("cargo:rustc-env=OXELIS_BUILD={hash}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=build.rs");
    embed_icon();
}

/// Puts the mark into the program file (what Explorer and the tray show). Only the MinGW build can
/// do it here, with `windres`; elsewhere the program simply has no icon of its own.
fn embed_icon() {
    let target = std::env::var("TARGET").unwrap_or_default();
    println!("cargo:rerun-if-changed=../../assets/brand/oxelis.ico");
    println!("cargo:rerun-if-changed=../../assets/brand/oxelis.rc");
    if !target.ends_with("windows-gnu") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default()).join("oxelis-icon.o");
    let tool = if target.starts_with("x86_64") { "x86_64-w64-mingw32-windres" } else { "windres" };
    let status = std::process::Command::new(tool)
        .current_dir("../../assets/brand")
        .args(["-O", "coff", "-i", "oxelis.rc", "-o"])
        .arg(&out)
        .status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
        _ => println!("cargo:warning=windres failed: the program is built without its icon"),
    }
}
