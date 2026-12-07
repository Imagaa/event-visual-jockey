//! evj-pptx: PPTX → slide images + EVJ animation packages, in pure Rust (no platform APIs).

/// The 2D rasterizer this crate draws with (pixmaps in the player API).
pub use resvg::tiny_skia;
pub mod anim;
pub mod color;
pub mod deck;
pub mod geom;
pub mod import;
pub mod media;
pub mod metafile;
pub mod theme;
pub mod opc;
pub mod pngio;
pub mod render;
pub mod text;
pub mod xml;
