//! AVFoundation / VideoToolbox video decoding (macOS). With a device: hardware decode to NV12
//! IOSurfaces, wrapped through `CVMetalTextureCache` as two wgpu textures on EVJ's own Metal
//! device — the pixels are never copied by the CPU. Without a device (thumbnails, slide videos),
//! or for video with alpha (NV12 has none): tight top-down BGRA in system memory.
//!
//! Every Objective-C call that can throw is wrapped: an exception becomes an `Err`, not an abort.
use crate::platform::DeviceHandle;
use anyhow::{Context, Result, anyhow, bail, ensure};
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_av_foundation::{AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVAssetTrack, AVMediaTypeVideo, AVURLAsset};
use objc2_core_foundation::{CFEqual, CFNumber, CFRetained, CFString};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMTimeRange, kCMFormatDescriptionExtension_Depth, kCMFormatDescriptionExtension_YCbCrMatrix,
    kCMTimePositiveInfinity,
};
use objc2_core_video::{
    CVImageBuffer, CVMetalTexture, CVMetalTextureCache, CVMetalTextureGetTexture, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
    CVPixelBufferGetWidthOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVImageBufferYCbCrMatrixKey, kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferMetalCompatibilityKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVReturnSuccess,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use objc2_metal::{MTLPixelFormat, MTLTextureType};
use std::path::Path;
use std::ptr::NonNull;

/// A decoded NV12 frame as two wgpu textures that alias the decoder's IOSurface (no copy).
/// Keep it alive until the GPU work that samples it has completed: dropping it hands the
/// surface back to the decoder, which may then overwrite it.
pub struct GpuFrame {
    /// Luma, `R8Unorm`, `width`×`height`.
    pub y: wgpu::Texture,
    /// Chroma, `Rg8Unorm`, half size.
    pub uv: wgpu::Texture,
    pub width: u32,
    pub height: u32,
    /// YUV matrix of this frame (BT.709 vs BT.601), from the buffer's attachment.
    pub bt709: bool,
    // Declared last: dropped after the wgpu textures that alias them.
    _keep: Keep,
}

struct Keep {
    _cv: [CFRetained<CVMetalTexture>; 2],
    _buffer: CFRetained<CVImageBuffer>,
}

// SAFETY: CoreVideo buffers and Metal textures may be retained and released from any thread; the
// frame's memory is only read (by the GPU) after it was handed over.
unsafe impl Send for GpuFrame {}
unsafe impl Sync for GpuFrame {}

impl GpuFrame {
    /// The frame as an evj-gpu NV12 texture (draw with `Shade::Nv12 { bt709 }`). The returned
    /// texture shares the GPU memory: the frame must still outlive the GPU work.
    pub fn texture(&self) -> evj_gpu::Texture {
        evj_gpu::Texture {
            tex: self.y.clone(),
            view: self.y.create_view(&Default::default()),
            uv: Some((self.uv.clone(), self.uv.create_view(&Default::default()))),
            width: self.width,
            height: self.height,
            uv_scale: [1.0, 1.0],
        }
    }
}

pub enum VideoFrame {
    Gpu(GpuFrame),
    /// Tight, top-down BGRA (straight alpha).
    Cpu { data: Vec<u8> },
}

pub(crate) fn ns_error(e: &objc2_foundation::NSError) -> anyhow::Error {
    anyhow!("{}", e.localizedDescription())
}

pub(crate) fn cf_key(s: &CFString) -> &NSString {
    // SAFETY: CFString and NSString are toll-free bridged.
    unsafe { &*(s as *const CFString as *const NSString) }
}

/// Runs `f`, turning an Objective-C exception into an `Err` instead of an abort.
pub(crate) fn objc_try<R>(what: &str, f: impl FnOnce() -> R) -> Result<R> {
    objc2::exception::catch(std::panic::AssertUnwindSafe(f)).map_err(|e| anyhow!("{what}: Objective-C exception {}", e.map(|e| format!("{e:?}")).unwrap_or_default()))
}

/// The asset for a local file (no I/O yet; AVFoundation reads lazily).
pub(crate) fn url_asset(path: &Path) -> Result<Retained<AVURLAsset>> {
    ensure!(path.is_file(), "{}: no such file", path.display());
    let url = NSURL::from_file_path(path).with_context(|| format!("{}: not a file URL", path.display()))?;
    objc_try("AVURLAsset", || unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) })
}

/// Why a reader stopped, or None when it simply reached the end.
pub(crate) fn reader_failure(reader: &AVAssetReader) -> Option<anyhow::Error> {
    (unsafe { reader.status() } == AVAssetReaderStatus::Failed)
        .then(|| anyhow!("decode failed: {}", unsafe { reader.error() }.map(|e| ns_error(&e).to_string()).unwrap_or_else(|| "unknown error".into())))
}

/// The track's first format description.
fn format_description(track: &AVAssetTrack) -> Option<Retained<AnyObject>> {
    unsafe { track.formatDescriptions() }.firstObject()
}

fn as_desc(obj: &AnyObject) -> &CMFormatDescription {
    // SAFETY: `formatDescriptions` holds CMFormatDescriptions (CF objects are Objective-C objects).
    unsafe { &*(obj as *const AnyObject as *const CMFormatDescription) }
}

/// The track carries alpha (ProRes 4444, Animation, PNG… with 32-bit depth).
fn has_alpha(track: &AVAssetTrack) -> bool {
    format_description(track).is_some_and(|d| {
        let depth = unsafe { as_desc(&d).extension(kCMFormatDescriptionExtension_Depth) };
        depth.and_then(|v| v.downcast_ref::<CFNumber>().and_then(|n| n.as_i32())) == Some(32)
    })
}

/// The track's tagged YUV matrix: Some(true) for BT.709, Some(false) for another, None untagged.
fn tagged_bt709(track: &AVAssetTrack) -> Option<bool> {
    let d = format_description(track)?;
    let m = unsafe { as_desc(&d).extension(kCMFormatDescriptionExtension_YCbCrMatrix) }?;
    Some(CFEqual(Some(&m), Some(unsafe { kCVImageBufferYCbCrMatrix_ITU_R_709_2 }.as_ref())))
}

/// The matrix a buffer says it was encoded with, if it says.
fn buffer_bt709(image: &CVImageBuffer) -> Option<bool> {
    let m = unsafe { image.attachment(kCVImageBufferYCbCrMatrixKey, std::ptr::null_mut()) }?;
    Some(CFEqual(Some(&m), Some(unsafe { kCVImageBufferYCbCrMatrix_ITU_R_709_2 }.as_ref())))
}

/// One running `AVAssetReader` and its output; cancelled when dropped.
struct Reader {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _ = autoreleasepool(|_| objc_try("cancelReading", || unsafe { self.reader.cancelReading() }));
    }
}

pub struct AvfVideo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Seconds (0 when the container does not say).
    pub duration: f64,
    /// YUV matrix of NV12 GPU frames (BT.709 vs BT.601).
    pub bt709: bool,
    asset: Retained<AVURLAsset>,
    track: Retained<AVAssetTrack>,
    reader: Reader,
    /// Some: NV12 on this device. None: BGRA in system memory.
    gpu: Option<(DeviceHandle, CFRetained<CVMetalTextureCache>)>,
    /// Frame decoded by `open` (it proves the track decodes), handed out first.
    pending: Option<(VideoFrame, f64)>,
    /// Every reader this decoder started that may still exist (tests: nothing leaks).
    readers: Vec<Weak<AVAssetReader>>,
}

// SAFETY: the AVFoundation objects are used by one thread at a time (the layer's decoder thread).
unsafe impl Send for AvfVideo {}

impl AvfVideo {
    /// Opens the first video track and decodes its first frame. `device`: hardware NV12 frames on
    /// that device; None: BGRA frames in system memory.
    pub fn open(path: &Path, device: Option<&DeviceHandle>) -> Result<AvfVideo> {
        autoreleasepool(|_| {
            let asset = url_asset(path)?;
            let video = unsafe { AVMediaTypeVideo }.context("AVMediaTypeVideo")?;
            #[allow(deprecated)] // the async loader needs a run loop; the synchronous one is fine on decoder threads
            let tracks = objc_try("tracks", || unsafe { asset.tracksWithMediaType(video) })?;
            let track = tracks.firstObject().with_context(|| format!("{}: no video track AVFoundation can read", path.display()))?;
            let size = unsafe { track.naturalSize() };
            let (width, height) = (size.width.round().abs() as u32, size.height.round().abs() as u32);
            ensure!(width > 0 && height > 0, "{}: empty video track", path.display());
            let fps = unsafe { track.nominalFrameRate() } as f64;
            #[allow(deprecated)]
            let duration = unsafe { asset.duration().seconds() };
            let gpu = match device {
                // NV12 has no alpha: such tracks come as BGRA.
                Some(g) if !has_alpha(&track) => Some((g.clone(), texture_cache(g)?)),
                _ => None,
            };
            let reader = start(&asset, &track, 0.0, gpu.is_some())?;
            let mut v = AvfVideo {
                width,
                height,
                fps: if fps.is_finite() && fps > 0.0 { fps } else { 30.0 },
                duration: if duration.is_finite() && duration > 0.0 { duration } else { 0.0 },
                // Untagged streams: HD is BT.709, SD is BT.601 (the usual player convention).
                bt709: tagged_bt709(&track).unwrap_or(height >= 720),
                readers: vec![Weak::from_retained(&reader.reader)],
                asset,
                track,
                reader,
                gpu,
                pending: None,
            };
            let first = match v.decode() {
                Ok(f) => f,
                // The hardware path refused this stream: BGRA through VideoToolbox's converter.
                Err(e) if v.gpu.is_some() => {
                    evj_core::log::warn("avf", &format!("{}: NV12 failed ({e:#}), decoding to BGRA", path.display()));
                    v.gpu = None;
                    v.restart(0.0)?;
                    v.decode()?
                }
                Err(e) => return Err(e),
            };
            let first = first.with_context(|| format!("{}: video has no frames", path.display()))?;
            if let VideoFrame::Gpu(f) = &first.0 {
                (v.width, v.height, v.bt709) = (f.width, f.height, f.bt709);
            }
            v.pending = Some(first);
            Ok(v)
        })
        .with_context(|| format!("AVFoundation cannot open {}", path.display()))
    }

    /// Readers this decoder started that are still allocated (the current one included).
    #[doc(hidden)]
    pub fn live_readers(&self) -> usize {
        self.readers.iter().filter(|w| w.load().is_some()).count()
    }

    fn restart(&mut self, from: f64) -> Result<()> {
        self.pending = None;
        let reader = autoreleasepool(|_| start(&self.asset, &self.track, from, self.gpu.is_some()))?;
        self.readers.retain(|w| w.load().is_some());
        self.readers.push(Weak::from_retained(&reader.reader));
        self.reader = reader; // the old one is cancelled and released here
        Ok(())
    }

    pub fn next_frame(&mut self) -> Result<Option<(VideoFrame, f64)>> {
        if let Some(f) = self.pending.take() {
            return Ok(Some(f));
        }
        self.decode()
    }

    fn decode(&mut self) -> Result<Option<(VideoFrame, f64)>> {
        autoreleasepool(|_| loop {
            let Some(sample) = objc_try("copyNextSampleBuffer", || unsafe { self.reader.output.copyNextSampleBuffer() })? else {
                if let Some(e) = reader_failure(&self.reader.reader) {
                    return Err(e);
                }
                return Ok(None);
            };
            // Some sample buffers carry no image (markers, dropped frames): skip them.
            let Some(image) = (unsafe { sample.image_buffer() }) else { continue };
            let pts = sample_pts(&sample);
            let frame = match &self.gpu {
                Some((gpu, cache)) => {
                    if let Some(m) = buffer_bt709(&image) {
                        self.bt709 = m;
                    }
                    VideoFrame::Gpu(gpu_frame(gpu, cache, image, self.bt709)?)
                }
                None => {
                    let (w, h, data) = bgra_copy(&image)?;
                    (self.width, self.height) = (w, h);
                    VideoFrame::Cpu { data }
                }
            };
            return Ok(Some((frame, pts)));
        })
    }

    /// Jumps to `secs`: AVFoundation decodes from the previous key frame and trims to the target.
    pub fn seek(&mut self, secs: f64) -> Result<()> {
        self.restart(secs.max(0.0))
    }

    pub fn rewind(&mut self) -> Result<()> {
        self.restart(0.0)
    }
}

fn sample_pts(sample: &CMSampleBuffer) -> f64 {
    let pts = unsafe { sample.presentation_time_stamp().seconds() };
    if pts.is_finite() { pts } else { 0.0 }
}

/// A started reader for `track` from `from` seconds, NV12 IOSurfaces (`nv12`) or BGRA.
fn start(asset: &AVURLAsset, track: &AVAssetTrack, from: f64, nv12: bool) -> Result<Reader> {
    let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(asset) }.map_err(|e| ns_error(&e))?;
    let format = NSNumber::numberWithUnsignedInt(if nv12 { kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange } else { kCVPixelFormatType_32BGRA });
    let yes = NSNumber::numberWithBool(true);
    let empty = NSDictionary::<NSString, AnyObject>::new();
    let settings = if nv12 {
        NSDictionary::<NSString, AnyObject>::from_slices(
            &[cf_key(unsafe { kCVPixelBufferPixelFormatTypeKey }), cf_key(unsafe { kCVPixelBufferMetalCompatibilityKey }), cf_key(unsafe {
                kCVPixelBufferIOSurfacePropertiesKey
            })],
            &[&format, &yes, &empty],
        )
    } else {
        NSDictionary::<NSString, AnyObject>::from_slices(&[cf_key(unsafe { kCVPixelBufferPixelFormatTypeKey })], &[&format])
    };
    let output = objc_try("track output", || unsafe { AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(&settings)) })?;
    // NV12 goes straight to the GPU, BGRA is copied out once: AVFoundation need not copy for us.
    unsafe { output.setAlwaysCopiesSampleData(false) };
    ensure!(unsafe { reader.canAddOutput(&output) }, "AVAssetReader cannot output {} for this track", if nv12 { "NV12" } else { "BGRA" });
    objc_try("addOutput", || unsafe { reader.addOutput(&output) })?;
    if from > 0.0 {
        let range = unsafe { CMTimeRange::new(CMTime::with_seconds(from, 90_000), kCMTimePositiveInfinity) };
        objc_try("setTimeRange", || unsafe { reader.setTimeRange(range) })?;
    }
    // From here on the reader is cancelled when dropped.
    let r = Reader { reader, output };
    if !objc_try("startReading", || unsafe { r.reader.startReading() })? {
        let why = unsafe { r.reader.error() }.map(|e| ns_error(&e).to_string()).unwrap_or_else(|| "unknown error".into());
        bail!("AVAssetReader could not start: {why}");
    }
    Ok(r)
}

fn texture_cache(gpu: &DeviceHandle) -> Result<CFRetained<CVMetalTextureCache>> {
    let hal = unsafe { gpu.device.as_hal::<wgpu::hal::api::Metal>() }.context("wgpu device is not Metal")?;
    let mut cache: *mut CVMetalTextureCache = std::ptr::null_mut();
    let r = unsafe { CVMetalTextureCache::create(None, None, hal.raw_device(), None, NonNull::from(&mut cache)) };
    ensure!(r == kCVReturnSuccess, "CVMetalTextureCacheCreate failed ({r})");
    let cache = NonNull::new(cache).context("CVMetalTextureCacheCreate returned null")?;
    Ok(unsafe { CFRetained::from_raw(cache) })
}

fn gpu_frame(gpu: &DeviceHandle, cache: &CVMetalTextureCache, image: CFRetained<CVImageBuffer>, bt709: bool) -> Result<GpuFrame> {
    ensure!(!gpu.lost(), "the GPU device was lost");
    let planes = CVPixelBufferGetPlaneCount(&image);
    ensure!(planes == 2, "decoder output has {planes} planes, NV12 has 2");
    let (y, cy) = plane(gpu, cache, &image, 0, MTLPixelFormat::R8Unorm, wgpu::TextureFormat::R8Unorm)?;
    let (uv, cuv) = plane(gpu, cache, &image, 1, MTLPixelFormat::RG8Unorm, wgpu::TextureFormat::Rg8Unorm)?;
    cache.flush(0);
    let (width, height) = (y.width(), y.height());
    Ok(GpuFrame { y, uv, width, height, bt709, _keep: Keep { _cv: [cy, cuv], _buffer: image } })
}

/// Wraps plane `index` of `image` as a wgpu texture (no copy: the Metal texture aliases the IOSurface).
fn plane(
    gpu: &DeviceHandle,
    cache: &CVMetalTextureCache,
    image: &CVImageBuffer,
    index: usize,
    mtl_format: MTLPixelFormat,
    format: wgpu::TextureFormat,
) -> Result<(wgpu::Texture, CFRetained<CVMetalTexture>)> {
    let (w, h) = (CVPixelBufferGetWidthOfPlane(image, index), CVPixelBufferGetHeightOfPlane(image, index));
    ensure!(w > 0 && h > 0, "pixel buffer has no plane {index} (not NV12?)");
    let max = gpu.max_texture_size() as usize;
    ensure!(w <= max && h <= max, "plane {index} is {w}×{h}, larger than this GPU allows ({max})");
    let mut out: *mut CVMetalTexture = std::ptr::null_mut();
    let r = unsafe { CVMetalTextureCache::create_texture_from_image(None, cache, image, None, mtl_format, w, h, index, NonNull::from(&mut out)) };
    ensure!(r == kCVReturnSuccess, "CVMetalTextureCacheCreateTextureFromImage plane {index} failed ({r})");
    let cv = unsafe { CFRetained::from_raw(NonNull::new(out).context("null CVMetalTexture")?) };
    let mtl = CVMetalTextureGetTexture(&cv).context("CVMetalTexture without MTLTexture")?;
    let size = wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 };
    let hal = unsafe {
        wgpu::hal::metal::Device::texture_from_raw(mtl, format, MTLTextureType::Type2D, 1, 1, wgpu::hal::CopyExtent {
            width: size.width,
            height: size.height,
            depth: 1,
        })
    };
    let tex = unsafe {
        gpu.device.create_texture_from_hal::<wgpu::hal::api::Metal>(hal, &wgpu::TextureDescriptor {
            label: Some("evj nv12 plane (VideoToolbox)"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    Ok((tex, cv))
}

/// Tight top-down BGRA copy of a `32BGRA` pixel buffer: (width, height, pixels).
fn bgra_copy(image: &CVImageBuffer) -> Result<(u32, u32, Vec<u8>)> {
    let fmt = CVPixelBufferGetPixelFormatType(image);
    ensure!(fmt == kCVPixelFormatType_32BGRA, "decoder output is not BGRA (format 0x{fmt:08X})");
    let r = unsafe { CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) };
    ensure!(r == kCVReturnSuccess, "CVPixelBufferLockBaseAddress failed ({r})");
    let (w, h, stride) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image), CVPixelBufferGetBytesPerRow(image));
    let base = CVPixelBufferGetBaseAddress(image) as *const u8;
    let row = w * 4;
    let out = (!base.is_null() && stride >= row && w > 0 && h > 0).then(|| {
        let mut data = Vec::with_capacity(row * h);
        for y in 0..h {
            // SAFETY: locked; `h` rows of `stride` bytes start at `base`.
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(y * stride), row) });
        }
        data
    });
    unsafe { CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) };
    let data = out.with_context(|| format!("BGRA pixel buffer {w}×{h} (stride {stride}) cannot be read"))?;
    Ok((w as u32, h as u32, data))
}
