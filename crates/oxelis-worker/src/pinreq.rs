//! The request a running pin host accepts from another `--pin` run (see `win/pin.rs`).

use std::path::Path;

/// What the host accepts: a file the overlay wrote into the temporary folder, and a position.
pub fn parse_request(text: &str, temp: &Path) -> Option<(std::path::PathBuf, i32, i32)> {
    let mut it = text.split('\n');
    let file = std::path::PathBuf::from(it.next()?);
    let (x, y) = (it.next()?.trim().parse().ok()?, it.next()?.trim().parse().ok()?);
    let name = file.file_name()?.to_str()?;
    (file.parent()? == temp && name.starts_with("oxelis-pin-") && name.ends_with(".raw")).then_some((file, x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_only_accepts_pin_files_from_the_temporary_folder() {
        let t = Path::new("/tmp");
        assert_eq!(parse_request("/tmp/oxelis-pin-1-2.raw\n10\n-20", t), Some(("/tmp/oxelis-pin-1-2.raw".into(), 10, -20)));
        for bad in ["/etc/passwd\n1\n2", "/tmp/other.raw\n1\n2", "/tmp/sub/oxelis-pin-1.raw\n1\n2", "/tmp/oxelis-pin-1.raw\n1", "/tmp/oxelis-pin-1.raw\na\nb", "/tmp/oxelis-pin-1.txt\n1\n2", "/tmp/../etc/oxelis-pin-1.raw\n1\n2"] {
            assert_eq!(parse_request(bad, t), None, "{bad}");
        }
    }
}
