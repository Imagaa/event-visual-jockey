//! Small helpers shared by the blitter, compositor and effect runner.
use crate::Gpu;
use anyhow::{Result, anyhow};

/// Blends a fixed-function blend state reproduces exactly (premultiplied source P = s·a·opacity):
/// Alpha `P + d(1−a)`, Screen `P(1−d) + d`, Multiply `P·d + d(1−a)`. The target's alpha is
/// kept (`src·0 + dst·1`): the composition stays opaque. Same as `evj-render`'s D3D11 states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FixedBlend {
    Alpha,
    Screen,
    Multiply,
}

impl FixedBlend {
    pub fn state(self) -> wgpu::BlendState {
        use wgpu::BlendFactor as F;
        let (src_factor, dst_factor) = match self {
            FixedBlend::Alpha => (F::One, F::OneMinusSrcAlpha),
            FixedBlend::Screen => (F::OneMinusDst, F::One),
            FixedBlend::Multiply => (F::Dst, F::OneMinusSrcAlpha),
        };
        wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor, dst_factor, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: F::Zero, dst_factor: F::One, operation: wgpu::BlendOperation::Add },
        }
    }
}

/// Builds one of EVJ's own shaders; a validation error comes back as `Err`, not a panic.
pub(crate) fn module(gpu: &Gpu, label: &str, wgsl: &str) -> Result<wgpu::ShaderModule> {
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let m = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(wgsl.into()) });
    match pollster::block_on(scope.pop()) {
        Some(e) => Err(anyhow!("{label}: {e}")),
        None => Ok(m),
    }
}

pub(crate) fn sampler(gpu: &Gpu) -> wgpu::Sampler {
    // Linear, clamp to edge: the D3D11 sampler (MIN_MAG_MIP_LINEAR, CLAMP).
    gpu.device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("evj linear clamp"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    })
}

pub(crate) fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub(crate) fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None }
}

/// A full-screen-triangle pipeline (no vertex buffers) into `format`.
pub(crate) fn render_pipeline(
    gpu: &Gpu,
    label: &str,
    layout: &wgpu::PipelineLayout,
    vs: (&wgpu::ShaderModule, &str),
    fs: (&wgpu::ShaderModule, &str),
    format: wgpu::TextureFormat,
    blend: Option<FixedBlend>,
) -> wgpu::RenderPipeline {
    gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState { module: vs.0, entry_point: Some(vs.1), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: fs.0,
            entry_point: Some(fs.1),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend: blend.map(FixedBlend::state), write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn begin_pass<'e>(enc: &'e mut wgpu::CommandEncoder, label: &str, view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'e> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    })
}

/// Clears `view` to `color`.
pub(crate) fn clear(enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, color: wgpu::Color) {
    begin_pass(enc, "evj clear", view, wgpu::LoadOp::Clear(color));
}

/// The part of `viewport` (x, y, w, h in pixels) that lies inside a `tw`×`th` target, and the
/// matching part of `crop` (x, y, w, h in 0..1 of the source). None when nothing is visible.
/// wgpu/Metal want viewports inside the target; D3D11 clipped them itself.
pub(crate) fn clip_viewport(viewport: [f32; 4], crop: [f32; 4], tw: f32, th: f32) -> Option<([f32; 4], [f32; 4])> {
    let [vx, vy, vw, vh] = viewport;
    if !(vw > 0.0 && vh > 0.0) {
        return None;
    }
    let (x0, y0) = (vx.max(0.0), vy.max(0.0));
    let (x1, y1) = ((vx + vw).min(tw), (vy + vh).min(th));
    if !(x1 > x0 && y1 > y0) {
        return None;
    }
    let vcrop = [
        crop[0] + (x0 - vx) / vw * crop[2],
        crop[1] + (y0 - vy) / vh * crop[3],
        (x1 - x0) / vw * crop[2],
        (y1 - y0) / vh * crop[3],
    ];
    Some(([x0, y0, x1 - x0, y1 - y0], vcrop))
}
