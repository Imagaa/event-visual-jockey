//! EVJ's graphics engine on wgpu: the counterpart of `evj-render` (Direct3D 11), built next to it.
mod gpu;

pub use gpu::{Gpu, GpuOptions, display_adapters};
