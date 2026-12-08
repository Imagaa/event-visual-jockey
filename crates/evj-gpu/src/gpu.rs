//! The wgpu device: Metal on macOS, DX12 on Windows, with the features EVJ needs.
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Backends EVJ runs on (only the one built for the current OS is compiled in).
const BACKENDS: wgpu::Backends = wgpu::Backends::METAL.union(wgpu::Backends::DX12);

#[derive(Debug, Clone, Copy, Default)]
pub struct GpuOptions {
    /// The software adapter (`force_fallback_adapter`: WARP on Windows). Metal has none.
    pub software: bool,
}

#[derive(Clone)]
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: wgpu::Adapter,
    pub instance: wgpu::Instance,
    lost: Arc<AtomicBool>,
}

fn instance() -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor { backends: BACKENDS, ..wgpu::InstanceDescriptor::new_without_display_handle() })
}

/// Every adapter wgpu can drive: (name, backend). On a Mac with two GPUs both are listed.
pub fn display_adapters() -> Vec<(String, String)> {
    pollster::block_on(instance().enumerate_adapters(BACKENDS))
        .iter()
        .map(|a| {
            let info = a.get_info();
            (info.name, format!("{:?}", info.backend))
        })
        .collect()
}

impl Gpu {
    /// High-performance adapter. `TEXTURE_COMPRESSION_BC` is required (HAP); `TIMESTAMP_QUERY`
    /// is taken when the adapter has it (GPU frame time; Intel Macs do not).
    pub fn new(opts: GpuOptions) -> Result<Gpu> {
        let instance = instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: opts.software,
            compatible_surface: None,
        }))
        .context(if opts.software { "no software (fallback) GPU adapter" } else { "no GPU adapter (Metal / DX12)" })?;
        let have = adapter.features();
        ensure!(
            have.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            "{} has no BC texture compression (needed for HAP)",
            adapter.get_info().name
        );
        let features = wgpu::Features::TEXTURE_COMPRESSION_BC | (have & wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("evj"),
            required_features: features,
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .context("request_device")?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        // Driver reset, external GPU unplugged, or `destroy()`: the engine rebuilds everything.
        device.set_device_lost_callback(move |_reason, _msg| flag.store(true, Ordering::SeqCst));
        // wgpu's default for errors no error scope catches is a panic: during a show a stray
        // validation error (or anything after a device loss) must be logged, not end the app.
        device.on_uncaptured_error(Arc::new(|e: wgpu::Error| evj_core::log::error("gpu", &format!("{e}"))));
        Ok(Gpu { device, queue, adapter, instance, lost })
    }

    pub fn adapter_name(&self) -> String {
        self.adapter.get_info().name
    }

    pub fn has_timestamps(&self) -> bool {
        self.device.features().contains(wgpu::Features::TIMESTAMP_QUERY)
    }

    /// True once the device is gone; every resource made from it must be made again.
    /// The lost flag, for objects that outlive a borrow of the `Gpu` (staging rings).
    pub(crate) fn lost_flag(&self) -> Arc<AtomicBool> {
        self.lost.clone()
    }

    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Largest width/height a 2D texture may have on this device.
    pub fn max_texture_size(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }
}
