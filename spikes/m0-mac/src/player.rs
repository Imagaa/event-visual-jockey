//! A layer = one clip with its own decoder thread. Frames travel to the render thread through
//! a channel of capacity 3; the render thread shows the newest frame whose time has come.
use crate::blit::BlitKind;
use crate::gpu::Gpu;
use crate::hap_tex::{HapSource, blit_kind, hap_texture};
use crate::upload::{Consumer, Payload, Upload, pair};
use crate::vt::{VtFrame, VtReader};
use anyhow::{Context, Result};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::thread::JoinHandle;
use std::time::Instant;

pub const QUEUE: usize = 3;
/// A frame is due when its time is within this of the clock (absorbs vsync jitter).
const EARLY: f64 = 0.002;

/// What the compositor draws for a layer.
pub struct LayerFrame<'a> {
    pub views: Vec<&'a wgpu::TextureView>,
    pub kind: BlitKind,
    pub uv_scale: [f32; 2],
}

enum Msg<T> {
    Frame { time: f64, frame: T },
    Error(String),
}

struct HapLayer {
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    kind: BlitKind,
    uv: [f32; 2],
    rx: Receiver<Msg<Payload>>,
    ahead: Option<Msg<Payload>>,
    consumer: Consumer,
}

struct VtLayer {
    rx: Receiver<Msg<VtFrame>>,
    ahead: Option<Msg<VtFrame>>,
    current: Option<Arc<VtFrame>>,
}

enum Kind {
    Hap(HapLayer),
    Vt(VtLayer),
}

pub struct Layer {
    pub name: String,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    /// Render frames on which the decoder had not delivered the frame that was due.
    pub late: u64,
    /// Frames put on screen.
    pub shown: u64,
    pub error: Option<String>,
    gpu: Gpu,
    shown_time: Option<f64>,
    kind: Kind,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Layer {
    /// HAP (by fourcc) goes through the HAP decoder and BC textures; anything else through AVFoundation.
    pub fn open(gpu: &Gpu, path: &Path, upload: Upload) -> Result<Layer> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stop = Arc::new(AtomicBool::new(false));
        let is_hap = crate::mov::read_video_track(path).map(|t| crate::hap::is_hap(&t.codec)).unwrap_or(false);
        let (kind, fps, width, height);
        let thread;
        if is_hap {
            let mut src = HapSource::open(path).with_context(|| name.clone())?;
            let tex = hap_texture(gpu, &src);
            let (mut producer, consumer) = pair(gpu, upload, src.format, src.width, src.height);
            let (tx, rx) = sync_channel::<Msg<Payload>>(QUEUE);
            (fps, width, height) = (src.fps, src.width, src.height);
            kind = Kind::Hap(HapLayer {
                view: tex.create_view(&Default::default()),
                tex,
                kind: blit_kind(src.format),
                uv: src.uv_scale(),
                rx,
                ahead: None,
                consumer,
            });
            let stop = stop.clone();
            thread = std::thread::Builder::new().name(format!("hap {name}")).spawn(move || {
                let mut n = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    let index = (n % src.frames as u64) as usize;
                    let msg = match producer.produce(&stop, |buf| src.read(index, buf)) {
                        Ok(Some(p)) => Msg::Frame { time: n as f64 / src.fps, frame: p },
                        Ok(None) => break,
                        Err(e) => Msg::Error(format!("{e:#}")),
                    };
                    let failed = matches!(msg, Msg::Error(_));
                    if send(&tx, msg, &stop).is_err() || failed {
                        break;
                    }
                    n += 1;
                }
            })?;
        } else {
            let mut reader = VtReader::open(path).with_context(|| name.clone())?;
            let (tx, rx) = sync_channel::<Msg<VtFrame>>(QUEUE);
            (fps, width, height) = (reader.fps, reader.width, reader.height);
            kind = Kind::Vt(VtLayer { rx, ahead: None, current: None });
            let (stop, gpu) = (stop.clone(), gpu.clone());
            thread = std::thread::Builder::new().name(format!("vt {name}")).spawn(move || {
                let (mut base, mut last) = (0.0, 0.0);
                while !stop.load(Ordering::Relaxed) {
                    let msg = match reader.next_frame(&gpu) {
                        Ok(Some(f)) => {
                            last = f.pts;
                            Msg::Frame { time: base + f.pts, frame: f }
                        }
                        Ok(None) => {
                            // Loop: the next pass starts one frame after the last one.
                            base += last + 1.0 / reader.fps;
                            match reader.seek(0.0) {
                                Ok(()) => continue,
                                Err(e) => Msg::Error(format!("loop: {e:#}")),
                            }
                        }
                        Err(e) => Msg::Error(format!("{e:#}")),
                    };
                    let failed = matches!(msg, Msg::Error(_));
                    if send(&tx, msg, &stop).is_err() || failed {
                        break;
                    }
                }
            })?;
        }
        Ok(Layer { name, fps, width, height, late: 0, shown: 0, error: None, gpu: gpu.clone(), shown_time: None, kind, stop, thread: Some(thread) })
    }

    /// Takes the newest frame that is due at `secs` (HAP: uploads it — `Staging` records the
    /// copy into `enc`). Returns the render-thread upload time in ms.
    pub fn prepare(&mut self, enc: &mut wgpu::CommandEncoder, secs: f64) -> f64 {
        let t0 = Instant::now();
        let mut error = None;
        let mut shown_now = None;
        match &mut self.kind {
            Kind::Hap(h) => {
                let mut due: Option<(f64, Payload)> = None;
                while let Some(msg) = h.ahead.take().or_else(|| next(&h.rx, &mut error)) {
                    match msg {
                        Msg::Frame { time, .. } if time > secs + EARLY => {
                            h.ahead = Some(msg);
                            break;
                        }
                        Msg::Frame { time, frame } => {
                            if let Some((_, old)) = due.replace((time, frame)) {
                                h.consumer.discard(old);
                            }
                        }
                        Msg::Error(e) => error = Some(e),
                    }
                }
                if let Some((time, p)) = due {
                    h.consumer.upload(&self.gpu, enc, &h.tex, p);
                    shown_now = Some(time);
                }
            }
            Kind::Vt(v) => {
                let mut due = None;
                while let Some(msg) = v.ahead.take().or_else(|| next(&v.rx, &mut error)) {
                    match msg {
                        Msg::Frame { time, .. } if time > secs + EARLY => {
                            v.ahead = Some(msg);
                            break;
                        }
                        Msg::Frame { time, frame } => due = Some((time, frame)),
                        Msg::Error(e) => error = Some(e),
                    }
                }
                if let Some((time, f)) = due {
                    v.current = Some(Arc::new(f));
                    shown_now = Some(time);
                }
            }
        }
        if let Some(time) = shown_now {
            self.shown_time = Some(time);
            self.shown += 1;
        }
        if error.is_some() {
            self.error = error;
        }
        // Late: the frame on screen should already have been replaced.
        if self.error.is_none() && self.shown_time.is_some_and(|s| secs - s > 1.0 / self.fps + EARLY) {
            self.late += 1;
        }
        t0.elapsed().as_secs_f64() * 1000.0
    }

    /// The frame to draw, once the first one has arrived.
    pub fn frame(&self) -> Option<LayerFrame<'_>> {
        self.shown_time?;
        match &self.kind {
            Kind::Hap(h) => Some(LayerFrame { views: vec![&h.view], kind: h.kind, uv_scale: h.uv }),
            Kind::Vt(v) => {
                let f = v.current.as_ref()?;
                Some(LayerFrame { views: vec![&f.y, &f.uv], kind: BlitKind::Nv12 { bt709: f.bt709 }, uv_scale: [1.0, 1.0] })
            }
        }
    }

    /// GPU-aliased decoder frames that this frame's submit reads: keep them alive until it completes.
    pub fn in_use(&self) -> Option<Arc<VtFrame>> {
        match &self.kind {
            Kind::Vt(v) => v.current.clone(),
            Kind::Hap(_) => None,
        }
    }

    pub fn after_submit(&mut self) {
        if let Kind::Hap(h) = &mut self.kind {
            h.consumer.after_submit();
        }
    }

    /// True once the first frame is in the queue (used to start the clock after warm-up).
    pub fn primed(&mut self) -> bool {
        let mut error = None;
        let ready = match &mut self.kind {
            Kind::Hap(h) => h.ahead.is_some() || {
                h.ahead = next(&h.rx, &mut error);
                h.ahead.is_some()
            },
            Kind::Vt(v) => v.ahead.is_some() || {
                v.ahead = next(&v.rx, &mut error);
                v.ahead.is_some()
            },
        };
        if error.is_some() {
            self.error = error;
        }
        ready || self.error.is_some()
    }

    pub fn upload_mode(&self) -> Option<Upload> {
        match &self.kind {
            Kind::Hap(h) => Some(h.consumer.mode()),
            Kind::Vt(_) => None,
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Unblock a decoder waiting on a full queue.
        match &mut self.kind {
            Kind::Hap(h) => while h.rx.try_recv().is_ok() {},
            Kind::Vt(v) => while v.rx.try_recv().is_ok() {},
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn next<T>(rx: &Receiver<Msg<T>>, error: &mut Option<String>) -> Option<Msg<T>> {
    match rx.try_recv() {
        Ok(m) => Some(m),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            error.get_or_insert_with(|| "decoder stopped".into());
            None
        }
    }
}

/// Blocking send that gives up when `stop` is raised.
fn send<T>(tx: &SyncSender<Msg<T>>, mut msg: Msg<T>, stop: &AtomicBool) -> Result<(), ()> {
    loop {
        match tx.try_send(msg) {
            Ok(()) => return Ok(()),
            Err(std::sync::mpsc::TrySendError::Full(m)) => {
                if stop.load(Ordering::Relaxed) {
                    return Err(());
                }
                msg = m;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => return Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hap_tex::tests::fixture;

    fn play(path: &str, upload: Upload, secs: f64) -> Layer {
        let gpu = Gpu::new().unwrap();
        let mut layer = Layer::open(&gpu, &fixture(path), upload).unwrap();
        let t0 = Instant::now();
        while !layer.primed() {
            assert!(t0.elapsed().as_secs() < 5, "no first frame");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let start = Instant::now();
        while start.elapsed().as_secs_f64() < secs {
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            layer.prepare(&mut enc, start.elapsed().as_secs_f64());
            assert!(layer.frame().is_some() || layer.shown == 0);
            gpu.queue.submit([enc.finish()]);
            layer.after_submit();
            gpu.device.poll(wgpu::PollType::Poll).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        layer
    }

    #[test]
    fn hap_layer_plays_and_loops() {
        for upload in [Upload::Write, Upload::Staging] {
            // The fixture is a few frames long: 1.5 s of playback must loop it.
            let l = play("hap1_64x48.mov", upload, 1.5);
            assert!(l.error.is_none(), "{:?}", l.error);
            assert!(l.shown >= 10, "{upload:?}: only {} frames shown", l.shown);
        }
    }

    #[test]
    fn vt_layer_plays_and_loops() {
        let l = play("h264_320x240.mp4", Upload::Write, 1.5);
        assert!(l.error.is_none(), "{:?}", l.error);
        assert!(l.shown >= 30, "only {} frames shown", l.shown);
    }

    #[test]
    fn broken_file_does_not_open() {
        let gpu = Gpu::new().unwrap();
        assert!(Layer::open(&gpu, &fixture("garbage.mov"), Upload::Write).is_err());
    }
}
