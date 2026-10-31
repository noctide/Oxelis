//! Minimal 32-bit top-down BMP writer, used to dump a frozen frame for inspection.
use oxelis_ipc::FrameHeader;
use std::io::{self, Write};

const FILE_HEADER_LEN: u32 = 14;
const INFO_HEADER_LEN: u32 = 40;

/// Writes `pixels` (BGRA, rows top-down, `header.stride` bytes per row) as a BMP.
pub fn write_bmp<W: Write>(mut out: W, header: &FrameHeader, pixels: &[u8]) -> io::Result<()> {
    let row = header.width as usize * 4;
    let image_size = row as u32 * header.height;
    let offset = FILE_HEADER_LEN + INFO_HEADER_LEN;

    out.write_all(b"BM")?;
    out.write_all(&(offset + image_size).to_le_bytes())?;
    out.write_all(&[0u8; 4])?; // reserved
    out.write_all(&offset.to_le_bytes())?;

    out.write_all(&INFO_HEADER_LEN.to_le_bytes())?;
    out.write_all(&(header.width as i32).to_le_bytes())?;
    out.write_all(&(-(header.height as i32)).to_le_bytes())?; // negative = top-down
    out.write_all(&1u16.to_le_bytes())?; // planes
    out.write_all(&32u16.to_le_bytes())?; // bits per pixel
    out.write_all(&0u32.to_le_bytes())?; // BI_RGB
    out.write_all(&image_size.to_le_bytes())?;
    out.write_all(&[0u8; 16])?; // resolution + palette fields

    for y in 0..header.height as usize {
        let start = y * header.stride as usize;
        out.write_all(&pixels[start..start + row])?; // drop any row padding
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxelis_ipc::PixelFormat;

    fn header(w: u32, h: u32, stride: u32) -> FrameHeader {
        FrameHeader {
            format: PixelFormat::Bgra8TopDown,
            width: w,
            height: h,
            stride,
            origin_x: 0,
            origin_y: 0,
            captured_at_unix_ms: 0,
            pixel_len: stride as u64 * h as u64,
        }
    }

    #[test]
    fn writes_valid_headers() {
        let h = header(3, 2, 12);
        let px = vec![7u8; 24];
        let mut out = Vec::new();
        write_bmp(&mut out, &h, &px).unwrap();
        assert_eq!(&out[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(out[2..6].try_into().unwrap()), 54 + 24);
        assert_eq!(u32::from_le_bytes(out[10..14].try_into().unwrap()), 54);
        assert_eq!(i32::from_le_bytes(out[18..22].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(out[22..26].try_into().unwrap()), -2);
        assert_eq!(u16::from_le_bytes(out[28..30].try_into().unwrap()), 32);
        assert_eq!(out.len(), 54 + 24);
    }

    #[test]
    fn strips_row_padding() {
        // stride 16 but only 3 pixels (12 bytes) per row are image data
        let h = header(3, 2, 16);
        let mut px = vec![0u8; 32];
        px[0..12].fill(1);
        px[12..16].fill(0xEE); // padding that must not appear
        px[16..28].fill(2);
        px[28..32].fill(0xEE);
        let mut out = Vec::new();
        write_bmp(&mut out, &h, &px).unwrap();
        assert_eq!(out.len(), 54 + 24);
        assert!(out[54..66].iter().all(|&b| b == 1));
        assert!(out[66..78].iter().all(|&b| b == 2));
    }
}
