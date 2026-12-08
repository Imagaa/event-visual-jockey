//! Textures EVJ draws from (HAP BC1/BC3, RGBA, NV12 planes) and render targets it draws into.
use crate::Gpu;
use anyhow::{Context, Result, bail, ensure};

/// Block-compressed formats HAP uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BcFormat {
    /// HAP (RGB), HAP Alpha uses Bc3.
    Bc1,
    /// HAP Alpha, HAP Q (scaled YCoCg).
    Bc3,
}

impl BcFormat {
    pub fn wgpu(self) -> wgpu::TextureFormat {
        match self {
            BcFormat::Bc1 => wgpu::TextureFormat::Bc1RgbaUnorm,
            BcFormat::Bc3 => wgpu::TextureFormat::Bc3RgbaUnorm,
        }
    }

    /// Bytes per 4×4 block.
    pub fn block_bytes(self) -> u32 {
        match self {
            BcFormat::Bc1 => 8,
            BcFormat::Bc3 => 16,
        }
    }
}

/// The format composition, effect targets and readback use (D3D11 `R8G8B8A8_UNORM`, no sRGB).
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Clone, Debug)]
pub struct Texture {
    pub tex: wgpu::Texture,
    pub view: wgpu::TextureView,
    /// Chroma plane of an NV12 picture (`tex` is then the luma plane, `R8Unorm`).
    pub uv: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// Visible size in pixels.
    pub width: u32,
    pub height: u32,
    /// Visible part of the (padded) allocation in UV space: BC textures are padded to whole blocks.
    pub uv_scale: [f32; 2],
}

/// Empty or larger than the device allows: an `Err` instead of a wgpu validation error.
fn check_size(gpu: &Gpu, what: &str, w: u32, h: u32) -> Result<()> {
    ensure!(!gpu.lost(), "{what}: the GPU device was lost");
    ensure!(w > 0 && h > 0, "{what}: size {w}×{h} is empty");
    let max = gpu.max_texture_size();
    ensure!(w <= max && h <= max, "{what}: size {w}×{h} is larger than this GPU allows ({max}×{max})");
    Ok(())
}

fn create(gpu: &Gpu, label: &str, format: wgpu::TextureFormat, w: u32, h: u32, usage: wgpu::TextureUsages) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    (tex, view)
}

const SOURCE_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::TEXTURE_BINDING.union(wgpu::TextureUsages::COPY_DST).union(wgpu::TextureUsages::COPY_SRC);

/// Bytes per row (of pixels, or of 4×4 blocks) and number of such rows for a whole texture.
fn rows_of(tex: &wgpu::Texture) -> Result<(u32, u32)> {
    let (w, h) = (tex.width(), tex.height());
    let f = tex.format();
    if let Some(block) = f.block_copy_size(None) {
        let (bw, bh) = f.block_dimensions();
        return Ok((w.div_ceil(bw) * block, h.div_ceil(bh)));
    }
    bail!("{f:?} cannot be uploaded")
}

/// Checks that `data` from `offset` holds `rows` rows of `row_bytes` at `pitch`.
fn check_data(data: &[u8], offset: u64, pitch: u32, row_bytes: u32, rows: u32) -> Result<()> {
    ensure!(pitch >= row_bytes, "row pitch {pitch} is less than one row ({row_bytes} bytes)");
    let need = offset + pitch as u64 * (rows as u64 - 1) + row_bytes as u64;
    ensure!(data.len() as u64 >= need, "{} bytes given, {need} needed", data.len());
    Ok(())
}

fn write(gpu: &Gpu, tex: &wgpu::Texture, data: &[u8], offset: u64, pitch: u32) -> Result<()> {
    let (row_bytes, rows) = rows_of(tex)?;
    check_data(data, offset, pitch, row_bytes, rows)?;
    gpu.queue.write_texture(
        tex.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout { offset, bytes_per_row: Some(pitch), rows_per_image: Some(rows) },
        tex.size(),
    );
    Ok(())
}

impl Texture {
    fn plain(tex: wgpu::Texture, view: wgpu::TextureView, width: u32, height: u32) -> Texture {
        let uv_scale = [width as f32 / tex.width() as f32, height as f32 / tex.height() as f32];
        Texture { tex, view, uv: None, width, height, uv_scale }
    }

    /// Block-compressed texture; the allocation is padded to whole 4×4 blocks.
    pub fn new_bc(gpu: &Gpu, format: BcFormat, w: u32, h: u32) -> Result<Texture> {
        ensure!(w > 0 && h > 0, "BC texture: size {w}×{h} is empty");
        let (pw, ph) = (w.div_ceil(4) * 4, h.div_ceil(4) * 4);
        check_size(gpu, "BC texture", pw, ph)?;
        let (tex, view) = create(gpu, "evj bc", format.wgpu(), pw, ph, SOURCE_USAGE);
        Ok(Texture::plain(tex, view, w, h))
    }

    /// Straight-alpha RGBA8 picture (images, tests).
    pub fn new_rgba(gpu: &Gpu, w: u32, h: u32) -> Result<Texture> {
        check_size(gpu, "RGBA texture", w, h)?;
        let (tex, view) = create(gpu, "evj rgba", TARGET_FORMAT, w, h, SOURCE_USAGE);
        Ok(Texture::plain(tex, view, w, h))
    }

    /// NV12 as two planes: luma `R8Unorm` w×h in `tex`, chroma `Rg8Unorm` ⌈w/2⌉×⌈h/2⌉ in `uv`.
    pub fn new_nv12(gpu: &Gpu, w: u32, h: u32) -> Result<Texture> {
        check_size(gpu, "NV12 texture", w, h)?;
        let (tex, view) = create(gpu, "evj nv12 y", wgpu::TextureFormat::R8Unorm, w, h, SOURCE_USAGE);
        let uv = create(gpu, "evj nv12 uv", wgpu::TextureFormat::Rg8Unorm, w.div_ceil(2), h.div_ceil(2), SOURCE_USAGE);
        Ok(Texture { tex, view, uv: Some(uv), width: w, height: h, uv_scale: [1.0, 1.0] })
    }

    /// Uploads the whole picture with `queue.write_texture` (applied at the next submit).
    /// `row_pitch`: bytes per row (BC: per row of 4×4 blocks). NV12: the luma rows, then the
    /// chroma rows, both at `row_pitch` (as decoders hand them over).
    pub fn upload(&self, gpu: &Gpu, data: &[u8], row_pitch: u32) -> Result<()> {
        write(gpu, &self.tex, data, 0, row_pitch)?;
        if let Some((uv, _)) = &self.uv {
            write(gpu, uv, data, row_pitch as u64 * self.tex.height() as u64, row_pitch).context("NV12 chroma plane")?;
        }
        Ok(())
    }

    /// Uploads only the chroma plane of an NV12 texture.
    pub fn upload_uv(&self, gpu: &Gpu, data: &[u8], row_pitch: u32) -> Result<()> {
        let (uv, _) = self.uv.as_ref().context("not an NV12 texture")?;
        write(gpu, uv, data, 0, row_pitch)
    }

    /// Tight RGBA8 copy (RGBA textures only).
    pub fn readback(&self, gpu: &Gpu) -> Result<Vec<u8>> {
        read_rgba(gpu, &self.tex)
    }
}

/// What EVJ draws into: composition, layer and effect targets (`Rgba8Unorm`).
#[derive(Clone, Debug)]
pub struct RenderTarget {
    pub tex: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

impl RenderTarget {
    pub fn new(gpu: &Gpu, w: u32, h: u32) -> Result<RenderTarget> {
        check_size(gpu, "render target", w, h)?;
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        let (tex, view) = create(gpu, "evj target", TARGET_FORMAT, w, h, usage);
        Ok(RenderTarget { tex, view, width: w, height: h })
    }

    /// The target as a sampleable texture (same GPU resource).
    pub fn as_texture(&self) -> Texture {
        Texture { tex: self.tex.clone(), view: self.view.clone(), uv: None, width: self.width, height: self.height, uv_scale: [1.0, 1.0] }
    }

    /// Tight RGBA8 copy of the target (tests, thumbnails). Submits and waits for the GPU:
    /// work recorded in an encoder that is not submitted yet is not included.
    pub fn readback(&self, gpu: &Gpu) -> Result<Vec<u8>> {
        read_rgba(gpu, &self.tex)
    }
}

/// Reads a 4-byte-per-pixel texture back to tightly packed rows (GPU rows are 256-byte aligned).
pub fn read_rgba(gpu: &Gpu, tex: &wgpu::Texture) -> Result<Vec<u8>> {
    use wgpu::TextureFormat as F;
    ensure!(!gpu.lost(), "read back: the GPU device was lost");
    ensure!(matches!(tex.format(), F::Rgba8Unorm | F::Bgra8Unorm), "read back: {:?} is not an 8-bit RGBA format", tex.format());
    let (w, h) = (tex.width(), tex.height());
    let tight = w as usize * 4;
    let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("evj read back"),
        size: row as u64 * h as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
        tex.size(),
    );
    gpu.queue.submit([enc.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    // Another thread polling the same device may run our callback after our poll returns:
    // wait for the callback itself, polling again now and then.
    let start = std::time::Instant::now();
    let mapped = loop {
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).context("read back: waiting for the GPU")?;
        match rx.recv_timeout(std::time::Duration::from_millis(20)) {
            Ok(r) => break r,
            Err(_) if start.elapsed() < std::time::Duration::from_secs(10) => continue,
            Err(_) => bail!("read back: the buffer was not mapped within 10 s"),
        }
    };
    mapped.context("read back: map failed")?;
    let data = buf.slice(..).get_mapped_range();
    let mut out = Vec::with_capacity(tight * h as usize);
    for y in 0..h as usize {
        out.extend_from_slice(&data[y * row as usize..][..tight]);
    }
    Ok(out)
}
