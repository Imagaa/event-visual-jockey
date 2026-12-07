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
