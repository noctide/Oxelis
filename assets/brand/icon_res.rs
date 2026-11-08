// Shared by the build scripts of the three programs (`include!`). Turns oxelis.ico into a Win32
// .res file by hand (RT_ICON per image plus one RT_GROUP_ICON, id 1), so an MSVC build needs no
// resource compiler and no crate. The linker takes the .res as it is.

fn dword(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    dword(out, data.len() as u32);
    dword(out, 32);
    out.extend_from_slice(&[0xFF, 0xFF]);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&[0xFF, 0xFF]);
    out.extend_from_slice(&id.to_le_bytes());
    dword(out, 0); // data version
    out.extend_from_slice(&0x0030u16.to_le_bytes()); // memory flags
    out.extend_from_slice(&0u16.to_le_bytes()); // language: neutral
    dword(out, 0); // version
    dword(out, 0); // characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn ico_to_res(ico: &[u8]) -> Option<Vec<u8>> {
    let u16_at = |o: usize| ico.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| ico.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = u16_at(4)? as usize;
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]); // the mandatory empty first entry
    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&(count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + 16 * i;
        let size = u32_at(e + 8)? as usize;
        let offset = u32_at(e + 12)? as usize;
        resource(&mut res, 3, i as u16 + 1, ico.get(offset..offset + size)?);
        group.extend_from_slice(ico.get(e..e + 12)?); // width .. bytes-in-resource
        group.extend_from_slice(&(i as u16 + 1).to_le_bytes());
    }
    resource(&mut res, 14, 1, &group);
    Some(res)
}

/// Puts the mark into the program file (what Explorer, the taskbar and the tray show). MSVC: the
/// .res above. MinGW: `windres`. Another target gets no icon of its own.
fn embed_icon() {
    let target = std::env::var("TARGET").unwrap_or_default();
    let brand = std::path::Path::new("../../assets/brand");
    println!("cargo:rerun-if-changed=../../assets/brand/oxelis.ico");
    println!("cargo:rerun-if-changed=../../assets/brand/oxelis.rc");
    println!("cargo:rerun-if-changed=../../assets/brand/icon_res.rs");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    if target.ends_with("windows-msvc") {
        let res = std::fs::read(brand.join("oxelis.ico")).ok().and_then(|ico| ico_to_res(&ico));
        let path = out_dir.join("oxelis-icon.res");
        match res {
            Some(bytes) if std::fs::write(&path, &bytes).is_ok() => {
                println!("cargo:rustc-link-arg-bins={}", path.display())
            }
            _ => println!("cargo:warning=oxelis.ico unreadable: the program is built without its icon"),
        }
    } else if target.ends_with("windows-gnu") {
        let out = out_dir.join("oxelis-icon.o");
        let tool = if target.starts_with("x86_64") { "x86_64-w64-mingw32-windres" } else { "windres" };
        let status = std::process::Command::new(tool)
            .current_dir(brand)
            .args(["-O", "coff", "-i", "oxelis.rc", "-o"])
            .arg(&out)
            .status();
        match status {
            Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
            _ => println!("cargo:warning=windres failed: the program is built without its icon"),
        }
    }
}
