//! wgpu device on Metal with the features EVJ needs.
use anyhow::{Context, Result, ensure};

#[derive(Clone)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    /// Metal, high-performance adapter. `TEXTURE_COMPRESSION_BC` is required (HAP);
    /// `TIMESTAMP_QUERY` is taken when the adapter has it (GPU frame time).
    pub fn new() -> Result<Gpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .context("no Metal adapter")?;
        let have = adapter.features();
        ensure!(
            have.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            "{} has no BC texture compression (needed for HAP)",
            adapter.get_info().name
        );
        let features = wgpu::Features::TEXTURE_COMPRESSION_BC | (have & wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("evj-m0"),
            required_features: features,
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .context("request_device")?;
        Ok(Gpu { instance, adapter, device, queue })
    }

    /// Adapter, backend, BC/timestamp support and texture limits (surface present modes are
    /// added by `probe`, which needs a window).
    pub fn probe_report(&self) -> String {
        let info = self.adapter.get_info();
        let f = self.device.features();
        let yes = |b: bool| if b { "yes" } else { "no" };
        format!(
            "adapter: {}\nbackend: {:?}\ndevice type: {:?}\ndriver: {} {}\nBC: {}\ntimestamp query: {}\nmax texture 2D: {}\n",
            info.name,
            info.backend,
            info.device_type,
            info.driver,
            info.driver_info,
            yes(f.contains(wgpu::Features::TEXTURE_COMPRESSION_BC)),
            yes(f.contains(wgpu::Features::TIMESTAMP_QUERY)),
            self.device.limits().max_texture_dimension_2d,
        )
    }

    /// Present modes / formats a surface offers on this adapter.
    pub fn surface_report(&self, surface: &wgpu::Surface) -> String {
        let caps = surface.get_capabilities(&self.adapter);
        format!("present modes: {:?}\nsurface formats: {:?}\nalpha modes: {:?}\n", caps.present_modes, caps.formats, caps.alpha_modes)
    }
}

#[cfg(test)]
mod tests {
    use super::Gpu;

    #[test]
    fn gpu_has_bc_compression() {
        let g = Gpu::new().unwrap();
        assert!(g.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC));
        assert_eq!(g.adapter.get_info().backend, wgpu::Backend::Metal);
    }
}
