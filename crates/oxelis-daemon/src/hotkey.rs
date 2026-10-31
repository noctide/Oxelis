//! Hotkey spec parsing: "ctrl+shift+x", "f8", "printscreen", "win+shift+s".
//!
//! Kept free of Win32 types so it can be unit-tested anywhere. The modifier values match the
//! Win32 `MOD_*` constants used by `RegisterHotKey`.

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub vk: u32,
}

fn key_code(name: &str) -> Option<u32> {
    let b = name.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() {
        return Some(b[0].to_ascii_uppercase() as u32); // VK_A..VK_Z and VK_0..VK_9 equal ASCII
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x6F + n); // VK_F1 = 0x70
        }
    }
    match name {
        "printscreen" | "prtsc" | "snapshot" => Some(0x2C),
        "pause" => Some(0x13),
        "scrolllock" => Some(0x91),
        "space" => Some(0x20),
        _ => None,
    }
}

pub fn parse(spec: &str) -> Result<Hotkey, String> {
    let spec = spec.trim().to_ascii_lowercase();
    if spec.is_empty() {
        return Err("empty hotkey".into());
    }
    let parts: Vec<&str> = spec.split('+').map(str::trim).collect();
    let (key, mods) = parts.split_last().expect("split never yields an empty list");
    let vk = key_code(key).ok_or_else(|| format!("unknown key '{key}'"))?;
    let mut modifiers = 0;
    for m in mods {
        let bit = match *m {
            "ctrl" | "control" => MOD_CONTROL,
            "alt" => MOD_ALT,
            "shift" => MOD_SHIFT,
            "win" | "meta" | "super" => MOD_WIN,
            other => return Err(format!("unknown modifier '{other}'")),
        };
        if modifiers & bit != 0 {
            return Err(format!("modifier '{m}' given twice"));
        }
        modifiers |= bit;
    }
    Ok(Hotkey { modifiers, vk })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_letter_combo() {
        assert_eq!(parse("ctrl+shift+x"), Ok(Hotkey { modifiers: MOD_CONTROL | MOD_SHIFT, vk: 0x58 }));
    }

    #[test]
    fn is_case_and_space_insensitive() {
        assert_eq!(parse(" Ctrl + Shift + X "), parse("ctrl+shift+x"));
    }

    #[test]
    fn parses_single_keys() {
        assert_eq!(parse("f8"), Ok(Hotkey { modifiers: 0, vk: 0x77 }));
        assert_eq!(parse("printscreen"), Ok(Hotkey { modifiers: 0, vk: 0x2C }));
        assert_eq!(parse("f1").unwrap().vk, 0x70);
        assert_eq!(parse("f24").unwrap().vk, 0x87);
    }

    #[test]
    fn parses_win_and_digits() {
        assert_eq!(parse("win+shift+7"), Ok(Hotkey { modifiers: MOD_WIN | MOD_SHIFT, vk: 0x37 }));
    }

    #[test]
    fn rejects_bad_specs() {
        assert!(parse("").is_err());
        assert!(parse("ctrl+").is_err());
        assert!(parse("ctrl+shift").is_err()); // modifier as the key
        assert!(parse("hyper+x").is_err());
        assert!(parse("ctrl+ctrl+x").is_err());
        assert!(parse("f25").is_err());
        assert!(parse("f0").is_err());
    }
}
