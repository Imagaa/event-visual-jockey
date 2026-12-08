//! Draws a source picture into part of a target: RGBA, HAP Q (YCoCg in BC3) and NV12
//! (BT.709 / BT.601, limited range), optionally blended with a fixed-function blend.
use crate::pipeline::{self, FixedBlend};
use crate::{Gpu, Texture, UniformRing};
use anyhow::Result;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shade {
    Rgba,
    YCoCg,
    Nv12 { bt709: bool },
}

impl Shade {
    fn entry(self) -> &'static str {
        match self {
            Shade::Rgba => "fs_rgba",
            Shade::YCoCg => "fs_ycocg",
            Shade::Nv12 { .. } => "fs_nv12",
        }
    }
}

/// Uniform block of blit.wgsl: uv_scale, bt709, blend, crop, vcrop.
const PARAMS: u64 = 48;

type Key = (&'static str, Option<FixedBlend>, wgpu::TextureFormat);

pub struct Blitter {
    module: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    ring: UniformRing,
    pipelines: HashMap<Key, wgpu::RenderPipeline>,
}

impl Blitter {
    pub fn new(gpu: &Gpu) -> Result<Blitter> {
        let module = pipeline::module(gpu, "evj blit", include_str!("shaders/blit.wgsl"))?;
        let layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("evj blit"),
            entries: &[
                UniformRing::layout_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, PARAMS),
                pipeline::texture_entry(1),
                pipeline::texture_entry(2),
                pipeline::sampler_entry(3),
            ],
        });
        let pipeline_layout = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("evj blit"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        Ok(Blitter { module, layout, pipeline_layout, sampler: pipeline::sampler(gpu), ring: UniformRing::new(gpu, 64), pipelines: HashMap::new() })
    }

    /// Start of a frame: uniform slots are reused (the previous frame's encoder must have been submitted).
    pub fn begin_frame(&mut self) {
        self.ring.reset();
    }

    fn pipeline(&mut self, gpu: &Gpu, shade: Shade, blend: Option<FixedBlend>, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let key = (shade.entry(), blend, format);
        self.pipelines
            .entry(key)
            .or_insert_with(|| pipeline::render_pipeline(gpu, shade.entry(), &self.pipeline_layout, (&self.module, "vs"), (&self.module, shade.entry()), format, blend))
            .clone()
    }

    /// Draws the `crop` part of `src` (x, y, w, h in 0..1) into `viewport` (pixels) of `target`,
    /// over what is there (`LoadOp::Load`). `blend`: fixed-function blend and opacity
    /// (premultiplied output); None replaces the pixels. Viewports reaching past the target are
    /// clipped (as D3D11 did); a draw with nothing visible records nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        src: &Texture,
        shade: Shade,
        target: &wgpu::TextureView,
        viewport: [f32; 4],
        crop: [f32; 4],
        blend: Option<(FixedBlend, f32)>,
    ) {
        self.draw_with(gpu, enc, src, shade, target, viewport, crop, blend, wgpu::LoadOp::Load);
    }

    /// `draw` with the target first cleared to `load` (one render pass instead of two).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_with(
        &mut self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        src: &Texture,
        shade: Shade,
        target: &wgpu::TextureView,
        viewport: [f32; 4],
        crop: [f32; 4],
        blend: Option<(FixedBlend, f32)>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let t = target.texture();
        // A pass cannot read the texture it draws into (wgpu validation error): skip the draw.
        if src.tex == *t || src.uv.as_ref().is_some_and(|(uv, _)| uv == t) {
            if let wgpu::LoadOp::Clear(c) = load {
                pipeline::clear(enc, target, c);
            }
            return;
        }
        let Some((vp, vcrop)) = pipeline::clip_viewport(viewport, crop, t.width() as f32, t.height() as f32) else {
            if let wgpu::LoadOp::Clear(c) = load {
                pipeline::clear(enc, target, c);
            }
            return;
        };
        let bt709 = matches!(shade, Shade::Nv12 { bt709: true });
        // opacity 0 would read as "no blend": keep it just above
        let blend_value = blend.map_or(0.0, |(_, o)| o.max(1e-6));
        let params: [f32; 12] = [
            src.uv_scale[0], src.uv_scale[1], if bt709 { 1.0 } else { 0.0 }, blend_value,
            crop[0], crop[1], crop[2], crop[3],
            vcrop[0], vcrop[1], vcrop[2], vcrop[3],
        ];
        let offset = self.ring.push(gpu, bytemuck::cast_slice(&params));
        let pipeline = self.pipeline(gpu, shade, blend.map(|(b, _)| b), t.format());
        let uv_view = src.uv.as_ref().map_or(&src.view, |(_, v)| v);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("evj blit"),
            layout: &self.layout,
            entries: &[
                self.ring.entry(0, PARAMS),
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&src.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(uv_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        let mut pass = pipeline::begin_pass(enc, "evj blit", target, load);
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[offset]);
        pass.set_viewport(vp[0], vp[1], vp[2], vp[3], 0.0, 1.0);
        pass.draw(0..3, 0..1);
    }
}
