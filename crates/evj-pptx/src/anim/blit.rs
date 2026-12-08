//! Fast paths for the player: premultiplied source-over of a sprite at an integer offset
//! with opacity and a clip rectangle, and plain row copies. These cover Appear / Fade / Fly /
//! Wipe / Float and the transitions; scaling (Zoom) goes through tiny-skia.
use resvg::tiny_skia::Pixmap;

#[inline]
fn div255(x: u32) -> u32 {
    (x + 128 + ((x + 128) >> 8)) >> 8
}

/// Source-over of `src` placed at (`x`, `y`) in `dst`, only the `clip` part of `src`
/// (x0, y0, x1, y1 in source pixels), scaled by `opacity` (0..=1).
pub fn over(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32, opacity: f32, clip: Option<(i32, i32, i32, i32)>) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (mut cx0, mut cy0, mut cx1, mut cy1) = clip.unwrap_or((0, 0, sw, sh));
    cx0 = cx0.max(0).max(-x);
    cy0 = cy0.max(0).max(-y);
    cx1 = cx1.min(sw).min(dw - x);
    cy1 = cy1.min(sh).min(dh - y);
    if cx1 <= cx0 || cy1 <= cy0 {
        return;
    }
    let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    if a == 0 {
        return;
    }
    let (dwu, swu) = (dw as usize, sw as usize);
    let s = src.data();
    let d = dst.data_mut();
    let n = (cx1 - cx0) as usize * 4;
    for sy in cy0..cy1 {
        let so = (sy as usize * swu + cx0 as usize) * 4;
        let doff = ((sy + y) as usize * dwu + (cx0 + x) as usize) * 4;
        let srow = &s[so..so + n];
        let drow = &mut d[doff..doff + n];
        if a == 255 {
            for (dp, sp) in drow.as_chunks_mut::<4>().0.iter_mut().zip(srow.as_chunks::<4>().0) {
                let sa = sp[3] as u32;
                if sa == 255 {
                    dp.copy_from_slice(sp);
                } else if sa != 0 {
                    let inv = 255 - sa;
                    for k in 0..4 {
                        dp[k] = (sp[k] as u32 + div255(dp[k] as u32 * inv)) as u8;
                    }
                }
            }
        } else {
            for (dp, sp) in drow.as_chunks_mut::<4>().0.iter_mut().zip(srow.as_chunks::<4>().0) {
                let sa = div255(sp[3] as u32 * a);
                if sa == 0 && sp[3] == 0 {
                    continue;
                }
                let inv = 255 - sa;
                for k in 0..4 {
                    dp[k] = (div255(sp[k] as u32 * a) + div255(dp[k] as u32 * inv)).min(255) as u8;
                }
            }
        }
    }
}

/// Draws an opaque BGRA video frame (`sw`×`sh`, tightly packed) into the axis-aligned
/// `rect` (x, y, w, h in `dst` pixels) with bilinear filtering and `opacity`, in one pass
/// without intermediate images. Pixels whose centre lies in `rect` are written; frames that
/// are too short or a degenerate `rect` draw nothing.
pub fn video_bgra(dst: &mut Pixmap, bgra: &[u8], sw: u32, sh: u32, rect: [f64; 4], opacity: f32) {
    let [rx, ry, rw, rh] = rect;
    if sw == 0 || sh == 0 || bgra.len() < sw as usize * sh as usize * 4 || !(rx.is_finite() && ry.is_finite() && rw.is_finite() && rh.is_finite()) || rw <= 0.0 || rh <= 0.0 {
        return;
    }
    let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    if a == 0 {
        return;
    }
    let (dw, dh) = (dst.width() as i64, dst.height() as i64);
    // Destination pixels whose centres are inside the rect, clipped to the image.
    let x0 = ((rx - 0.5).ceil() as i64).clamp(0, dw);
    let x1 = ((rx + rw - 0.5).ceil() as i64).clamp(0, dw);
    let y0 = ((ry - 0.5).ceil() as i64).clamp(0, dh);
    let y1 = ((ry + rh - 0.5).ceil() as i64).clamp(0, dh);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (kx, ky) = (sw as f64 / rw, sh as f64 / rh);
    // Same size at whole-pixel position: a plain channel swap per row.
    if a == 255 && (rw - sw as f64).abs() < 1e-6 && (rh - sh as f64).abs() < 1e-6 && rx.fract() == 0.0 && ry.fract() == 0.0 {
        let (ox, oy) = (rx as i64, ry as i64);
        let stride = sw as usize * 4;
        let dwu = dw as usize;
        let d = dst.data_mut();
        for y in y0..y1 {
            let srow = &bgra[(y - oy) as usize * stride..][..stride];
            let off = (y as usize * dwu + x0 as usize) * 4;
            let n = (x1 - x0) as usize;
            let src = &srow[(x0 - ox) as usize * 4..][..n * 4];
            for (dp, sp) in d[off..off + n * 4].as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
                *dp = [sp[2], sp[1], sp[0], 255];
            }
        }
        return;
    }
    // Source sample (index, next index, weight of next in 1/256) per destination column / row.
    let taps = |d: i64, origin: f64, k: f64, n: u32| -> (usize, usize, u32) {
        let u = ((d as f64 + 0.5 - origin) * k - 0.5).clamp(0.0, (n - 1) as f64);
        let i = u.floor() as usize;
        let w = ((u - i as f64) * 256.0).round() as u32;
        let (i, w) = if w >= 256 { ((i + 1).min(n as usize - 1), 0) } else { (i, w) };
        (i, (i + 1).min(n as usize - 1), w)
    };
    let cols: Vec<(usize, usize, u32)> = (x0..x1).map(|x| taps(x, rx, kx, sw)).collect();
    let stride = sw as usize * 4;
    let dwu = dw as usize;
    let d = dst.data_mut();
    for y in y0..y1 {
        let (sy0, sy1, wy) = taps(y, ry, ky, sh);
        let (r0, r1) = (&bgra[sy0 * stride..sy0 * stride + stride], &bgra[sy1 * stride..sy1 * stride + stride]);
        let off = (y as usize * dwu + x0 as usize) * 4;
        let row = &mut d[off..off + cols.len() * 4];
        for (px, &(sx0, sx1, wx)) in row.as_chunks_mut::<4>().0.iter_mut().zip(&cols) {
            let mut c = [0u32; 3];
            for (k, ch) in c.iter_mut().enumerate() {
                // BGRA → RGBA: output channel k reads source channel 2 - k.
                let s = 2 - k;
                let top = r0[sx0 * 4 + s] as u32 * (256 - wx) + r0[sx1 * 4 + s] as u32 * wx;
                let bot = r1[sx0 * 4 + s] as u32 * (256 - wx) + r1[sx1 * 4 + s] as u32 * wx;
                *ch = (top * (256 - wy) + bot * wy + (1 << 15)) >> 16;
            }
            if a == 255 {
                *px = [c[0] as u8, c[1] as u8, c[2] as u8, 255];
            } else {
                let ia = 255 - a;
                for k in 0..3 {
                    px[k] = div255(c[k] * a + px[k] as u32 * ia) as u8;
                }
                px[3] = div255(255 * a + px[3] as u32 * ia) as u8;
            }
        }
    }
}

/// Copies `src` (same width as `dst`) into `dst` shifted by (`dx`, `dy`), the uncovered area untouched.
pub fn copy_shifted(dst: &mut Pixmap, src: &Pixmap, dx: i32, dy: i32) {
    over_opaque(dst, src, dx, dy, None);
}

/// Like `over` for opaque sources: row copies.
pub fn over_opaque(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32, clip: Option<(i32, i32, i32, i32)>) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (mut cx0, mut cy0, mut cx1, mut cy1) = clip.unwrap_or((0, 0, sw, sh));
    cx0 = cx0.max(0).max(-x);
    cy0 = cy0.max(0).max(-y);
    cx1 = cx1.min(sw).min(dw - x);
    cy1 = cy1.min(sh).min(dh - y);
    if cx1 <= cx0 || cy1 <= cy0 {
        return;
    }
    let n = (cx1 - cx0) as usize * 4;
    let (dwu, swu) = (dw as usize, sw as usize);
    let s = src.data();
    let d = dst.data_mut();
    for sy in cy0..cy1 {
        let so = (sy as usize * swu + cx0 as usize) * 4;
        let doff = ((sy + y) as usize * dwu + (cx0 + x) as usize) * 4;
        d[doff..doff + n].copy_from_slice(&s[so..so + n]);
    }
}

/// `dst = dst·(1−a) + src·a` for same-size images (byte-wise, auto-vectorised): crossfades of
/// opaque frames.
pub fn lerp(dst: &mut Pixmap, src: &Pixmap, opacity: f32) {
    if dst.width() != src.width() || dst.height() != src.height() {
        return;
    }
    let a = (opacity.clamp(0.0, 1.0) * 256.0).round() as u16;
    let ia = 256 - a;
    for (d, s) in dst.data_mut().iter_mut().zip(src.data()) {
        *d = ((*d as u16 * ia + *s as u16 * a) >> 8) as u8;
    }
}

/// True when every pixel is fully opaque.
pub fn is_opaque(p: &Pixmap) -> bool {
    p.data().as_chunks::<4>().0.iter().all(|px| px[3] == 255)
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::{self as sk, PixmapPaint, Transform};

    fn sample(w: u32, h: u32, seed: u32) -> Pixmap {
        let mut p = Pixmap::new(w, h).unwrap();
        for (i, px) in p.pixels_mut().iter_mut().enumerate() {
            let v = (i as u32).wrapping_mul(2_654_435_761).wrapping_add(seed);
            let a = (v >> 24) as u8;
            let c = |s: u32| ((((v >> s) & 0xFF) * a as u32) / 255) as u8;
            *px = sk::PremultipliedColorU8::from_rgba(c(0), c(8), c(16), a).unwrap();
        }
        p
    }

    #[test]
    fn matches_tiny_skia_within_rounding() {
        for opacity in [1.0f32, 0.5, 0.2] {
            let src = sample(37, 23, 1);
            let mut a = sample(64, 48, 7);
            let mut b = a.clone();
            over(&mut a, &src, 5, -3, opacity, None);
            b.draw_pixmap(5, -3, src.as_ref(), &PixmapPaint { opacity, blend_mode: sk::BlendMode::SourceOver, quality: sk::FilterQuality::Nearest }, Transform::identity(), None);
            let diff = a.data().iter().zip(b.data()).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap();
            assert!(diff <= 2, "opacity {opacity}: max diff {diff}");
        }
    }

    /// The old path: BGRA → RGBA pixmap, tiny-skia bilinear draw into `rect`.
    fn video_reference(dst: &mut Pixmap, bgra: &[u8], w: u32, h: u32, rect: [f64; 4], opacity: f32) {
        let mut pm = Pixmap::new(w, h).unwrap();
        for (d, s) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(bgra.as_chunks::<4>().0) {
            *d = [s[2], s[1], s[0], 255];
        }
        let ts = Transform::from_translate(rect[0] as f32, rect[1] as f32).pre_scale((rect[2] / w as f64) as f32, (rect[3] / h as f64) as f32);
        dst.draw_pixmap(0, 0, pm.as_ref(), &PixmapPaint { opacity, blend_mode: sk::BlendMode::SourceOver, quality: sk::FilterQuality::Bilinear }, ts, None);
    }

    fn video_frame(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                // Smooth gradients (bilinear filters agree on them) plus a coarse checker.
                let c = if (x / 16 + y / 16) % 2 == 0 { 40 } else { 0 };
                v.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, (128 + c) as u8, 255]);
            }
        }
        v
    }

    #[test]
    fn video_bgra_matches_the_tiny_skia_path() {
        let (w, h) = (192u32, 108u32);
        let frame = video_frame(w, h);
        // Same size at an integer offset, half size, enlarged, partly off-screen, faded.
        for (rect, opacity) in [([10.0, 6.0, 192.0, 108.0], 1.0f32), ([20.0, 12.0, 96.0, 54.0], 1.0), ([0.0, 0.0, 300.0, 169.0], 1.0), ([-40.0, 100.0, 192.0, 108.0], 1.0), ([10.0, 6.0, 150.0, 90.0], 0.5)] {
            let mut a = sample(256, 160, 3);
            for px in a.pixels_mut() {
                *px = sk::PremultipliedColorU8::from_rgba(px.red(), px.green(), px.blue(), 255).unwrap_or(*px);
            }
            let mut b = a.clone();
            video_bgra(&mut a, &frame, w, h, rect, opacity);
            video_reference(&mut b, &frame, w, h, rect, opacity);
            let inside = |x: u32, y: u32| (x as f64) >= rect[0] + 1.0 && (x as f64) < rect[0] + rect[2] - 1.0 && (y as f64) >= rect[1] + 1.0 && (y as f64) < rect[1] + rect[3] - 1.0;
            let mut worst = 0;
            for y in 0..a.height() {
                for x in 0..a.width() {
                    let (p, q) = (a.pixel(x, y).unwrap(), b.pixel(x, y).unwrap());
                    let d = [(p.red(), q.red()), (p.green(), q.green()), (p.blue(), q.blue())].iter().map(|(u, v)| (*u as i32 - *v as i32).abs()).max().unwrap();
                    if inside(x, y) {
                        worst = worst.max(d);
                    } else if !(x as f64 >= rect[0] - 1.0 && (x as f64) < rect[0] + rect[2] + 1.0 && y as f64 >= rect[1] - 1.0 && (y as f64) < rect[1] + rect[3] + 1.0) {
                        assert_eq!(d, 0, "outside {rect:?} untouched at {x},{y}");
                    }
                }
            }
            assert!(worst <= 6, "{rect:?} × {opacity}: worst channel difference {worst}");
        }
    }

    #[test]
    fn video_bgra_ignores_short_or_empty_frames() {
        let mut dst = Pixmap::new(8, 8).unwrap();
        video_bgra(&mut dst, &[0u8; 10], 4, 4, [0.0, 0.0, 8.0, 8.0], 1.0);
        video_bgra(&mut dst, &[], 0, 0, [0.0, 0.0, 8.0, 8.0], 1.0);
        video_bgra(&mut dst, &video_frame(4, 4), 4, 4, [f64::NAN, 0.0, 8.0, 8.0], 1.0);
        assert!(dst.data().iter().all(|b| *b == 0));
    }

    /// `cargo test --release -p evj-pptx video_bgra_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn video_bgra_speed() {
        let (w, h) = (1920u32, 1080u32);
        let frame = video_frame(w, h);
        let mut dst = Pixmap::new(1920, 1080).unwrap();
        for (name, rect) in [("full", [0.0, 0.0, 1920.0, 1080.0]), ("half", [480.0, 270.0, 960.0, 540.0]), ("922x691", [100.0, 100.0, 922.0, 691.0])] {
            let t = std::time::Instant::now();
            for _ in 0..20 {
                video_bgra(&mut dst, &frame, w, h, rect, 1.0);
            }
            let fast = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
            let t = std::time::Instant::now();
            for _ in 0..5 {
                video_reference(&mut dst, &frame, w, h, rect, 1.0);
            }
            let old = t.elapsed().as_secs_f64() * 1000.0 / 5.0;
            println!("{name}: video_bgra {fast:.1} ms, old path {old:.1} ms");
        }
    }

    #[test]
    fn clip_and_bounds() {
        let mut src = Pixmap::new(10, 10).unwrap();
        src.fill(sk::Color::from_rgba8(255, 0, 0, 255));
        let mut dst = Pixmap::new(20, 20).unwrap();
        over(&mut dst, &src, 15, 15, 1.0, Some((0, 0, 3, 10)));
        assert_eq!(dst.pixel(15, 15).unwrap().red(), 255);
        assert_eq!(dst.pixel(18, 15).unwrap().red(), 0, "clipped");
        over(&mut dst, &src, -100, -100, 1.0, None);
        over(&mut dst, &src, 100, 100, 1.0, None);
        copy_shifted(&mut dst, &src, -5, 3);
        assert_eq!(dst.pixel(4, 3).unwrap().red(), 255);
    }
}
