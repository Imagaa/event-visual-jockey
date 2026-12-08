//! One output window's swap chain: a `wgpu::Surface` in a non-sRGB 8-bit format, presented
//! with `Fifo` (M0: Metal offers Fifo and Immediate only; Immediate tears).
use crate::Gpu;
use anyhow::{Result, anyhow, bail};

/// What to do after `get_current_texture`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// A texture came back: draw and present it.
    Present,
    /// The surface changed (window resized, display changed): configure again and retry once.
    Reconfigure,
    /// Nothing to draw into this frame (minimised, covered, slow): try next frame.
    Skip,
    /// The surface is unusable: the engine should make the output again.
    Fatal,
}

/// The pure decision for each acquire result (tested without a window).
pub fn acquire_policy(s: &wgpu::CurrentSurfaceTexture) -> Retry {
    use wgpu::CurrentSurfaceTexture as S;
    match s {
        // Suboptimal still presents; the surface is configured again before the next acquire.
        S::Success(_) | S::Suboptimal(_) => Retry::Present,
        S::Lost | S::Outdated => Retry::Reconfigure,
        S::Timeout | S::Occluded => Retry::Skip,
        S::Validation => Retry::Fatal,
    }
}

pub struct OutputSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    reconfigure: bool,
    last: Retry,
}

fn configure(gpu: &Gpu, surface: &wgpu::Surface<'static>, config: &wgpu::SurfaceConfiguration) -> Result<()> {
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    surface.configure(&gpu.device, config);
    match pollster::block_on(scope.pop()) {
        Some(e) => Err(anyhow!("configure output surface: {e}")),
        None => Ok(()),
    }
}

impl OutputSurface {
    /// A surface for a window (winit window or any raw-window-handle owner kept alive by the target).
    pub fn new(gpu: &Gpu, target: impl Into<wgpu::SurfaceTarget<'static>>, w: u32, h: u32) -> Result<OutputSurface> {
        let surface = gpu.instance.create_surface(target).map_err(|e| anyhow!("create output surface: {e}"))?;
        OutputSurface::from_surface(gpu, surface, w, h)
    }

    /// Configures a surface made elsewhere (e.g. from a `CAMetalLayer` with `create_surface_unsafe`).
    pub fn from_surface(gpu: &Gpu, surface: wgpu::Surface<'static>, w: u32, h: u32) -> Result<OutputSurface> {
        let caps = surface.get_capabilities(&gpu.adapter);
        use wgpu::TextureFormat as F;
        // Non-sRGB like the composition (Rgba8Unorm) and the D3D11 swap chain (B8G8R8A8_UNORM).
        let Some(format) = [F::Bgra8Unorm, F::Rgba8Unorm].into_iter().find(|f| caps.formats.contains(f)) else {
            bail!("{} cannot present to this window in an 8-bit non-sRGB format ({:?})", gpu.adapter_name(), caps.formats);
        };
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: w.max(1),
            height: h.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };
        configure(gpu, &surface, &config)?;
        Ok(OutputSurface { surface, config, reconfigure: false, last: Retry::Present })
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// The outcome of the last [`OutputSurface::acquire`] (Fatal: make the output again).
    pub fn last_status(&self) -> Retry {
        self.last
    }

    /// New window size in pixels; 0×0 (minimised) keeps the old buffers.
    pub fn resize(&mut self, gpu: &Gpu, w: u32, h: u32) {
        if w == 0 || h == 0 || (w, h) == self.size() {
            return;
        }
        self.config.width = w.min(gpu.max_texture_size());
        self.config.height = h.min(gpu.max_texture_size());
        self.reconfigure = configure(gpu, &self.surface, &self.config).is_err();
    }

    /// The next texture to draw into, or None for this frame (see [`OutputSurface::last_status`]).
    /// Lost / Outdated: configured again and tried once more.
    pub fn acquire(&mut self, gpu: &Gpu) -> Option<wgpu::SurfaceTexture> {
        if self.reconfigure {
            self.reconfigure = configure(gpu, &self.surface, &self.config).is_err();
        }
        for attempt in 0..2 {
            let got = self.surface.get_current_texture();
            self.last = acquire_policy(&got);
            match (self.last, got) {
                (_, wgpu::CurrentSurfaceTexture::Success(t)) => return Some(t),
                (_, wgpu::CurrentSurfaceTexture::Suboptimal(t)) => {
                    self.reconfigure = true;
                    return Some(t);
                }
                (Retry::Reconfigure, _) if attempt == 0 => {
                    if configure(gpu, &self.surface, &self.config).is_err() {
                        self.last = Retry::Fatal;
                        return None;
                    }
                }
                _ => return None,
            }
        }
        None
    }
}
