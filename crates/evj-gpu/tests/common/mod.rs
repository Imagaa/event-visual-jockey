#![allow(dead_code)]
use evj_gpu::{Gpu, GpuOptions};

/// The test device: the hardware adapter (Metal on a Mac). Panics with a clear message when
/// there is none (e.g. a headless CI box without a GPU).
pub fn gpu() -> Gpu {
    Gpu::new(GpuOptions::default()).unwrap_or_else(|e| panic!("no wgpu adapter for the tests: {e:#}"))
}
