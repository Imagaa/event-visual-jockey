//! Still images through the `image` crate (PNG, JPEG, BMP, GIF, TIFF, WebP) → top-down BGRA,
//! the same code on Windows and macOS.
use anyhow::{Context, Result, ensure};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::path::Path;

pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp", "jfif"];

pub fn is_image(path: &Path) -> bool {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.as_str()))
}

/// Decodes an image, applies its EXIF orientation (all eight, mirrored ones included) and scales
/// it down so the long side is at most `max_side`. Tight BGRA, straight alpha (as WIC's
/// 32bppBGRA was); 16-bit, grayscale and palette images come out as 8-bit BGRA.
pub fn load_image(path: &Path, max_side: u32) -> Result<(u32, u32, Vec<u8>)> {
    let cannot = || format!("cannot decode image {}", path.display());
    // By content, not extension: a PNG saved as .jpg still opens.
    let reader = ImageReader::open(path).with_context(cannot)?.with_guessed_format().with_context(cannot)?;
    let mut decoder = reader.into_decoder().with_context(cannot)?;
    // A broken EXIF block must not lose the picture: shown as stored then.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let img = DynamicImage::from_decoder(decoder).with_context(cannot)?;
    let (w, h) = (img.width(), img.height());
    ensure!(w > 0 && h > 0, "empty image");
    // Scale before converting and turning: a 50 MP photo shrinks in its own pixel format with
    // integer area averaging (no full-size RGBA copy, no float buffer), then is converted.
    let img = if w.max(h) > max_side {
        let k = max_side as f64 / w.max(h) as f64;
        let (sw, sh) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
        img.thumbnail_exact(sw, sh)
    } else {
        img
    };
    let rgba = img.into_rgba8();
    let rgba = if orientation == Orientation::NoTransforms {
        rgba
    } else {
        let mut img = DynamicImage::ImageRgba8(rgba);
        img.apply_orientation(orientation);
        img.into_rgba8()
    };
    let (w, h) = rgba.dimensions();
    let mut px = rgba.into_raw();
    for p in px.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Ok((w, h, px))
}
