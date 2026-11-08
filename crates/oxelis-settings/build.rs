fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    embed_icon();
}

include!("../../assets/brand/icon_res.rs");
