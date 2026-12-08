//! EVJ's graphics engine on wgpu: the counterpart of `evj-render` (Direct3D 11), built next to it.
mod gpu;
mod staging;
mod texture;

pub use gpu::{Gpu, GpuOptions, display_adapters};
pub use staging::{DEFAULT_SLOTS, StagingRing};
pub use texture::{BcFormat, RenderTarget, TARGET_FORMAT, Texture, read_rgba};
