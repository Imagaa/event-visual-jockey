//! One decoder thread per playing clip, frames handed over through a small bounded channel.
//!
//! Random-access sources (HAP, images) decode what the engine asks for via [`ClipPlayer::request`]
//! plus a short look-ahead in the playing direction. Sequential sources (the system decoder — Media
//! Foundation on Windows, AVFoundation on macOS — and FFmpeg) decode forward on their own, looping
//! or ending with [`Msg::End`].
use crate::hap::{HapFormat, HapReader, is_hap};
use crate::image::{is_image, load_image};
use crate::mov::read_video_track;
use crate::platform::{DeviceHandle, NativeVideo, VideoFrame, init_thread};
use anyhow::{Result, anyhow, bail};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
#[cfg(windows)]
use windows::Win32::Media::MediaFoundation::IMFSample;

/// Largest still-image side; bigger photos are scaled down on load.
const MAX_IMAGE_SIDE: u32 = 4096;
/// Frames decoded beyond the requested one (random access).
const LOOK_AHEAD: u64 = 2;
const NO_REQUEST: u64 = u64::MAX;
/// How long a HAP decoder waits for a free staging slot before sending a plain frame.
#[cfg(target_os = "macos")]
const SLOT_WAIT: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderKind {
    Hap,
    Image,
    /// The Windows system decoder.
    MediaFoundation,
    /// The macOS system decoder (VideoToolbox underneath).
    AvFoundation,
    Ffmpeg,
    /// Sound only (MP3, WAV, ...): nothing to show.
    Audio,
    /// An EVJ slide animation package (`.evjanim`, rendered on the CPU).
    Slides,
}

#[derive(Debug, Clone)]
pub struct ClipInfo {
    pub kind: DecoderKind,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub frame_count: Option<u64>,
    /// YUV matrix of NV12 GPU frames (system decoder only).
    pub bt709: bool,
    /// Seconds; 0 for stills.
    pub duration: f64,
    /// Frames can be requested in any order (HAP, images).
    pub random_access: bool,
    /// The file has an audio track (played by the audio engine, not here).
    pub has_audio: bool,
}

pub enum FrameData {
    Bc { format: HapFormat, data: Vec<u8> },
    /// NV12 in a decoder-owned D3D11 texture (array slice `subresource`); keep `sample` alive until copied.
    #[cfg(windows)]
    Gpu { texture: ID3D11Texture2D, subresource: u32, sample: IMFSample },
    /// NV12 planes on the wgpu device; keep the frame alive until the GPU work that samples it is done.
    #[cfg(target_os = "macos")]
    Gpu { frame: crate::avf::GpuFrame },
    /// A HAP frame the decoder thread wrote straight into a staging slot (macOS, clip opened with
    /// a device): record its upload with [`ClipPlayer::staging`]. Dropping it unused frees the slot.
    #[cfg(target_os = "macos")]
    Staged { slot: evj_gpu::Staged, format: HapFormat },
    Bgra { data: Vec<u8> },
}

pub struct Frame {
    pub index: u64,
    pub pts: f64,
    pub data: FrameData,
}

// macOS: a GPU frame holds two wgpu textures by value; one move per frame, not worth a box.
#[cfg_attr(target_os = "macos", allow(clippy::large_enum_variant))]
pub enum Msg {
    Frame(Frame),
    /// A non-looping sequential clip reached its end.
    End,
}

// SAFETY: D3D11 (multithread-protected device) and Media Foundation objects are free-threaded.
#[cfg(windows)]
unsafe impl Send for Msg {}
struct SendDevice(Option<DeviceHandle>);
#[cfg(windows)]
unsafe impl Send for SendDevice {}

struct Request {
    index: AtomicU64,
    backward: AtomicBool,
}

pub struct ClipPlayer {
    pub info: ClipInfo,
    pub frames: Receiver<Result<Msg>>,
    /// macOS, HAP opened with a device: the render-thread end of the staging ring the decoder
    /// thread fills ([`FrameData::Staged`] frames are copied with it).
    #[cfg(target_os = "macos")]
    pub staging: Option<evj_gpu::StagingConsumer>,
    request: Arc<Request>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ClipPlayer {
    /// Random-access sources: decode `index` next, then look ahead in the playing direction.
    pub fn request(&self, index: u64, forward: bool) {
        self.request.backward.store(!forward, Ordering::Relaxed);
        self.request.index.store(index, Ordering::Relaxed);
    }
}

impl Drop for ClipPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        while self.frames.try_recv().is_ok() {} // unblock a producer waiting on a full channel
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// One per decoder thread, never moved after opening.
#[cfg_attr(target_os = "macos", allow(clippy::large_enum_variant))]
enum Source {
    Hap(HapReader),
    Image(Option<(u32, u32, Vec<u8>)>),
    Native(NativeVideo),
    #[cfg(feature = "ffmpeg")]
    Ff(crate::ff::FfVideo),
    Anim(Box<crate::anim::AnimSource>),
    AudioOnly,
}

/// What the system decoder reports itself as.
#[cfg(windows)]
const NATIVE_KIND: DecoderKind = DecoderKind::MediaFoundation;
#[cfg(target_os = "macos")]
const NATIVE_KIND: DecoderKind = DecoderKind::AvFoundation;

fn open_source(path: &Path, device: Option<&DeviceHandle>) -> Result<(Source, ClipInfo)> {
    if crate::anim::is_anim(path) {
        let a = crate::anim::AnimSource::open(path)?;
        let info = ClipInfo {
            kind: DecoderKind::Slides,
            width: a.width,
            height: a.height,
            fps: a.fps,
            frame_count: None,
            bt709: false,
            duration: a.duration,
            random_access: false,
            has_audio: false,
        };
        return Ok((Source::Anim(Box::new(a)), info));
    }
    if is_image(path) {
        let (w, h, px) = load_image(path, MAX_IMAGE_SIDE)?;
        let info = ClipInfo {
            kind: DecoderKind::Image,
            width: w,
            height: h,
            fps: 1.0,
            frame_count: Some(1),
            bt709: false,
            duration: 0.0,
            random_access: true,
            has_audio: false,
        };
        return Ok((Source::Image(Some((w, h, px))), info));
    }
    if let Ok(track) = read_video_track(path) {
        if is_hap(&track.codec) {
            let r = HapReader::open(path)?;
            let n = track.samples.len() as u64;
            let info = ClipInfo {
                kind: DecoderKind::Hap,
                width: track.width,
                height: track.height,
                fps: track.fps(),
                frame_count: Some(n),
                bt709: false,
                duration: n as f64 / track.fps(),
                random_access: true,
                has_audio: false,
            };
            return Ok((Source::Hap(r), info));
        }
    }
    // A device without video support (WARP, odd drivers) → retry with software decode.
    let native = NativeVideo::open(path, device).or_else(|e| if device.is_some() { NativeVideo::open(path, None) } else { Err(e) });
    let native_err = match native {
        Ok(v) => {
            let info = ClipInfo {
                kind: NATIVE_KIND,
                width: v.width,
                height: v.height,
                fps: v.fps,
                frame_count: None,
                bt709: v.bt709,
                duration: v.duration,
                random_access: false,
                has_audio: false,
            };
            return Ok((Source::Native(v), info));
        }
        Err(e) => e,
    };
    #[cfg(feature = "ffmpeg")]
    if let Ok(v) = crate::ff::FfVideo::open(path) {
        let info = ClipInfo {
            kind: DecoderKind::Ffmpeg,
            width: v.width,
            height: v.height,
            fps: v.fps,
            frame_count: None,
            bt709: false,
            duration: v.duration,
            random_access: false,
            has_audio: false,
        };
        return Ok((Source::Ff(v), info));
    }
    // A video track nobody here can decode: say so, rather than playing its sound on a blank
    // layer as an audio-only clip.
    if read_video_track(path).is_ok() {
        bail!("no decoder for the video in {}: {native_err:#}", path.display());
    }
    if crate::audio::has_audio(path) {
        let duration = crate::audio::AudioDecoder::open(path, 48_000).map_or(0.0, |d| d.duration);
        let info = ClipInfo {
            kind: DecoderKind::Audio,
            width: 0,
            height: 0,
            fps: 30.0,
            frame_count: None,
            bt709: false,
            duration,
            random_access: false,
            has_audio: true,
        };
        return Ok((Source::AudioOnly, info));
    }
    bail!("no decoder for {}: {native_err:#}", path.display())
}

/// Opens `path` on its own decoder thread. `looping` only affects sequential sources.
pub fn open_clip(path: &Path, device: Option<DeviceHandle>, looping: bool) -> Result<ClipPlayer> {
    open_clip_at(path, device, looping, 0.0)
}

/// Where a clip starts: seconds, or a fraction of its length (in points: the length is only
/// known once the file is open).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StartAt {
    Secs(f64),
    Fraction(f64),
}

impl StartAt {
    pub fn secs(self, duration: f64) -> f64 {
        match self {
            StartAt::Secs(s) => s.max(0.0),
            StartAt::Fraction(f) => (f.clamp(0.0, 1.0) * duration.max(0.0)).max(0.0),
        }
    }
}

/// Like [`open_clip`], sequential sources starting at `start` seconds.
pub fn open_clip_at(path: &Path, device: Option<DeviceHandle>, looping: bool, start: f64) -> Result<ClipPlayer> {
    open_clip_from(path, device, looping, StartAt::Secs(start))
}

/// Like [`open_clip`], sequential sources starting at `start`.
pub fn open_clip_from(path: &Path, device: Option<DeviceHandle>, looping: bool, start: StartAt) -> Result<ClipPlayer> {
    let (info_tx, info_rx) = sync_channel::<Result<Opened>>(1);
    // Small on purpose: the MF surface pool is small, holding more GPU samples stalls the decoder.
    let (tx, frames) = sync_channel(3);
    let stop = Arc::new(AtomicBool::new(false));
    let request = Arc::new(Request { index: AtomicU64::new(NO_REQUEST), backward: AtomicBool::new(false) });
    let (path, device, stop2, request2) = (path.to_path_buf(), SendDevice(device), stop.clone(), request.clone());
    let thread = std::thread::Builder::new().name("evj-decoder".into()).spawn(move || {
        let device = device;
        let ctx = Ctx { info_tx: &info_tx, tx: &tx, stop: &stop2, request: &request2, looping, start };
        let result = catch_unwind(AssertUnwindSafe(|| decode_loop(&path, device.0.as_ref(), &ctx)));
        let err = match result {
            Ok(Ok(())) => return,
            Ok(Err(e)) => e,
            Err(_) => anyhow!("decoder panicked"),
        };
        // Whichever side is still listening gets the error.
        let _ = info_tx.try_send(Err(anyhow!("{err:#}")));
        let _ = tx.send(Err(err));
    })?;
    let opened = info_rx.recv().map_err(|_| anyhow!("decoder thread exited"))??;
    Ok(ClipPlayer {
        info: opened.info,
        frames,
        #[cfg(target_os = "macos")]
        staging: opened.staging,
        request,
        stop,
        thread: Some(thread),
    })
}

/// What the decoder thread reports once the file is open.
struct Opened {
    info: ClipInfo,
    #[cfg(target_os = "macos")]
    staging: Option<evj_gpu::StagingConsumer>,
}

struct Ctx<'a> {
    info_tx: &'a SyncSender<Result<Opened>>,
    tx: &'a SyncSender<Result<Msg>>,
    stop: &'a AtomicBool,
    request: &'a Request,
    looping: bool,
    start: StartAt,
}

impl Ctx<'_> {
    fn running(&self) -> bool {
        !self.stop.load(Ordering::Relaxed)
    }
    /// false once the player is gone.
    fn send(&self, msg: Msg) -> bool {
        self.tx.send(Ok(msg)).is_ok()
    }
    fn idle(&self) {
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn decode_loop(path: &Path, device: Option<&DeviceHandle>, ctx: &Ctx) -> Result<()> {
    init_thread()?;
    let (source, mut info) = open_source(path, device)?;
    if info.kind != DecoderKind::Image && info.kind != DecoderKind::Audio {
        info.has_audio = crate::audio::has_audio(path);
    }
    let mut hap_out = HapOut::Bytes;
    #[cfg(target_os = "macos")]
    let mut staging = None;
    #[cfg(target_os = "macos")]
    if let (Source::Hap(r), Some(gpu)) = (&source, device) {
        let (out, consumer) = HapOut::staging(gpu, &r.track)?;
        (hap_out, staging) = (out, Some(consumer));
    }
    let _ = ctx.info_tx.send(Ok(Opened {
        info: info.clone(),
        #[cfg(target_os = "macos")]
        staging,
    }));
    match source {
        Source::Image(mut img) => {
            if let Some((_, _, data)) = img.take() {
                if !ctx.send(Msg::Frame(Frame { index: 0, pts: 0.0, data: FrameData::Bgra { data } })) {
                    return Ok(());
                }
            }
            while ctx.running() {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }
        Source::Hap(mut r) => random_access_loop(&mut r, &mut hap_out, &info, ctx),
        Source::AudioOnly => {
            while ctx.running() {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }
        Source::Native(mut v) => {
            let start = ctx.start.secs(info.duration);
            if start > 0.0 {
                v.seek(start)?;
            }
            sequential_loop(&mut v, &info, ctx)
        }
        #[cfg(feature = "ffmpeg")]
        Source::Ff(mut v) => sequential_loop(&mut v, &info, ctx),
        Source::Anim(mut a) => {
            let start = ctx.start.secs(info.duration);
            if start > 0.0 {
                a.seek(start);
            }
            sequential_loop(&mut *a, &info, ctx)
        }
    }
}

/// How HAP frames leave the decoder thread.
enum HapOut {
    /// A `Vec` per frame ([`FrameData::Bc`]), uploaded by the render thread.
    Bytes,
    /// Written into staging slots at the upload pitch ([`FrameData::Staged`]).
    #[cfg(target_os = "macos")]
    Staging {
        gpu: DeviceHandle,
        producer: evj_gpu::StagingProducer,
        /// Snappy reads back what it writes: decompress into ordinary memory, then stream it into
        /// the (write-combined) slot once.
        scratch: Vec<u8>,
        row_bytes: usize,
        pitch: u32,
    },
}

impl HapOut {
    /// A staging ring sized for `track`'s frames, split: the decoder keeps the producer.
    #[cfg(target_os = "macos")]
    fn staging(gpu: &DeviceHandle, track: &crate::mov::MovTrack) -> Result<(HapOut, evj_gpu::StagingConsumer)> {
        let block = if &track.codec == b"Hap1" { HapFormat::Bc1 } else { HapFormat::Bc3 }.block_bytes();
        let row_bytes = track.width.div_ceil(4) as usize * block;
        let rows = track.height.div_ceil(4) as usize;
        anyhow::ensure!(row_bytes > 0 && rows > 0, "HAP frame size {}×{}", track.width, track.height);
        let pitch = evj_gpu::staging_pitch(row_bytes as u32);
        let ring = evj_gpu::StagingRing::new(gpu, pitch as u64 * rows as u64, evj_gpu::DEFAULT_SLOTS);
        let (producer, consumer) = ring.split();
        let scratch = vec![0; row_bytes * rows];
        Ok((HapOut::Staging { gpu: gpu.clone(), producer, scratch, row_bytes, pitch }, consumer))
    }

    /// Frame `index`, or None when the player stopped while waiting for a free slot.
    #[cfg_attr(windows, allow(unused_variables))]
    fn frame(&mut self, r: &mut HapReader, index: u64, ctx: &Ctx) -> Result<Option<FrameData>> {
        match self {
            HapOut::Bytes => {
                let mut data = Vec::new(); // ponytail: per-frame allocation, pool buffers if it shows in profiles
                let format = r.read_frame(index as usize, &mut data)?;
                Ok(Some(FrameData::Bc { format, data }))
            }
            #[cfg(target_os = "macos")]
            HapOut::Staging { gpu, producer, scratch, row_bytes, pitch } => {
                // Every slot can be held by the engine (frame cache, scrubbing): wait about a
                // frame for one, then hand this frame over as plain BC data instead of freezing.
                let deadline = std::time::Instant::now() + SLOT_WAIT;
                let slot = loop {
                    if gpu.lost() {
                        break None;
                    }
                    if let Some(s) = producer.slot() {
                        break Some(s);
                    }
                    if !ctx.running() {
                        return Ok(None);
                    }
                    if std::time::Instant::now() >= deadline {
                        let mut data = Vec::new();
                        let format = r.read_frame(index as usize, &mut data)?;
                        return Ok(Some(FrameData::Bc { format, data }));
                    }
                    ctx.idle();
                };
                let Some(mut slot) = slot else {
                    // The device is gone (its buffers too): plain frames until the engine rebuilds.
                    *self = HapOut::Bytes;
                    return self.frame(r, index, ctx);
                };
                let format = r.read_frame_into(index as usize, scratch)?;
                anyhow::ensure!(
                    crate::hap::texture_len(format, r.track.width, r.track.height) == scratch.len(),
                    "HAP frame {index}: {format:?} does not match the clip's codec"
                );
                let len = slot.write_rows(scratch, *row_bytes, *pitch as usize)?;
                Ok(Some(FrameData::Staged { slot: producer.publish(slot, len, *pitch), format }))
            }
        }
    }
}

fn random_access_loop(r: &mut HapReader, out: &mut HapOut, info: &ClipInfo, ctx: &Ctx) -> Result<()> {
    let n = info.frame_count.unwrap_or(1).max(1);
    let frame_dur = 1.0 / info.fps;
    let mut sent: VecDeque<u64> = VecDeque::new();
    let mut last_want = NO_REQUEST;
    while ctx.running() {
        let want = ctx.request.index.load(Ordering::Relaxed);
        if want == NO_REQUEST {
            ctx.idle();
            continue;
        }
        let want = want % n;
        if want != last_want && !sent.contains(&want) {
            sent.clear(); // jumped: earlier look-ahead is stale
        }
        last_want = want;
        let back = ctx.request.backward.load(Ordering::Relaxed);
        let next = (0..=LOOK_AHEAD.min(n - 1))
            .map(|k| if back { (want + n - k) % n } else { (want + k) % n })
            .find(|i| !sent.contains(i));
        let Some(index) = next else {
            ctx.idle();
            continue;
        };
        let Some(data) = out.frame(r, index, ctx)? else { break };
        if !ctx.send(Msg::Frame(Frame { index, pts: index as f64 * frame_dur, data })) {
            break;
        }
        sent.push_back(index);
        if sent.len() > 2 * LOOK_AHEAD as usize + 2 {
            sent.pop_front();
        }
    }
    Ok(())
}

/// Forward-only decoders.
trait Sequential {
    fn next(&mut self) -> Result<Option<(FrameData, f64)>>;
    fn rewind(&mut self) -> Result<()>;
    /// The engine needs frame `index` now; sources that can jump for free skip ahead.
    fn catch_up(&mut self, _index: u64) {}
}

impl Sequential for NativeVideo {
    fn next(&mut self) -> Result<Option<(FrameData, f64)>> {
        Ok(self.next_frame()?.map(|(f, pts)| {
            let data = match f {
                #[cfg(windows)]
                VideoFrame::Gpu { texture, subresource, sample } => FrameData::Gpu { texture, subresource, sample },
                #[cfg(target_os = "macos")]
                VideoFrame::Gpu(frame) => FrameData::Gpu { frame },
                VideoFrame::Cpu { data } => FrameData::Bgra { data },
            };
            (data, pts)
        }))
    }
    fn rewind(&mut self) -> Result<()> {
        NativeVideo::rewind(self)
    }
}

impl Sequential for crate::anim::AnimSource {
    fn next(&mut self) -> Result<Option<(FrameData, f64)>> {
        Ok(self.next_frame()?.map(|(data, pts)| (FrameData::Bgra { data }, pts)))
    }
    fn rewind(&mut self) -> Result<()> {
        self.seek(0.0);
        Ok(())
    }
    fn catch_up(&mut self, index: u64) {
        crate::anim::AnimSource::catch_up(self, index);
    }
}

#[cfg(feature = "ffmpeg")]
impl Sequential for crate::ff::FfVideo {
    fn next(&mut self) -> Result<Option<(FrameData, f64)>> {
        let mut data = Vec::new();
        Ok(self.next_frame(&mut data)?.map(|pts| (FrameData::Bgra { data }, pts)))
    }
    fn rewind(&mut self) -> Result<()> {
        crate::ff::FfVideo::rewind(self)
    }
}

/// Forward-only decoding with loop offset so `pts` keeps increasing across loops.
fn sequential_loop(s: &mut impl Sequential, info: &ClipInfo, ctx: &Ctx) -> Result<()> {
    let frame_dur = 1.0 / info.fps;
    let (mut index, mut loop_offset, mut last_pts) = (0u64, 0.0, 0.0);
    while ctx.running() {
        // Catch-up is for clips played once (slides): a looping clip's clock keeps growing past
        // the end, and jumping there after every rewind would never send a frame again.
        let want = ctx.request.index.load(Ordering::Relaxed);
        if want != NO_REQUEST && !ctx.looping {
            s.catch_up(want);
        }
        match s.next()? {
            Some((data, pts)) => {
                last_pts = pts;
                if !ctx.send(Msg::Frame(Frame { index, pts: loop_offset + pts, data })) {
                    break;
                }
                index += 1;
            }
            None if index == 0 => bail!("video has no frames"),
            None if ctx.looping => {
                loop_offset += last_pts + frame_dur;
                s.rewind()?;
            }
            None => {
                if !ctx.send(Msg::End) {
                    break;
                }
                while ctx.running() {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    Ok(())
}
