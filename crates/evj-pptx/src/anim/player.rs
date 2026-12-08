//! Plays an animation package: `render(t)` is a pure function of time (instant seek, safe
//! backwards), compositing the sprites with their opacity / offset / scale / wipe state, the
//! slide transition, and video frames supplied by the caller.
use super::blit;
use super::package::{self, Beh, LayerSpec, Manifest, Track};
use super::timing::{Attr, Dir, TransKind};
use anyhow::Result;
use resvg::tiny_skia::{self as sk, Pixmap, PixmapPaint, Transform};
use std::path::Path;

/// A decoded video frame: tightly packed, top-down BGRA.
pub struct VideoFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub bgra: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerState {
    pub visible: bool,
    pub opacity: f32,
    pub dx: f64,
    pub dy: f64,
    pub sx: f64,
    pub sy: f64,
    /// Wipe: direction and visible fraction.
    pub clip: Option<(Dir, f64)>,
}

impl Default for LayerState {
    fn default() -> Self {
        LayerState { visible: true, opacity: 1.0, dx: 0.0, dy: 0.0, sx: 1.0, sy: 1.0, clip: None }
    }
}

fn interp(keys: &[(f64, f64)], p: f64) -> f64 {
    match keys {
        [] => 0.0,
        [k] => k.1,
        _ => {
            if p <= keys[0].0 {
                return keys[0].1;
            }
            for w in keys.windows(2) {
                let (a, b) = (w[0], w[1]);
                if p <= b.0 {
                    let span = (b.0 - a.0).max(1e-9);
                    return a.1 + (b.1 - a.1) * ((p - a.0) / span);
                }
            }
            keys[keys.len() - 1].1
        }
    }
}

/// State of one track at `t`; `anchor` in pixels, `size` = slide size in pixels.
///
/// Each kind of change (fade, opacity, position x / y, scale, wipe) comes from the latest
/// behaviour that has started: a later entrance replaces an earlier, held exit, so objects can
/// leave and come back. Behaviours starting at the same moment (one effect) combine.
pub fn track_state(tr: &Track, t: f64, anchor: [f64; 4], size: (f64, f64)) -> LayerState {
    let mut st = LayerState { visible: tr.initially_visible, ..Default::default() };
    let (w, h) = size;
    let base = [(anchor[0] + anchor[2] / 2.0) / w, (anchor[1] + anchor[3] / 2.0) / h, anchor[2] / w, anchor[3] / h];
    /// Start time of the behaviour that last set a value, and the value.
    struct Slot<T> {
        t0: f64,
        v: T,
    }
    fn put<T>(slot: &mut Option<Slot<T>>, t0: f64, v: T, combine: impl FnOnce(T, T) -> T) {
        *slot = Some(match slot.take() {
            Some(old) if (old.t0 - t0).abs() < 1e-6 => Slot { t0, v: combine(old.v, v) },
            Some(old) if old.t0 > t0 => old,
            _ => Slot { t0, v },
        });
    }
    let (mut fade, mut alpha, mut dx, mut dy, mut sx, mut sy, mut clip) = (None, None, None, None, None, None, None);
    // The newest effect that has begun: behaviours that had already finished before it are
    // history (an exit's held "gone" state must not outlive a later entrance of another kind).
    let newest = tr
        .behaviors
        .iter()
        .filter_map(|b| match b {
            Beh::Set { at, .. } => Some(*at),
            Beh::Fade { timing, .. } | Beh::Wipe { timing, .. } | Beh::Anim { timing, .. } | Beh::Scale { timing, .. } => Some(timing.t0),
        })
        .filter(|start| *start <= t)
        .fold(f64::NEG_INFINITY, f64::max);
    let history = |timing: &super::timing::Timing| timing.end() < newest - 1e-6;
    for b in &tr.behaviors {
        if let Beh::Fade { timing, .. } | Beh::Wipe { timing, .. } | Beh::Anim { timing, .. } | Beh::Scale { timing, .. } = b
            && history(timing)
        {
            continue;
        }
        match b {
            Beh::Set { at, visible } => {
                if t >= *at {
                    st.visible = *visible;
                }
            }
            Beh::Fade { timing, entering } => {
                if let Some(p) = timing.progress(t) {
                    put(&mut fade, timing.t0, if *entering { p as f32 } else { 1.0 - p as f32 }, |a, b| a * b);
                }
            }
            Beh::Wipe { timing, dir, entering } => {
                if let Some(p) = timing.progress(t) {
                    put(&mut clip, timing.t0, (*dir, if *entering { p } else { 1.0 - p }), |_, b| b);
                }
            }
            Beh::Anim { timing, attr, keys } => {
                if let Some(p) = timing.progress(t) {
                    let v = interp(keys, p);
                    match attr {
                        Attr::X => put(&mut dx, timing.t0, (v - base[0]) * w, |a, b| a + b),
                        Attr::Y => put(&mut dy, timing.t0, (v - base[1]) * h, |a, b| a + b),
                        Attr::W => put(&mut sx, timing.t0, if base[2] > 1e-9 { v / base[2] } else { 1.0 }, |a, b| a * b),
                        Attr::H => put(&mut sy, timing.t0, if base[3] > 1e-9 { v / base[3] } else { 1.0 }, |a, b| a * b),
                        Attr::Opacity => put(&mut alpha, timing.t0, v.clamp(0.0, 1.0) as f32, |a, b| a * b),
                    }
                }
            }
            Beh::Scale { timing, from, to } => {
                if let Some(p) = timing.progress(t) {
                    put(&mut sx, timing.t0, from.0 + (to.0 - from.0) * p, |a, b| a * b);
                    put(&mut sy, timing.t0, from.1 + (to.1 - from.1) * p, |a, b| a * b);
                }
            }
        }
    }
    st.opacity = fade.map_or(1.0, |s| s.v) * alpha.map_or(1.0, |s| s.v);
    st.dx = dx.map_or(0.0, |s| s.v);
    st.dy = dy.map_or(0.0, |s| s.v);
    st.sx = sx.map_or(1.0, |s| s.v);
    st.sy = sy.map_or(1.0, |s| s.v);
    st.clip = clip.map(|s| s.v);
    st
}

pub fn layer_state(l: &LayerSpec, t: f64, size: (f64, f64)) -> LayerState {
    let mut s = LayerState::default();
    for tr in &l.tracks {
        let x = track_state(tr, t, l.anchor, size);
        s.visible &= x.visible;
        s.opacity *= x.opacity;
        s.dx += x.dx;
        s.dy += x.dy;
        s.sx *= x.sx;
        s.sy *= x.sy;
        if s.clip.is_none() {
            s.clip = x.clip;
        }
    }
    s
}

pub struct Player {
    pub manifest: Manifest,
    sprites: Vec<Pixmap>,
    from: Option<Pixmap>,
    scratch: Option<Pixmap>,
    video_buf: Vec<Option<Pixmap>>,
    /// After this time only videos change.
    settled: f64,
    /// Composite of the leading static layers, and the first layer not in it.
    base: Option<Pixmap>,
    first_dynamic: usize,
}

fn smooth(p: f64) -> f64 {
    let p = p.clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

impl Player {
    pub fn open(path: &Path) -> Result<Player> {
        let (m, mut images) = package::read(path)?;
        let sprites = m.layers.iter().map(|l| images.remove(&l.image).or_else(|| Pixmap::new(1, 1)).ok_or_else(|| anyhow::anyhow!("sprite"))).collect::<Result<Vec<_>>>()?;
        let from = m.transition.as_ref().and_then(|t| t.from.as_ref()).and_then(|f| images.remove(f));
        Ok(Player::new(m, sprites, from))
    }

    pub fn new(manifest: Manifest, sprites: Vec<Pixmap>, from: Option<Pixmap>) -> Player {
        let mut settled = manifest.transition.as_ref().map_or(0.0, |t| t.dur);
        for l in &manifest.layers {
            for tr in &l.tracks {
                for b in &tr.behaviors {
                    let end = match b {
                        Beh::Set { at, .. } => *at,
                        Beh::Fade { timing, .. } | Beh::Wipe { timing, .. } | Beh::Anim { timing, .. } | Beh::Scale { timing, .. } => timing.end(),
                    };
                    settled = settled.max(end);
                }
            }
        }
        let n = manifest.layers.len();
        Player { manifest, sprites, from, scratch: None, video_buf: (0..n).map(|_| None).collect(), settled, base: None, first_dynamic: 0 }
    }

    pub fn width(&self) -> u32 {
        self.manifest.width
    }

    pub fn height(&self) -> u32 {
        self.manifest.height
    }

    /// Frames at times after this differ only where videos play.
    pub fn settled(&self) -> f64 {
        self.settled
    }

    pub fn has_video(&self) -> bool {
        self.manifest.layers.iter().any(|l| l.video.is_some())
    }

    /// Leading layers that never change, composited once.
    fn ensure_base(&mut self) {
        if self.base.is_some() || self.sprites.is_empty() {
            return;
        }
        let (w, h) = (self.manifest.width, self.manifest.height);
        let Some(mut base) = Pixmap::new(w, h) else { return };
        base.fill(sk::Color::BLACK);
        let mut n = 0;
        for (l, sp) in self.manifest.layers.iter().zip(&self.sprites) {
            if !l.tracks.is_empty() || l.video.is_some() {
                break;
            }
            blit::over(&mut base, sp, l.x, l.y, 1.0, None);
            n += 1;
        }
        self.first_dynamic = n;
        self.base = Some(base);
    }

    fn draw_layers(&mut self, t: f64, out: &mut Pixmap, videos: &[Option<VideoFrame>]) {
        self.ensure_base();
        let size = (self.manifest.width as f64, self.manifest.height as f64);
        match &self.base {
            Some(b) if b.width() == out.width() && b.height() == out.height() => out.data_mut().copy_from_slice(b.data()),
            _ => out.fill(sk::Color::BLACK),
        }
        for i in self.first_dynamic..self.manifest.layers.len() {
            let l = &self.manifest.layers[i];
            let st = layer_state(l, t, size);
            if !st.visible || st.opacity <= 0.002 {
                continue;
            }
            let Some(sprite) = self.sprites.get(i) else { continue };
            let cx = l.anchor[0] + l.anchor[2] / 2.0;
            let cy = l.anchor[1] + l.anchor[3] / 2.0;
            let scaled = (st.sx - 1.0).abs() > 1e-6 || (st.sy - 1.0).abs() > 1e-6;
            // Visible part in sprite pixels (wipes cut the object box).
            let (sw, sh) = (sprite.width() as f64, sprite.height() as f64);
            let (mut x0, mut y0, mut x1, mut y1) = (0.0f64, 0.0f64, sw, sh);
            if let Some((dir, f)) = st.clip {
                let f = f.clamp(0.0, 1.0);
                if f <= 0.0 {
                    continue;
                }
                if f < 1.0 {
                    let (ax, ay, aw, ah) = (l.anchor[0] - l.x as f64, l.anchor[1] - l.y as f64, l.anchor[2], l.anchor[3]);
                    match dir {
                        // wipe(up): revealed from the bottom edge upwards.
                        Dir::Up => y0 = ay + ah * (1.0 - f),
                        Dir::Down => y1 = ay + ah * f,
                        Dir::Left => x0 = ax + aw * (1.0 - f),
                        Dir::Right => x1 = ax + aw * f,
                    }
                }
            }
            if !scaled {
                let (dx, dy) = (st.dx.round() as i32, st.dy.round() as i32);
                let clip = (x0.floor() as i32, y0.floor() as i32, x1.ceil() as i32, y1.ceil() as i32);
                blit::over(out, sprite, l.x + dx, l.y + dy, st.opacity, Some(clip));
            } else {
                let place = Transform::from_translate((cx + st.dx) as f32, (cy + st.dy) as f32).pre_scale(st.sx as f32, st.sy as f32).pre_translate(-cx as f32, -cy as f32);
                let Some(rect) = sk::Rect::from_ltrb(x0 as f32, y0 as f32, x1 as f32, y1 as f32) else { continue };
                let shader = sk::Pattern::new(sprite.as_ref(), sk::SpreadMode::Pad, sk::FilterQuality::Bilinear, st.opacity, Transform::identity());
                let paint = sk::Paint { shader, anti_alias: true, ..Default::default() };
                out.fill_rect(rect, &paint, place.pre_translate(l.x as f32, l.y as f32), None);
            }
            if let (Some(v), Some(Some(frame))) = (&l.video, videos.get(i))
                && t >= v.start && frame.width > 0 && frame.height > 0 && frame.bgra.len() >= (frame.width * frame.height * 4) as usize {
                    let wiped = st.clip.is_some_and(|(_, f)| f < 1.0);
                    if !scaled && !wiped {
                        // The common case: one pass from the decoder's BGRA, no intermediate images.
                        let [rx, ry, rw, rh] = v.rect;
                        blit::video_bgra(out, frame.bgra, frame.width, frame.height, [rx + st.dx, ry + st.dy, rw, rh], st.opacity);
                        continue;
                    }
                    let buf = &mut self.video_buf[i];
                    if buf.as_ref().is_none_or(|b| b.width() != frame.width || b.height() != frame.height) {
                        *buf = Pixmap::new(frame.width, frame.height);
                    }
                    if let Some(pm) = buf.as_mut() {
                        for (d, s) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(frame.bgra.as_chunks::<4>().0) {
                            d[0] = s[2];
                            d[1] = s[1];
                            d[2] = s[0];
                            d[3] = 255;
                        }
                        let [rx, ry, rw, rh] = v.rect;
                        let place = Transform::from_translate((cx + st.dx) as f32, (cy + st.dy) as f32).pre_scale(st.sx as f32, st.sy as f32).pre_translate(-cx as f32, -cy as f32);
                        let ts = place.pre_translate(rx as f32, ry as f32).pre_scale((rw / frame.width as f64) as f32, (rh / frame.height as f64) as f32);
                        let paint = PixmapPaint { opacity: st.opacity, blend_mode: sk::BlendMode::SourceOver, quality: sk::FilterQuality::Bilinear };
                        out.draw_pixmap(0, 0, pm.as_ref(), &paint, ts, None);
                    }
                }
        }
    }

    /// The frame at `t` seconds into the slide (premultiplied RGBA, package size).
    pub fn render(&mut self, t: f64, out: &mut Pixmap, videos: &[Option<VideoFrame>]) {
        let t = t.max(0.0);
        let tr = self.manifest.transition.clone().filter(|tr| tr.dur > 0.0 && t < tr.dur);
        let Some(tr) = tr else {
            self.draw_layers(t, out, videos);
            return;
        };
        let (w, h) = (self.manifest.width, self.manifest.height);
        let mut content = match self.scratch.take() {
            Some(p) if p.width() == w && p.height() == h => p,
            _ => match Pixmap::new(w, h) {
                Some(p) => p,
                None => return,
            },
        };
        self.draw_layers(t, &mut content, videos);
        let p = t / tr.dur;
        let from = self.from.as_ref().filter(|f| f.width() == w && f.height() == h);
        let base = |out: &mut Pixmap| match from {
            Some(f) => out.data_mut().copy_from_slice(f.data()),
            None => out.fill(sk::Color::BLACK),
        };
        match tr.kind {
            // Slide frames are opaque: crossfades are plain lerps.
            TransKind::Fade => {
                base(out);
                blit::lerp(out, &content, p as f32);
            }
            TransKind::FadeThroughBlack => {
                out.fill(sk::Color::BLACK);
                if p < 0.5 {
                    if let Some(f) = from {
                        blit::lerp(out, f, (1.0 - 2.0 * p) as f32);
                    }
                } else {
                    blit::lerp(out, &content, (2.0 * p - 1.0) as f32);
                }
            }
            TransKind::Push => {
                let e = smooth(p);
                let (fw, fh) = (w as f64, h as f64);
                // `dir` = where the slides move.
                let (vx, vy) = match tr.dir {
                    Dir::Left => (-fw, 0.0),
                    Dir::Right => (fw, 0.0),
                    Dir::Up => (0.0, -fh),
                    Dir::Down => (0.0, fh),
                };
                out.fill(sk::Color::BLACK);
                if let Some(f) = from {
                    blit::over_opaque(out, f, (vx * e).round() as i32, (vy * e).round() as i32, None);
                }
                blit::over(out, &content, (-vx * (1.0 - e)).round() as i32, (-vy * (1.0 - e)).round() as i32, 1.0, None);
            }
            TransKind::Wipe => {
                base(out);
                let (iw, ih) = (w as i32, h as i32);
                let e = smooth(p);
                let (ew, eh) = ((w as f64 * e).round() as i32, (h as f64 * e).round() as i32);
                let clip = match tr.dir {
                    Dir::Right => (0, 0, ew, ih),
                    Dir::Left => (iw - ew, 0, iw, ih),
                    Dir::Down => (0, 0, iw, eh),
                    Dir::Up => (0, ih - eh, iw, ih),
                };
                blit::over(out, &content, 0, 0, 1.0, Some(clip));
            }
            TransKind::Cut => out.data_mut().copy_from_slice(content.data()),
        }
        self.scratch = Some(content);
    }

    /// The frame as tightly packed BGRA (what EVJ's decoders hand to the GPU).
    pub fn render_bgra(&mut self, t: f64, frame: &mut Pixmap, out: &mut Vec<u8>, videos: &[Option<VideoFrame>]) {
        self.render(t, frame, videos);
        out.clear();
        out.reserve(frame.data().len());
        for px in frame.data().as_chunks::<4>().0 {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::timing::Timing;
    use super::*;

    fn timing(t0: f64, dur: f64) -> Timing {
        Timing { t0, dur, repeat: 1.0, auto_rev: false, accel: 0.0, decel: 0.0, hold: true }
    }

    #[test]
    fn entrance_fade_and_fly() {
        let tr = Track {
            initially_visible: false,
            behaviors: vec![
                Beh::Set { at: 1.0, visible: true },
                Beh::Fade { timing: timing(1.0, 0.5), entering: true },
                Beh::Anim { timing: timing(1.0, 0.5), attr: Attr::X, keys: vec![(0.0, -0.1), (1.0, 0.5)] },
            ],
        };
        let anchor = [80.0, 40.0, 40.0, 20.0]; // centre x = 100 of 200 → 0.5
        let s = track_state(&tr, 0.5, anchor, (200.0, 100.0));
        assert!(!s.visible);
        let s = track_state(&tr, 1.25, anchor, (200.0, 100.0));
        assert!(s.visible && (s.opacity - 0.5).abs() < 1e-6);
        assert!((s.dx - (0.2 - 0.5) * 200.0).abs() < 1e-9, "halfway from -0.1 to 0.5 → 0.2 → dx {}", s.dx);
        let s = track_state(&tr, 9.0, anchor, (200.0, 100.0));
        assert_eq!((s.visible, s.opacity, s.dx), (true, 1.0, 0.0));
    }

    #[test]
    fn exit_and_wipe() {
        let tr = Track { initially_visible: true, behaviors: vec![Beh::Fade { timing: timing(2.0, 1.0), entering: false }, Beh::Set { at: 2.999, visible: false }] };
        assert_eq!(track_state(&tr, 1.0, [0.0; 4], (1.0, 1.0)).opacity, 1.0);
        assert!((track_state(&tr, 2.5, [0.0; 4], (1.0, 1.0)).opacity - 0.5).abs() < 1e-6);
        assert!(!track_state(&tr, 3.5, [0.0; 4], (1.0, 1.0)).visible);
        let w = Track { initially_visible: false, behaviors: vec![Beh::Set { at: 0.0, visible: true }, Beh::Wipe { timing: timing(0.0, 1.0), dir: Dir::Up, entering: true }] };
        assert_eq!(track_state(&w, 0.25, [0.0; 4], (1.0, 1.0)).clip, Some((Dir::Up, 0.25)));
    }

    #[test]
    fn an_object_that_leaves_can_come_back() {
        // Fade out at 2–3 s, fade in again at 5–6 s (PowerPoint: exit, later entrance).
        let tr = Track {
            initially_visible: true,
            behaviors: vec![
                Beh::Fade { timing: timing(2.0, 1.0), entering: false },
                Beh::Set { at: 2.999, visible: false },
                Beh::Set { at: 5.0, visible: true },
                Beh::Fade { timing: timing(5.0, 1.0), entering: true },
            ],
        };
        let s = track_state(&tr, 4.0, [0.0; 4], (1.0, 1.0));
        assert!(!s.visible || s.opacity == 0.0, "gone between the two");
        let s = track_state(&tr, 5.5, [0.0; 4], (1.0, 1.0));
        assert!(s.visible && (s.opacity - 0.5).abs() < 1e-6, "fading back in: {}", s.opacity);
        let s = track_state(&tr, 7.0, [0.0; 4], (1.0, 1.0));
        assert!(s.visible && s.opacity == 1.0, "back: {}", s.opacity);
        // Fly out to the right, later fly in from the left: ends where it started.
        let fly = Track {
            initially_visible: true,
            behaviors: vec![
                Beh::Anim { timing: timing(1.0, 1.0), attr: Attr::X, keys: vec![(0.0, 0.5), (1.0, 1.5)] },
                Beh::Set { at: 2.0, visible: false },
                Beh::Set { at: 3.0, visible: true },
                Beh::Anim { timing: timing(3.0, 1.0), attr: Attr::X, keys: vec![(0.0, -0.5), (1.0, 0.5)] },
            ],
        };
        let anchor = [80.0, 40.0, 40.0, 20.0];
        assert!((track_state(&fly, 3.5, anchor, (200.0, 100.0)).dx - (-0.5 * 200.0)).abs() < 1e-9);
        assert_eq!(track_state(&fly, 9.0, anchor, (200.0, 100.0)).dx, 0.0);
        // Effects starting together still combine (Zoom = scale + fade).
        let zoom = Track {
            initially_visible: false,
            behaviors: vec![
                Beh::Set { at: 0.0, visible: true },
                Beh::Fade { timing: timing(0.0, 1.0), entering: true },
                Beh::Anim { timing: timing(0.0, 1.0), attr: Attr::Opacity, keys: vec![(0.0, 1.0), (1.0, 1.0)] },
                Beh::Scale { timing: timing(0.0, 1.0), from: (0.0, 0.0), to: (1.0, 1.0) },
            ],
        };
        let s = track_state(&zoom, 0.5, anchor, (200.0, 100.0));
        assert!((s.opacity - 0.5).abs() < 1e-6 && (s.sx - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_different_entrance_after_an_exit_shows_the_object_again() {
        let anchor = [80.0, 40.0, 40.0, 20.0];
        // Fade out at 2–3 s, then Appear at 5 s.
        let tr = Track {
            initially_visible: true,
            behaviors: vec![Beh::Fade { timing: timing(2.0, 1.0), entering: false }, Beh::Set { at: 2.999, visible: false }, Beh::Set { at: 5.0, visible: true }],
        };
        let s = track_state(&tr, 6.0, anchor, (200.0, 100.0));
        assert!(s.visible && s.opacity == 1.0, "Appear after Fade Out: {}", s.opacity);
        // Fly out to the right, then Fade in at 5–6 s: back in place, fading.
        let tr = Track {
            initially_visible: true,
            behaviors: vec![
                Beh::Anim { timing: timing(1.0, 1.0), attr: Attr::X, keys: vec![(0.0, 0.5), (1.0, 1.6)] },
                Beh::Set { at: 2.0, visible: false },
                Beh::Set { at: 5.0, visible: true },
                Beh::Fade { timing: timing(5.0, 1.0), entering: true },
            ],
        };
        let s = track_state(&tr, 5.5, anchor, (200.0, 100.0));
        assert!(s.visible && (s.opacity - 0.5).abs() < 1e-6 && s.dx == 0.0, "Fade In after Fly Out: {} {}", s.opacity, s.dx);
        // An entrance still in progress is not cut by a later one on the same object.
        let tr = Track {
            initially_visible: false,
            behaviors: vec![
                Beh::Set { at: 0.0, visible: true },
                Beh::Anim { timing: timing(0.0, 2.0), attr: Attr::X, keys: vec![(0.0, -0.5), (1.0, 0.5)] },
                Beh::Fade { timing: timing(1.0, 0.5), entering: true },
            ],
        };
        let s = track_state(&tr, 1.25, anchor, (200.0, 100.0));
        assert!(s.dx < 0.0 && (s.opacity - 0.5).abs() < 1e-6, "{} {}", s.dx, s.opacity);
    }

    fn solid(w: u32, h: u32, c: sk::Color) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        p.fill(c);
        p
    }

    fn manifest(layers: Vec<LayerSpec>, transition: Option<package::TransitionSpec>) -> Manifest {
        Manifest { format: package::FORMAT, width: 100, height: 50, fps: 30.0, duration: 2.0, steps: vec![0.0], transition, layers }
    }

    #[test]
    fn composites_layers_and_seeks_both_ways() {
        let base = LayerSpec { image: "a".into(), x: 0, y: 0, anchor: [0.0, 0.0, 100.0, 50.0], tracks: vec![], video: None };
        let obj = LayerSpec {
            image: "b".into(),
            x: 10,
            y: 10,
            anchor: [10.0, 10.0, 20.0, 20.0],
            tracks: vec![Track { initially_visible: false, behaviors: vec![Beh::Set { at: 1.0, visible: true }] }],
            video: None,
        };
        let mut p = Player::new(manifest(vec![base, obj], None), vec![solid(100, 50, sk::Color::WHITE), solid(20, 20, sk::Color::from_rgba8(255, 0, 0, 255))], None);
        let mut out = Pixmap::new(100, 50).unwrap();
        p.render(1.5, &mut out, &[]);
        assert_eq!(out.pixel(15, 15).unwrap().red(), 255);
        assert_eq!(out.pixel(15, 15).unwrap().green(), 0);
        p.render(0.5, &mut out, &[]);
        assert_eq!(out.pixel(15, 15).unwrap().green(), 255, "seeking back hides it again");
        assert_eq!(p.settled(), 1.0);
    }

    #[test]
    fn push_transition_moves_both_slides() {
        let base = LayerSpec { image: "a".into(), x: 0, y: 0, anchor: [0.0, 0.0, 100.0, 50.0], tracks: vec![], video: None };
        let tr = package::TransitionSpec { kind: TransKind::Push, dir: Dir::Left, dur: 1.0, from: Some("f".into()) };
        let mut p = Player::new(manifest(vec![base], Some(tr)), vec![solid(100, 50, sk::Color::WHITE)], Some(solid(100, 50, sk::Color::from_rgba8(0, 0, 255, 255))));
        let mut out = Pixmap::new(100, 50).unwrap();
        p.render(0.5, &mut out, &[]);
        // Halfway: old slide (blue) on the left half, new (white) on the right half.
        assert_eq!(out.pixel(10, 25).unwrap().blue(), 255);
        assert_eq!(out.pixel(10, 25).unwrap().red(), 0);
        assert_eq!(out.pixel(90, 25).unwrap().red(), 255);
        p.render(2.0, &mut out, &[]);
        assert_eq!(out.pixel(10, 25).unwrap().red(), 255, "done: new slide only");
    }
}
