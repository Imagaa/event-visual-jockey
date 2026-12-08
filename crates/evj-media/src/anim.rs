//! `.evjanim` slide packages (EVJ's own PPTX engine) as a sequential video source: frames are
//! rendered on the decoder thread by `evj_pptx`'s player (pure function of time, so seeking is
//! instant); embedded videos are decoded by the system decoder (Media Foundation / AVFoundation)
//! without a device, so as CPU frames, and composited in.
use crate::platform::{NativeVideo, VideoFrame};
use anyhow::Result;
use evj_pptx::anim::player::{Player, VideoFrame as AnimFrame};
use evj_pptx::tiny_skia::Pixmap;
use std::path::{Path, PathBuf};

pub fn is_anim(path: &Path) -> bool {
    evj_pptx::anim::package::is_package(path)
}

/// Length (s) of a package's built-in slide transition (0 when it has none).
pub fn transition_secs(path: &Path) -> f64 {
    evj_pptx::anim::package::read_manifest(path).ok().and_then(|m| m.transition).map_or(0.0, |t| t.dur.max(0.0))
}

/// Slide time (s) at which a package's sound (its first embedded video) starts; None = silent.
pub fn sound_start(path: &Path) -> Option<f64> {
    evj_pptx::anim::package::first_video(path).map(|(_, start)| start)
}

/// One embedded video of the slide.
struct Embedded {
    file: PathBuf,
    start: f64,
    video: Option<NativeVideo>,
    failed: bool,
    /// Last decoded frame: tight BGRA, width, height, and its time in the video.
    frame: Option<(Vec<u8>, u32, u32)>,
    pts: f64,
    seek_to: Option<f64>,
}

pub struct AnimSource {
    player: Player,
    canvas: Pixmap,
    pub fps: f64,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    index: u64,
    embedded: Vec<Option<Embedded>>,
    /// Last rendered frame (time, BGRA): reused once nothing moves any more.
    last: Option<(f64, Vec<u8>)>,
}

impl AnimSource {
    pub fn open(path: &Path) -> Result<AnimSource> {
        let player = Player::open(path)?;
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let (width, height) = (player.width(), player.height());
        let canvas = Pixmap::new(width, height).ok_or_else(|| anyhow::anyhow!("animation size {width}x{height}"))?;
        let fps = player.manifest.fps.clamp(1.0, 120.0);
        let duration = player.manifest.duration.max(0.0);
        let embedded = player
            .manifest
            .layers
            .iter()
            .map(|l| l.video.as_ref().map(|v| Embedded { file: dir.join(&v.file), start: v.start, video: None, failed: false, frame: None, pts: -1.0, seek_to: None }))
            .collect();
        Ok(AnimSource { player, canvas, fps, duration, width, height, index: 0, embedded, last: None })
    }

    /// The engine shows frame `index` now: skip the frames before it instead of drawing them
    /// late (a slow frame — e.g. a large embedded video — must not slow the clock down).
    pub fn catch_up(&mut self, index: u64) {
        if index > self.index {
            self.index = index;
        }
    }

    /// Next frames start at `secs`.
    pub fn seek(&mut self, secs: f64) {
        self.index = (secs.max(0.0) * self.fps).floor() as u64;
        self.last = None;
        for e in self.embedded.iter_mut().flatten() {
            e.seek_to = Some((secs - e.start).max(0.0));
        }
    }

    fn video_playing(&self, t: f64) -> bool {
        self.embedded.iter().flatten().any(|e| t >= e.start && !e.failed)
    }

    /// Decodes each embedded video up to its time at slide time `t`.
    fn pull_videos(&mut self, t: f64) {
        for e in self.embedded.iter_mut().flatten() {
            let local = t - e.start;
            if local < 0.0 || e.failed {
                continue;
            }
            if e.video.is_none() {
                match NativeVideo::open(&e.file, None) {
                    Ok(v) => e.video = Some(v),
                    Err(err) => {
                        evj_core::log::warn("slides", &format!("{}: {err:#}", e.file.display()));
                        e.failed = true;
                        continue;
                    }
                }
            }
            let Some(v) = e.video.as_mut() else { continue };
            if let Some(s) = e.seek_to.take() {
                let r = if s > 0.0 { v.seek(s) } else { v.rewind() };
                if r.is_err() {
                    e.failed = true;
                    continue;
                }
                e.frame = None;
                e.pts = -1.0;
            }
            let mut guard = 0;
            while (e.frame.is_none() || e.pts + 1e-6 < local) && guard < 240 {
                guard += 1;
                match v.next_frame() {
                    Ok(Some((VideoFrame::Cpu { data }, pts))) => {
                        e.frame = Some((data, v.width, v.height));
                        e.pts = pts;
                    }
                    // Software decoding never hands out GPU frames; stop if it does.
                    Ok(Some((VideoFrame::Gpu { .. }, _))) => {
                        e.failed = true;
                        break;
                    }
                    // The end: keep showing the last frame.
                    Ok(None) | Err(_) => break,
                }
            }
        }
    }

    /// The next frame (BGRA) and its time; None after the end.
    pub fn next_frame(&mut self) -> Result<Option<(Vec<u8>, f64)>> {
        let t = self.index as f64 / self.fps;
        if t > self.duration + 0.5 / self.fps {
            return Ok(None);
        }
        self.index += 1;
        let settled = self.player.settled();
        if !self.video_playing(t)
            && let Some((lt, data)) = &self.last
            && *lt >= settled
            && t >= settled
        {
            return Ok(Some((data.clone(), t)));
        }
        self.pull_videos(t);
        let frames: Vec<Option<AnimFrame>> = self.embedded.iter().map(|e| e.as_ref().and_then(|e| e.frame.as_ref()).map(|(d, w, h)| AnimFrame { width: *w, height: *h, bgra: d })).collect();
        let mut out = Vec::with_capacity(self.canvas.data().len());
        self.player.render_bgra(t, &mut self.canvas, &mut out, &frames);
        // Keep a copy only once nothing moves any more (it is then reused for every frame).
        if t >= settled && !self.video_playing(t) {
            self.last = Some((t, out.clone()));
        }
        Ok(Some((out, t)))
    }
}
