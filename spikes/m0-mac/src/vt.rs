//! AVFoundation / VideoToolbox decode → NV12 IOSurface → `CVMetalTextureCache` → wgpu textures,
//! with no CPU copy of the pixels.
use crate::gpu::Gpu;
use anyhow::{Context, Result, anyhow, bail, ensure};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_av_foundation::{AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVAssetTrack, AVMediaTypeVideo, AVURLAsset};
use objc2_core_foundation::{CFEqual, CFRetained, CFString};
use objc2_core_media::{CMTime, CMTimeRange, kCMTimePositiveInfinity};
use objc2_core_video::{
    CVImageBuffer, CVMetalTexture, CVMetalTextureCache, CVMetalTextureGetTexture, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetIOSurface,
    CVPixelBufferGetWidthOfPlane, kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVImageBufferYCbCrMatrixKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVReturnSuccess,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use objc2_metal::{MTLPixelFormat, MTLTextureType};
use std::path::Path;
use std::ptr::NonNull;

/// A decoded NV12 frame as two wgpu textures that alias the decoder's IOSurface.
/// Keep it alive until the GPU work that samples it has completed.
pub struct VtFrame {
    pub y: wgpu::TextureView,
    pub uv: wgpu::TextureView,
    pub pts: f64,
    /// The pixel buffer is IOSurface-backed (the GPU reads the decoder's memory directly).
    pub on_gpu: bool,
    pub bt709: bool,
    _planes: [wgpu::Texture; 2],
    _cv: [CFRetained<CVMetalTexture>; 2],
    _buffer: CFRetained<CVImageBuffer>,
}

// SAFETY: CoreVideo buffers / Metal textures may be retained and released from any thread; the
// frame is only read (by the GPU) after it is handed over.
unsafe impl Send for VtFrame {}
unsafe impl Sync for VtFrame {}

pub struct VtReader {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    #[allow(dead_code)] // planned interface; the player loops on pts
    pub duration: f64,
    pub bt709: bool,
    track: Retained<AVAssetTrack>,
    asset: Retained<AVURLAsset>,
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
    cache: Option<CFRetained<CVMetalTextureCache>>,
}

// SAFETY: the AVFoundation objects are used by one thread at a time (the layer's decoder thread).
unsafe impl Send for VtReader {}

fn ns_error(e: &objc2_foundation::NSError) -> anyhow::Error {
    anyhow!("{}", e.localizedDescription())
}

fn cf_key(s: &CFString) -> &NSString {
    // SAFETY: CFString and NSString are toll-free bridged.
    unsafe { &*(s as *const CFString as *const NSString) }
}

/// Runs `f`, turning an Objective-C exception into an `Err` instead of an abort.
fn objc_try<R>(what: &str, f: impl FnOnce() -> R) -> Result<R> {
    objc2::exception::catch(std::panic::AssertUnwindSafe(f)).map_err(|e| anyhow!("{what}: Objective-C exception {}", e.map(|e| format!("{e:?}")).unwrap_or_default()))
}

impl VtReader {
    pub fn open(path: &Path) -> Result<VtReader> {
        ensure!(path.is_file(), "{}: no such file", path.display());
        autoreleasepool(|_| {
            let url = NSURL::from_file_path(path).context("bad path")?;
            let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) };
            #[allow(deprecated)]
            let tracks = unsafe { asset.tracksWithMediaType(AVMediaTypeVideo.context("AVMediaTypeVideo")?) };
            let track = tracks.firstObject().with_context(|| format!("{}: no video track AVFoundation can read", path.display()))?;
            let size = unsafe { track.naturalSize() };
            let (width, height) = (size.width.round() as u32, size.height.round() as u32);
            ensure!(width > 0 && height > 0, "{}: empty video track", path.display());
            let fps = unsafe { track.nominalFrameRate() } as f64;
            #[allow(deprecated)]
            let duration = unsafe { asset.duration().seconds() };
            let (reader, output) = Self::start(&asset, &track, 0.0)?;
            Ok(VtReader {
                width,
                height,
                fps: if fps > 0.0 { fps } else { 30.0 },
                duration: if duration.is_finite() { duration } else { 0.0 },
                bt709: height >= 720,
                track,
                asset,
                reader,
                output,
                cache: None,
            })
        })
    }

    fn start(asset: &AVURLAsset, track: &AVAssetTrack, from: f64) -> Result<(Retained<AVAssetReader>, Retained<AVAssetReaderTrackOutput>)> {
        let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(asset) }.map_err(|e| ns_error(&e))?;
        let format = NSNumber::numberWithUnsignedInt(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        let yes = NSNumber::numberWithBool(true);
        let empty = NSDictionary::<NSString, AnyObject>::new();
        let settings = NSDictionary::<NSString, AnyObject>::from_slices(
            &[cf_key(unsafe { kCVPixelBufferPixelFormatTypeKey }), cf_key(unsafe { kCVPixelBufferMetalCompatibilityKey }), cf_key(unsafe {
                kCVPixelBufferIOSurfacePropertiesKey
            })],
            &[&format, &yes, &empty],
        );
        let output = objc_try("track output", || unsafe {
            AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(&settings))
        })?;
        // The frames go straight to the GPU; no need for AVFoundation to copy them for us.
        unsafe { output.setAlwaysCopiesSampleData(false) };
        ensure!(unsafe { reader.canAddOutput(&output) }, "AVAssetReader cannot output NV12 for this track");
        objc_try("addOutput", || unsafe { reader.addOutput(&output) })?;
        if from > 0.0 {
            let range = unsafe { CMTimeRange::new(CMTime::with_seconds(from, 600), kCMTimePositiveInfinity) };
            objc_try("setTimeRange", || unsafe { reader.setTimeRange(range) })?;
        }
        if !objc_try("startReading", || unsafe { reader.startReading() })? {
            let why = unsafe { reader.error() }.map(|e| ns_error(&e).to_string()).unwrap_or_else(|| "unknown error".into());
            bail!("AVAssetReader could not start: {why}");
        }
        Ok((reader, output))
    }

    /// Restarts decoding at `secs` (AVFoundation decodes from the previous keyframe and trims).
    pub fn seek(&mut self, secs: f64) -> Result<()> {
        unsafe { self.reader.cancelReading() };
        let (reader, output) = autoreleasepool(|_| Self::start(&self.asset, &self.track, secs.max(0.0)))?;
        self.reader = reader;
        self.output = output;
        Ok(())
    }

    /// Next frame, or `None` at the end of the clip.
    pub fn next_frame(&mut self, gpu: &Gpu) -> Result<Option<VtFrame>> {
        if self.cache.is_none() {
            self.cache = Some(texture_cache(gpu)?);
        }
        autoreleasepool(|_| loop {
            let Some(sample) = objc_try("copyNextSampleBuffer", || unsafe { self.output.copyNextSampleBuffer() })? else {
                if unsafe { self.reader.status() } == AVAssetReaderStatus::Failed {
                    let why = unsafe { self.reader.error() }.map(|e| ns_error(&e).to_string()).unwrap_or_default();
                    bail!("decode failed: {why}");
                }
                return Ok(None);
            };
            // Some sample buffers carry no image (e.g. markers): skip them.
            let Some(image) = (unsafe { sample.image_buffer() }) else { continue };
            let pts = unsafe { sample.presentation_time_stamp().seconds() };
            if let Some(m) = unsafe { image.attachment(kCVImageBufferYCbCrMatrixKey, std::ptr::null_mut()) } {
                self.bt709 = CFEqual(Some(&m), Some(unsafe { kCVImageBufferYCbCrMatrix_ITU_R_709_2 }.as_ref()));
            }
            let cache = self.cache.as_ref().unwrap();
            let (ty, cy, y) = plane(gpu, cache, &image, 0, MTLPixelFormat::R8Unorm, wgpu::TextureFormat::R8Unorm)?;
            let (tuv, cuv, uv) = plane(gpu, cache, &image, 1, MTLPixelFormat::RG8Unorm, wgpu::TextureFormat::Rg8Unorm)?;
            let on_gpu = CVPixelBufferGetIOSurface(Some(&image)).is_some();
            cache.flush(0);
            return Ok(Some(VtFrame { y, uv, pts, on_gpu, bt709: self.bt709, _planes: [ty, tuv], _cv: [cy, cuv], _buffer: image }));
        })
    }
}

fn texture_cache(gpu: &Gpu) -> Result<CFRetained<CVMetalTextureCache>> {
    let hal = unsafe { gpu.device.as_hal::<wgpu::hal::api::Metal>() }.context("wgpu device is not Metal")?;
    let mut cache: *mut CVMetalTextureCache = std::ptr::null_mut();
    let r = unsafe { CVMetalTextureCache::create(None, None, hal.raw_device(), None, NonNull::from(&mut cache)) };
    ensure!(r == kCVReturnSuccess, "CVMetalTextureCacheCreate failed ({r})");
    let cache = NonNull::new(cache).context("CVMetalTextureCacheCreate returned null")?;
    Ok(unsafe { CFRetained::from_raw(cache) })
}

/// Wraps plane `index` of `image` as a wgpu texture (no copy: the Metal texture aliases the IOSurface).
fn plane(
    gpu: &Gpu,
    cache: &CVMetalTextureCache,
    image: &CVImageBuffer,
    index: usize,
    mtl_format: MTLPixelFormat,
    format: wgpu::TextureFormat,
) -> Result<(wgpu::Texture, CFRetained<CVMetalTexture>, wgpu::TextureView)> {
    let (w, h) = (CVPixelBufferGetWidthOfPlane(image, index), CVPixelBufferGetHeightOfPlane(image, index));
    ensure!(w > 0 && h > 0, "pixel buffer has no plane {index} (not NV12?)");
    let mut out: *mut CVMetalTexture = std::ptr::null_mut();
    let r = unsafe { CVMetalTextureCache::create_texture_from_image(None, cache, image, None, mtl_format, w, h, index, NonNull::from(&mut out)) };
    ensure!(r == kCVReturnSuccess, "CVMetalTextureCacheCreateTextureFromImage plane {index} failed ({r})");
    let cv = unsafe { CFRetained::from_raw(NonNull::new(out).context("null CVMetalTexture")?) };
    let mtl = CVMetalTextureGetTexture(&cv).context("CVMetalTexture without MTLTexture")?;
    let size = wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 };
    let hal = unsafe {
        wgpu::hal::metal::Device::texture_from_raw(
            mtl,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            wgpu::hal::CopyExtent { width: size.width, height: size.height, depth: 1 },
        )
    };
    let tex = unsafe {
        gpu.device.create_texture_from_hal::<wgpu::hal::api::Metal>(
            hal,
            &wgpu::TextureDescriptor {
                label: Some("nv12 plane"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )
    };
    let view = tex.create_view(&Default::default());
    Ok((tex, cv, view))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blit::BlitKind;
    use crate::hap_tex::tests::{blit_to_rgba, fixture, mean_abs_diff};

    #[test]
    fn h264_frame0_matches_reference() {
        let gpu = Gpu::new().unwrap();
        let mut r = VtReader::open(&fixture("h264_320x240.mp4")).unwrap();
        assert_eq!((r.width, r.height), (320, 240));
        let f = r.next_frame(&gpu).unwrap().unwrap();
        let got = blit_to_rgba(&gpu, &[&f.y, &f.uv], BlitKind::Nv12 { bt709: f.bt709 }, [1.0, 1.0], 320, 240);
        let bgra = std::fs::read(fixture("h264_320x240_f0.bgra")).unwrap();
        let want: Vec<u8> = bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        let diff = mean_abs_diff(&got, &want);
        eprintln!("h264 frame 0: mean abs diff {diff:.3}, bt709 = {}", f.bt709);
        assert!(diff <= 3.0, "mean abs diff {diff} (bt709 = {})", f.bt709);
    }

    #[test]
    fn h264_frames_stay_on_gpu() {
        let gpu = Gpu::new().unwrap();
        let mut r = VtReader::open(&fixture("h264_320x240.mp4")).unwrap();
        let (mut n, mut gpu_frames, mut last) = (0, 0, -1.0);
        while let Some(f) = r.next_frame(&gpu).unwrap() {
            n += 1;
            gpu_frames += f.on_gpu as usize;
            assert!(f.pts > last, "pts not increasing: {} after {last}", f.pts);
            last = f.pts;
        }
        assert_eq!((n, gpu_frames), (30, 30));
    }

    #[test]
    fn seek_lands_near_target() {
        let gpu = Gpu::new().unwrap();
        let mut r = VtReader::open(&fixture("h264_320x240.mp4")).unwrap();
        r.seek(0.5).unwrap();
        let pts = r.next_frame(&gpu).unwrap().unwrap().pts;
        assert!((0.45..=0.55).contains(&pts), "pts after seek(0.5): {pts}");
        while r.next_frame(&gpu).unwrap().is_some() {}
        r.seek(0.0).unwrap();
        let pts = r.next_frame(&gpu).unwrap().unwrap().pts;
        assert!(pts.abs() < 1e-3, "loop back to frame 0, got pts {pts}");
    }

    #[test]
    fn prores_decodes_or_errors_cleanly() {
        let gpu = Gpu::new().unwrap();
        match VtReader::open(&fixture("prores_320x240.mov")) {
            Ok(mut r) => match r.next_frame(&gpu) {
                Ok(f) => eprintln!("prores: decoded = {}", f.is_some()),
                Err(e) => eprintln!("prores: clean error {e:#}"),
            },
            Err(e) => eprintln!("prores: clean open error {e:#}"),
        }
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(VtReader::open(&fixture("garbage.mov")).is_err());
        assert!(VtReader::open(&fixture("does_not_exist.mov")).is_err());
    }

    #[test]
    fn truncated_file_is_an_error_or_short() {
        // First 20 KB of a valid MP4: AVFoundation must refuse it or stop early, never abort.
        let data = std::fs::read(fixture("h264_320x240.mp4")).unwrap();
        let path = std::env::temp_dir().join("evj-m0-truncated.mp4");
        std::fs::write(&path, &data[..20_000]).unwrap();
        let gpu = Gpu::new().unwrap();
        match VtReader::open(&path) {
            Ok(mut r) => {
                let mut n = 0;
                let end = loop {
                    match r.next_frame(&gpu) {
                        Ok(Some(_)) => n += 1,
                        other => break other.map(|_| ()),
                    }
                    assert!(n <= 30);
                };
                eprintln!("truncated: opened, {n} frames, then {end:?}");
            }
            Err(e) => eprintln!("truncated: open error {e:#}"),
        }
    }
}
