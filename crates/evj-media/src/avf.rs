//! AVFoundation / VideoToolbox video decoding (filled in by the AVFoundation video task).
use crate::platform::DeviceHandle;
use anyhow::{Result, bail};
use std::path::Path;

/// A decoded NV12 frame that stays on the GPU.
pub struct GpuFrame;

pub enum VideoFrame {
    Gpu(GpuFrame),
    /// Tight, top-down BGRA.
    Cpu { data: Vec<u8> },
}

pub struct AvfVideo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub bt709: bool,
}

impl AvfVideo {
    pub fn open(path: &Path, _device: Option<&DeviceHandle>) -> Result<AvfVideo> {
        bail!("{}: AVFoundation video not implemented yet", path.display())
    }
    pub fn next_frame(&mut self) -> Result<Option<(VideoFrame, f64)>> {
        Ok(None)
    }
    pub fn seek(&mut self, _secs: f64) -> Result<()> {
        Ok(())
    }
    pub fn rewind(&mut self) -> Result<()> {
        Ok(())
    }
}
