//! PNG in / out for pixmaps (premultiplied ↔ straight alpha).
use anyhow::{Context, Result};
use resvg::tiny_skia::{IntSize, Pixmap};
use std::path::Path;

/// Encodes a pixmap as PNG (fast compression: import speed matters more than a few KB).
pub fn encode(pm: &Pixmap, opaque: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, pm.width(), pm.height());
        enc.set_color(if opaque { png::ColorType::Rgb } else { png::ColorType::Rgba });
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut w = enc.write_header()?;
        if opaque {
            let rgb: Vec<u8> = pm.data().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            w.write_image_data(&rgb)?;
        } else {
            w.write_image_data(&crate::media::unpremultiply(pm))?;
        }
    }
    Ok(out)
}

pub fn save(pm: &Pixmap, path: &Path, opaque: bool) -> Result<()> {
    let bytes = encode(pm, opaque)?;
    evj_core::io::write_atomic(path, &bytes).with_context(|| format!("write {}", path.display()))
}

/// Decodes a PNG into a premultiplied pixmap.
pub fn decode(bytes: &[u8]) -> Result<Pixmap> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info()?;
    let (w, h) = (r.info().width, r.info().height);
    anyhow::ensure!(w > 0 && h > 0 && w <= 16384 && h <= 16384, "bad image size {w}×{h}");
    let mut buf = vec![0; r.output_buffer_size().context("image too large")?];
    let info = r.next_frame(&mut buf)?;
    let data = &buf[..info.buffer_size()];
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(data),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().for_each(|p| rgba.extend_from_slice(&[p[0], p[1], p[2], 255])),
        png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().for_each(|p| rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]])),
        png::ColorType::Grayscale => data.iter().for_each(|&g| rgba.extend_from_slice(&[g, g, g, 255])),
        png::ColorType::Indexed => anyhow::bail!("indexed PNG not expanded"),
    }
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    Pixmap::from_vec(rgba, IntSize::from_wh(w, h).context("size")?).context("pixmap")
}
