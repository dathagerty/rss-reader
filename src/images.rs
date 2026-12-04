//! Prepare images for e-ink readers: small, grayscale, JPEG.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageReader, Limits};

/// Widest image worth sending to a 480-pixel-wide screen.
pub const MAX_WIDTH: u32 = 480;
/// Anything smaller in either dimension is a tracking pixel or a spacer.
const MIN_SIDE: u32 = 24;
const JPEG_QUALITY: u8 = 75;

/// Shrink (never enlarge) to at most [`MAX_WIDTH`] wide, convert to
/// grayscale, and encode as JPEG. `None` for undecodable or tiny images.
pub fn for_eink(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    if img.width() < MIN_SIDE || img.height() < MIN_SIDE {
        return None;
    }
    let img = if img.width() > MAX_WIDTH {
        let height =
            (u64::from(img.height()) * u64::from(MAX_WIDTH) / u64::from(img.width())).max(1);
        img.resize_exact(MAX_WIDTH, height as u32, FilterType::Triangle)
    } else {
        img
    };
    let gray = img.to_luma8();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&gray)
        .ok()?;
    Some(out)
}
