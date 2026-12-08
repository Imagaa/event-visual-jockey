//! Layer compositing: each layer is drawn into a transparent layer target (fit rect), then blended
//! onto the composition with one of the blend modes (ping-pong between two targets).
//! Modes: 0 alpha, 1 add, 2 screen, 3 multiply, 4 overlay, 5 difference, 6 lighten, 7 darken,
//! 8 subtract, 9 luma key — the formulas of `evj-render`.
use crate::pipeline::{self, FixedBlend};
use crate::{Blitter, Gpu, RenderTarget, Shade, TARGET_FORMAT, Texture, UniformRing};
use anyhow::Result;

/// Where a `sw`×`sh` source lands in a `dw`×`dh` target: 0 fit (letterbox), 1 fill (crop), 2 stretch.
pub fn fit_rect(sw: u32, sh: u32, dw: u32, dh: u32, mode: u32) -> [f32; 4] {
    let (sw, sh, dw, dh) = (sw.max(1) as f32, sh.max(1) as f32, dw as f32, dh as f32);
    if mode == 2 {
        return [0.0, 0.0, dw, dh];
    }
    let (kx, ky) = (dw / sw, dh / sh);
    let k = if mode == 1 { kx.max(ky) } else { kx.min(ky) };
    let (w, h) = (sw * k, sh * k);
    [(dw - w) / 2.0, (dh - h) / 2.0, w, h]
}

const PARAMS: u64 = 16;
const FULL_CROP: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

pub struct Compositor {
    pub width: u32,
    pub height: u32,
    rts: [RenderTarget; 2],
    layer_rt: RenderTarget,
    cur: usize,
    blitter: Blitter,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    ring: UniformRing,
}

impl Compositor {
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Result<Compositor> {
        let module = pipeline::module(gpu, "evj compositor", include_str!("shaders/compositor.wgsl"))?;
        let layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("evj compositor"),
            entries: &[UniformRing::layout_entry(0, wgpu::ShaderStages::FRAGMENT, PARAMS), pipeline::texture_entry(1), pipeline::texture_entry(2)],
        });
        let pl = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("evj compositor"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = pipeline::render_pipeline(gpu, "evj compositor", &pl, (&module, "vs"), (&module, "fs"), TARGET_FORMAT, None);
        Ok(Compositor {
            width,
            height,
            rts: [RenderTarget::new(gpu, width, height)?, RenderTarget::new(gpu, width, height)?],
            layer_rt: RenderTarget::new(gpu, width, height)?,
            cur: 0,
            blitter: Blitter::new(gpu)?,
            layout,
            pipeline,
            ring: UniformRing::new(gpu, 32),
        })
    }

    /// Starts a frame on a new encoder: composition = opaque black, uniform slots reused (the
    /// previous frame's encoder must have been submitted).
    pub fn begin(&mut self, enc: &mut wgpu::CommandEncoder) {
        self.ring.reset();
        self.blitter.begin_frame();
        pipeline::clear(enc, &self.rts[self.cur].view, wgpu::Color::BLACK);
    }

    /// Draws `src` into `rect` (see [`fit_rect`]) and blends it over the composition.
    #[allow(clippy::too_many_arguments)]
    pub fn layer(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, src: &Texture, shade: Shade, rect: [f32; 4], blend: u32, opacity: f32) {
        let t = self.prepare(gpu, enc, src, shade, rect);
        self.blend(gpu, enc, &t, blend, opacity);
    }

    /// Draws `src` into `rect` on a transparent composition-sized layer (for effects before
    /// blending). The layer image is reused by the next `prepare`.
    pub fn prepare(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, src: &Texture, shade: Shade, rect: [f32; 4]) -> Texture {
        self.blitter.draw_with(gpu, enc, src, shade, &self.layer_rt.view, rect, FULL_CROP, None, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
        self.layer_rt.as_texture()
    }

    /// Blends a composition-sized layer image over the composition.
    pub fn blend(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, layer: &Texture, blend: u32, opacity: f32) {
        let next = 1 - self.cur;
        // The layer is the target this blend writes (an earlier output): a hazard — skip it.
        if layer.tex == self.rts[next].tex {
            return;
        }
        let params: [u32; 4] = [blend, opacity.to_bits(), 0, 0];
        let offset = self.ring.push(gpu, bytemuck::cast_slice(&params));
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("evj compositor"),
            layout: &self.layout,
            entries: &[
                self.ring.entry(0, PARAMS),
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.rts[self.cur].view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&layer.view) },
            ],
        });
        {
            let mut pass = pipeline::begin_pass(enc, "evj blend", &self.rts[next].view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[offset]);
            pass.draw(0..3, 0..1);
        }
        self.cur = next;
    }

    pub fn output(&self) -> &RenderTarget {
        &self.rts[self.cur]
    }

    /// Modes a fixed-function blend reproduces (Alpha, Screen, Multiply): a layer's last pass can
    /// draw premultiplied colour straight onto [`Compositor::output`] — no layer image, no
    /// separate blend pass.
    pub fn fixed(mode: u32) -> Option<FixedBlend> {
        match mode {
            0 => Some(FixedBlend::Alpha),
            2 => Some(FixedBlend::Screen),
            3 => Some(FixedBlend::Multiply),
            _ => None,
        }
    }

    /// Draws `src` into `rect` blended straight onto the composition; false (nothing drawn) for
    /// modes that need the shader blend (see [`Compositor::fixed`]).
    #[allow(clippy::too_many_arguments)]
    pub fn blit_fixed(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, src: &Texture, shade: Shade, rect: [f32; 4], mode: u32, opacity: f32) -> bool {
        let Some(state) = Compositor::fixed(mode) else { return false };
        self.blitter.draw(gpu, enc, src, shade, &self.rts[self.cur].view, rect, FULL_CROP, Some((state, opacity)));
        true
    }
}
