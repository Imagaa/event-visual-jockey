//! What differs per OS behind the shared media interface: the GPU device decoders hand frames to,
//! the per-thread setup, and the system video decoder.
use anyhow::Result;

/// The device hardware video frames are decoded for.
/// Windows: the D3D11 device (Media Foundation decodes into its textures).
#[cfg(windows)]
pub type DeviceHandle = windows::Win32::Graphics::Direct3D11::ID3D11Device;
/// macOS: the wgpu device (VideoToolbox frames are wrapped as its Metal textures).
#[cfg(target_os = "macos")]
pub type DeviceHandle = std::sync::Arc<evj_gpu::Gpu>;

/// The system video decoder: Media Foundation on Windows, AVFoundation on macOS. Both have the
/// same shape: `open(path, device)`, `next_frame`, `seek`, `rewind`, `width`/`height`/`fps`/
/// `duration`/`bt709`; without a device frames come as tight top-down BGRA (`VideoFrame::Cpu`).
#[cfg(windows)]
pub use crate::mf::{MfVideo as NativeVideo, VideoFrame};
#[cfg(target_os = "macos")]
pub use crate::avf::{AvfVideo as NativeVideo, VideoFrame};

/// Call once on every thread that decodes media (decoder, audio, thumbnail threads); calling it
/// again is harmless. Windows: COM (multithreaded) + Media Foundation start-up. macOS: nothing.
pub fn init_thread() -> Result<()> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFStartup};
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        // S_FALSE (already initialised) is fine; a different apartment on this thread is too — MF objects are free-threaded.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
    }
    Ok(())
}
