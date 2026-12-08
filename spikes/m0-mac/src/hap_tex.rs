//! HAP frames as BC textures (BC1 / BC3), padded to multiples of 4.
use crate::blit::BlitKind;
use crate::gpu::Gpu;
use crate::hap::{HapFormat, HapReader};
use anyhow::{Result, ensure};
use std::path::Path;

/// BC textures are made of 4×4 blocks: round both sides up.
pub fn bc_size(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(4) * 4, h.div_ceil(4) * 4)
}

/// Visible part of a padded BC texture, as a UV scale.
pub fn uv_scale(w: u32, h: u32) -> [f32; 2] {
    let (bw, bh) = bc_size(w, h);
    [w as f32 / bw as f32, h as f32 / bh as f32]
}

pub fn texture_format(f: HapFormat) -> wgpu::TextureFormat {
    match f {
        HapFormat::Bc1 => wgpu::TextureFormat::Bc1RgbaUnorm,
        HapFormat::Bc3 | HapFormat::YCoCgBc3 => wgpu::TextureFormat::Bc3RgbaUnorm,
    }
}

pub fn blit_kind(f: HapFormat) -> BlitKind {
    match f {
        HapFormat::YCoCgBc3 => BlitKind::YCoCg,
        HapFormat::Bc1 | HapFormat::Bc3 => BlitKind::Rgba,
    }
}

pub struct HapSource {
    pub width: u32,
    pub height: u32,
    pub format: HapFormat,
    pub frames: usize,
    pub fps: f64,
    reader: HapReader,
}

impl HapSource {
    /// Opens a HAP .mov and decodes frame 0 to learn the texture format.
    pub fn open(path: &Path) -> Result<HapSource> {
        let mut reader = HapReader::open(path)?;
        let format = reader.read_frame(0, &mut Vec::new())?;
        let t = &reader.track;
        Ok(HapSource { width: t.width, height: t.height, format, frames: t.samples.len(), fps: t.fps(), reader })
    }

    /// Frame `index` as BC blocks for the padded size.
    pub fn read(&mut self, index: usize, out: &mut Vec<u8>) -> Result<()> {
        let f = self.reader.read_frame(index, out)?;
        ensure!(f == self.format, "HAP frame {index}: format changed mid-clip ({f:?})");
        Ok(())
    }

    pub fn uv_scale(&self) -> [f32; 2] {
        uv_scale(self.width, self.height)
    }
}

/// Bytes per row of BC blocks for a `w`-wide (padded) texture.
pub fn bc_row_bytes(format: HapFormat, w: u32) -> u32 {
    w.div_ceil(4) * format.block_bytes() as u32
}

pub fn bc_texture(gpu: &Gpu, format: HapFormat, w: u32, h: u32) -> wgpu::Texture {
    let (bw, bh) = bc_size(w, h);
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hap"),
        size: wgpu::Extent3d { width: bw, height: bh, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: texture_format(format),
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

pub fn hap_texture(gpu: &Gpu, src: &HapSource) -> wgpu::Texture {
    bc_texture(gpu, src.format, src.width, src.height)
}

/// Uploads one frame of BC blocks with `queue.write_texture` (the "Write" upload path).
pub fn upload_bc(gpu: &Gpu, tex: &wgpu::Texture, format: HapFormat, data: &[u8]) {
    let (w, h) = (tex.width(), tex.height());
    gpu.queue.write_texture(
        tex.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bc_row_bytes(format, w)), rows_per_image: Some(h / 4) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::blit::{Blitter, read_back};
    use std::path::PathBuf;

    pub fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../crates/evj-media/tests/fixtures").join(name)
    }

    pub fn rgba_target(gpu: &Gpu, w: u32, h: u32) -> wgpu::Texture {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test target"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// Blits `tex` into a fresh `w`×`h` RGBA8 target and reads it back; fails on any wgpu validation error.
    pub fn blit_to_rgba(gpu: &Gpu, views: &[&wgpu::TextureView], kind: BlitKind, uv: [f32; 2], w: u32, h: u32) -> Vec<u8> {
        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let target = rgba_target(gpu, w, h);
        let view = target.create_view(&Default::default());
        let blitter = Blitter::new(gpu, wgpu::TextureFormat::Rgba8Unorm);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        blitter.clear(&mut enc, &view);
        blitter.draw(&mut enc, &view, views, kind, uv, 1.0);
        gpu.queue.submit([enc.finish()]);
        let px = read_back(gpu, &target);
        if let Some(e) = pollster::block_on(scope.pop()) {
            panic!("wgpu validation error: {e}");
        }
        px
    }

    pub fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).map(|(&x, &y)| (x as f64 - y as f64).abs()).sum::<f64>() / a.len() as f64
    }

    /// CPU reference: texpresso BC decode (+ the shader's YCoCg formula), premultiplied, cropped.
    fn cpu_reference(format: HapFormat, data: &[u8], w: u32, h: u32) -> Vec<u8> {
        let (bw, bh) = bc_size(w, h);
        let mut rgba = vec![0u8; (bw * bh * 4) as usize];
        let tf = if format == HapFormat::Bc1 { texpresso::Format::Bc1 } else { texpresso::Format::Bc3 };
        tf.decompress(data, bw as usize, bh as usize, &mut rgba);
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * bw + x) * 4) as usize;
                let c: Vec<f64> = rgba[i..i + 4].iter().map(|&v| v as f64 / 255.0).collect();
                let px = if format == HapFormat::YCoCgBc3 {
                    let (co, cg) = (c[0] - 0.50196078431373, c[1] - 0.50196078431373);
                    let scale = c[2] * (255.0 / 8.0) + 1.0;
                    let (co, cg, y) = (co / scale, cg / scale, c[3]);
                    [y + co - cg, y + cg, y - co - cg, 1.0]
                } else {
                    [c[0], c[1], c[2], c[3]]
                };
                let a = px[3].clamp(0.0, 1.0);
                for ch in 0..3 {
                    out.push((px[ch].clamp(0.0, 1.0) * a * 255.0).round() as u8);
                }
                out.push((a * 255.0).round() as u8);
            }
        }
        out
    }

    #[test]
    fn bc_size_rounds_up() {
        assert_eq!(bc_size(64, 48), (64, 48));
        assert_eq!(bc_size(62, 46), (64, 48));
        assert_eq!(bc_size(1, 1), (4, 4));
    }

    #[test]
    fn hap_fixtures_match_cpu_reference() {
        let gpu = Gpu::new().unwrap();
        for (name, want) in [("hap1_64x48.mov", HapFormat::Bc1), ("hap5_64x48.mov", HapFormat::Bc3), ("hapq_64x48.mov", HapFormat::YCoCgBc3)] {
            let mut src = HapSource::open(&fixture(name)).unwrap();
            assert_eq!(src.format, want, "{name}");
            let mut data = Vec::new();
            src.read(0, &mut data).unwrap();
            let tex = hap_texture(&gpu, &src);
            upload_bc(&gpu, &tex, src.format, &data);
            let view = tex.create_view(&Default::default());
            let got = blit_to_rgba(&gpu, &[&view], blit_kind(src.format), src.uv_scale(), src.width, src.height);
            let diff = mean_abs_diff(&got, &cpu_reference(src.format, &data, src.width, src.height));
            eprintln!("{name}: mean abs diff {diff:.3}");
            assert!(diff <= 2.0, "{name}: mean abs diff {diff}");
        }
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(HapSource::open(&fixture("garbage.mov")).is_err());
        // Not HAP at all (H.264) is an error too, not a panic.
        assert!(HapSource::open(&fixture("h264_320x240.mp4")).is_err());
    }

    /// The same with a real file: a 62×46 HAP (64×48 blocks) made by make-media.sh.
    #[test]
    fn odd_size_hap_fixture_plays() {
        let gpu = Gpu::new().unwrap();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/hap1_62x46.mov");
        let mut src = HapSource::open(&path).unwrap();
        assert_eq!((src.width, src.height, src.format), (62, 46, HapFormat::Bc1));
        assert_eq!(src.uv_scale(), [62.0 / 64.0, 46.0 / 48.0]);
        let tex = hap_texture(&gpu, &src);
        assert_eq!((tex.width(), tex.height()), (64, 48));
        let mut data = Vec::new();
        for i in 0..src.frames {
            src.read(i, &mut data).unwrap();
            upload_bc(&gpu, &tex, src.format, &data);
        }
        let view = tex.create_view(&Default::default());
        let got = blit_to_rgba(&gpu, &[&view], BlitKind::Rgba, src.uv_scale(), 62, 46);
        // Reference: the same blocks decoded on the CPU, visible 62×46 part (uv_scale maps each
        // target pixel onto its texel centre, so this is 1:1).
        let diff = mean_abs_diff(&got, &cpu_reference(src.format, &data, 62, 46));
        eprintln!("hap1_62x46.mov: mean abs diff {diff:.3}");
        assert!(diff <= 2.0, "mean abs diff {diff}");
    }

    #[test]
    fn odd_size_hap_is_padded() {
        // Synthetic 62×46 BC1 frame: every block solid red (colour0 = colour1 = 0xF800, indices 0).
        let gpu = Gpu::new().unwrap();
        let (w, h) = (62u32, 46u32);
        let blocks = (w.div_ceil(4) * h.div_ceil(4)) as usize;
        let data: Vec<u8> = (0..blocks).flat_map(|_| [0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0]).collect();
        assert_eq!(data.len(), crate::hap::texture_len(HapFormat::Bc1, w, h));
        let tex = bc_texture(&gpu, HapFormat::Bc1, w, h);
        assert_eq!((tex.width(), tex.height()), (64, 48));
        let uv = uv_scale(w, h);
        assert_eq!(uv, [62.0 / 64.0, 46.0 / 48.0]);
        upload_bc(&gpu, &tex, HapFormat::Bc1, &data);
        let view = tex.create_view(&Default::default());
        let got = blit_to_rgba(&gpu, &[&view], BlitKind::Rgba, uv, w, h);
        assert!(got.chunks(4).all(|p| p == [255, 0, 0, 255]), "solid red expected");
    }
}
