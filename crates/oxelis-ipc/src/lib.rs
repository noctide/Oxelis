//! Shared wire formats. Deliberately dependency-free: the resident daemon links this.
//!
//! A captured frame travels from the daemon to a worker through a named shared-memory
//! section (never through a file): `[FrameHeader (44 bytes)][pixels]`.

pub mod config;

use std::fmt;

/// ASCII "OXFR", little-endian.
pub const FRAME_MAGIC: u32 = 0x5246_584F;
pub const FRAME_VERSION: u16 = 1;
pub const HEADER_LEN: usize = 44;

/// Pixel layout of the frame body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum PixelFormat {
    /// 8-bit B, G, R, A; rows top-down; `stride` bytes per row.
    Bgra8TopDown = 1,
}

impl PixelFormat {
    fn from_u16(v: u16) -> Option<Self> {
        match v {
            1 => Some(Self::Bgra8TopDown),
            _ => None,
        }
    }
}

/// Describes one frozen screen capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    /// Top-left of the capture on the virtual desktop, in physical pixels (may be negative).
    pub origin_x: i32,
    pub origin_y: i32,
    /// Wall-clock time of capture, milliseconds since the Unix epoch.
    pub captured_at_unix_ms: u64,
    /// Number of pixel bytes that follow the header.
    pub pixel_len: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    TooShort { have: usize },
    BadMagic(u32),
    UnsupportedVersion(u16),
    UnsupportedFormat(u16),
    Inconsistent(&'static str),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { have } => write!(f, "frame buffer too short ({have} bytes)"),
            Self::BadMagic(m) => write!(f, "bad frame magic {m:#010x}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported frame version {v}"),
            Self::UnsupportedFormat(v) => write!(f, "unsupported pixel format {v}"),
            Self::Inconsistent(why) => write!(f, "inconsistent frame header: {why}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl FrameHeader {
    /// Expected pixel byte count for the declared geometry.
    pub fn expected_pixel_len(&self) -> u64 {
        self.stride as u64 * self.height as u64
    }

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[0..4].copy_from_slice(&FRAME_MAGIC.to_le_bytes());
        b[4..6].copy_from_slice(&FRAME_VERSION.to_le_bytes());
        b[6..8].copy_from_slice(&(self.format as u16).to_le_bytes());
        b[8..12].copy_from_slice(&self.width.to_le_bytes());
        b[12..16].copy_from_slice(&self.height.to_le_bytes());
        b[16..20].copy_from_slice(&self.stride.to_le_bytes());
        b[20..24].copy_from_slice(&self.origin_x.to_le_bytes());
        b[24..28].copy_from_slice(&self.origin_y.to_le_bytes());
        b[28..36].copy_from_slice(&self.captured_at_unix_ms.to_le_bytes());
        b[36..44].copy_from_slice(&self.pixel_len.to_le_bytes());
        b
    }

    /// Total bytes of the shared section: header plus pixels.
    pub fn total_len(&self) -> u64 {
        HEADER_LEN as u64 + self.pixel_len
    }

    /// Validates the fixed 44-byte prefix only. A reader that has just opened the shared
    /// section uses this first to learn how long the whole section is.
    pub fn decode_header(buf: &[u8]) -> Result<Self, FrameError> {
        if buf.len() < HEADER_LEN {
            return Err(FrameError::TooShort { have: buf.len() });
        }
        let u32_at = |i: usize| u32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
        let i32_at = |i: usize| i32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
        let u64_at = |i: usize| u64::from_le_bytes(buf[i..i + 8].try_into().unwrap());
        let u16_at = |i: usize| u16::from_le_bytes(buf[i..i + 2].try_into().unwrap());

        let magic = u32_at(0);
        if magic != FRAME_MAGIC {
            return Err(FrameError::BadMagic(magic));
        }
        let version = u16_at(4);
        if version != FRAME_VERSION {
            return Err(FrameError::UnsupportedVersion(version));
        }
        let fmt_raw = u16_at(6);
        let format = PixelFormat::from_u16(fmt_raw).ok_or(FrameError::UnsupportedFormat(fmt_raw))?;
        let h = Self {
            format,
            width: u32_at(8),
            height: u32_at(12),
            stride: u32_at(16),
            origin_x: i32_at(20),
            origin_y: i32_at(24),
            captured_at_unix_ms: u64_at(28),
            pixel_len: u64_at(36),
        };
        if h.width == 0 || h.height == 0 {
            return Err(FrameError::Inconsistent("zero-sized frame"));
        }
        if (h.stride as u64) < h.width as u64 * 4 {
            return Err(FrameError::Inconsistent("stride smaller than one row"));
        }
        if h.pixel_len != h.expected_pixel_len() {
            return Err(FrameError::Inconsistent("pixel_len does not match stride * height"));
        }
        Ok(h)
    }

    /// Validates a complete buffer: header plus exactly `pixel_len` pixel bytes.
    pub fn decode(buf: &[u8]) -> Result<Self, FrameError> {
        let h = Self::decode_header(buf)?;
        if buf.len() as u64 != h.total_len() {
            return Err(FrameError::Inconsistent("buffer length does not match header"));
        }
        Ok(h)
    }
}

/// Name of the shared-memory section carrying one frame. `Local\` keeps it per-session.
pub fn frame_mapping_name(pid: u32, seq: u32) -> String {
    format!("Local\\oxelis-frame-{pid}-{seq}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FrameHeader {
        FrameHeader {
            format: PixelFormat::Bgra8TopDown,
            width: 5,
            height: 3,
            stride: 20,
            origin_x: -1920,
            origin_y: 0,
            captured_at_unix_ms: 1_700_000_000_123,
            pixel_len: 60,
        }
    }

    fn with_pixels(h: &FrameHeader) -> Vec<u8> {
        let mut v = h.encode().to_vec();
        v.resize(v.len() + h.pixel_len as usize, 0xAB);
        v
    }

    #[test]
    fn roundtrip_keeps_negative_origin() {
        let h = sample();
        assert_eq!(FrameHeader::decode(&with_pixels(&h)).unwrap(), h);
    }

    #[test]
    fn header_is_exactly_44_bytes() {
        assert_eq!(sample().encode().len(), HEADER_LEN);
    }

    #[test]
    fn rejects_short_buffer() {
        assert_eq!(FrameHeader::decode(&[0u8; 10]), Err(FrameError::TooShort { have: 10 }));
    }

    #[test]
    fn rejects_bad_magic() {
        let mut b = with_pixels(&sample());
        b[0] = 0;
        assert!(matches!(FrameHeader::decode(&b), Err(FrameError::BadMagic(_))));
    }

    #[test]
    fn rejects_unknown_format_and_version() {
        let mut b = with_pixels(&sample());
        b[6] = 9;
        assert_eq!(FrameHeader::decode(&b), Err(FrameError::UnsupportedFormat(9)));
        let mut b = with_pixels(&sample());
        b[4] = 7;
        assert_eq!(FrameHeader::decode(&b), Err(FrameError::UnsupportedVersion(7)));
    }

    #[test]
    fn rejects_pixel_len_mismatch() {
        let mut h = sample();
        h.pixel_len = 59;
        assert!(matches!(
            FrameHeader::decode(&with_pixels(&h)),
            Err(FrameError::Inconsistent(_))
        ));
    }

    #[test]
    fn rejects_truncated_body() {
        let b = with_pixels(&sample());
        assert!(matches!(
            FrameHeader::decode(&b[..b.len() - 1]),
            Err(FrameError::Inconsistent(_))
        ));
    }

    #[test]
    fn rejects_stride_smaller_than_row() {
        let mut h = sample();
        h.stride = 12;
        h.pixel_len = 36;
        assert!(matches!(
            FrameHeader::decode(&with_pixels(&h)),
            Err(FrameError::Inconsistent(_))
        ));
    }

    #[test]
    fn header_prefix_decodes_without_pixels() {
        let h = sample();
        assert_eq!(FrameHeader::decode_header(&h.encode()).unwrap(), h);
        assert_eq!(h.total_len(), 44 + 60);
    }

    #[test]
    fn mapping_name_is_session_local() {
        assert_eq!(frame_mapping_name(42, 7), "Local\\oxelis-frame-42-7");
    }
}
