//! EVJ's graphics engine on wgpu: the counterpart of `evj-render` (Direct3D 11), built next to it.
//!
//! Unlike D3D11's immediate context, work is recorded into a `wgpu::CommandEncoder` and runs at
//! `queue.submit`. Uniform values are applied at submit too, so every draw writes its own slot
//! of a [`UniformRing`]; call `begin_frame` / `begin` once per frame, after the previous frame's
//! encoder was submitted.
mod blit;
mod compositor;
mod fx;
mod gpu;
mod library;
mod pipeline;
mod staging;
mod surface;
mod texture;
mod timer;
mod uniforms;

pub use blit::{Blitter, Shade};
pub use compositor::{Compositor, fit_rect};
pub use fx::{FxParams, FxProgram, FxRunner};
pub use gpu::{Gpu, GpuOptions, display_adapters};
pub use library::{EffectInfo, Entry, Library, Source};
pub use pipeline::FixedBlend;
pub use staging::{DEFAULT_SLOTS, Staged, StagingConsumer, StagingProducer, StagingRing, StagingSlot, staging_pitch};
pub use surface::{OutputSurface, Retry, acquire_policy};
pub use texture::{BcFormat, RenderTarget, TARGET_FORMAT, Texture, read_rgba};
pub use timer::GpuTimer;
pub use uniforms::UniformRing;
