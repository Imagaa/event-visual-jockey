mod common;
use evj_gpu::{Compositor, FixedBlend, Gpu, Shade, Texture, fit_rect};

fn solid(gpu: &Gpu, w: u32, h: u32, rgba: [u8; 4]) -> Texture {
    let t = Texture::new_rgba(gpu, w, h).unwrap();
    t.upload(gpu, &rgba.repeat((w * h) as usize), w * 4).unwrap();
    t
}

const FULL: [f32; 4] = [0.0, 0.0, 4.0, 4.0];

fn encoder(g: &Gpu) -> wgpu::CommandEncoder {
    g.device.create_command_encoder(&Default::default())
}

fn cpu_blend(mode: u32, b: [f64; 3], s: [f64; 3], opacity: f64) -> [f64; 3] {
    let f = |b: f64, s: f64| match mode {
        0 | 9 => s,
        1 => (b + s).min(1.0),
        2 => 1.0 - (1.0 - b) * (1.0 - s),
        3 => b * s,
        4 => if b < 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) },
        5 => (b - s).abs(),
        6 => b.max(s),
        7 => b.min(s),
        8 => (b - s).max(0.0),
        _ => unreachable!(),
    };
    let mut a = opacity;
    if mode == 9 {
        a *= 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
    }
    [0, 1, 2].map(|i| b[i] + (f(b[i], s[i]) - b[i]) * a)
}

#[test]
fn all_blend_modes_match_cpu_reference() {
    let gpu = common::gpu();
    let mut comp = Compositor::new(&gpu, 4, 4).unwrap();
    let (b8, s8) = ([51u8, 102, 153, 255], [178u8, 128, 77, 255]);
    let base = solid(&gpu, 4, 4, b8);
    let layer = solid(&gpu, 4, 4, s8);
    let (b, s) = ([0.2, 0.4, 0.6], [178.0 / 255.0, 128.0 / 255.0, 77.0 / 255.0]);
    for mode in 0..10u32 {
        for opacity in [1.0f32, 0.5] {
            let mut enc = encoder(&gpu);
            comp.begin(&mut enc);
            comp.layer(&gpu, &mut enc, &base, Shade::Rgba, FULL, 0, 1.0);
            comp.layer(&gpu, &mut enc, &layer, Shade::Rgba, FULL, mode, opacity);
            gpu.queue.submit([enc.finish()]);
            let px = comp.output().readback(&gpu).unwrap();
            let want = cpu_blend(mode, b, s, opacity as f64).map(|v| (v * 255.0).round() as i32);
            for p in px.chunks(4) {
                for c in 0..3 {
                    assert!((p[c] as i32 - want[c]).abs() <= 2, "mode {mode} opacity {opacity}: {p:?} vs {want:?}");
                }
                assert_eq!(p[3], 255, "composition stays opaque");
            }
        }
    }
}

#[test]
fn fixed_blends_match_the_shader_blend() {
    let gpu = common::gpu();
    let mut comp = Compositor::new(&gpu, 4, 4).unwrap();
    let base = solid(&gpu, 4, 4, [51, 102, 153, 255]);
    for s8 in [[178u8, 128, 77, 255], [178, 128, 77, 128]] {
        let layer = solid(&gpu, 4, 4, s8);
        for mode in [0u32, 2, 3] {
            for opacity in [1.0f32, 0.5] {
                let mut enc = encoder(&gpu);
                comp.begin(&mut enc);
                comp.layer(&gpu, &mut enc, &base, Shade::Rgba, FULL, 0, 1.0);
                comp.layer(&gpu, &mut enc, &layer, Shade::Rgba, FULL, mode, opacity);
                gpu.queue.submit([enc.finish()]);
                let want = comp.output().readback(&gpu).unwrap();
                let mut enc = encoder(&gpu);
                comp.begin(&mut enc);
                comp.layer(&gpu, &mut enc, &base, Shade::Rgba, FULL, 0, 1.0);
                assert!(comp.blit_fixed(&gpu, &mut enc, &layer, Shade::Rgba, FULL, mode, opacity), "mode {mode} is fixed-function");
                gpu.queue.submit([enc.finish()]);
                let got = comp.output().readback(&gpu).unwrap();
                for (g, w) in got.iter().zip(&want) {
                    assert!((*g as i32 - *w as i32).abs() <= 2, "mode {mode} opacity {opacity} alpha {}: {:?} vs {:?}", s8[3], &got[..4], &want[..4]);
                }
            }
        }
    }
    let mut enc = encoder(&gpu);
    assert!(!comp.blit_fixed(&gpu, &mut enc, &base, Shade::Rgba, FULL, 4, 1.0), "overlay needs the shader blend");
    assert_eq!(Compositor::fixed(0), Some(FixedBlend::Alpha));
    assert_eq!(Compositor::fixed(2), Some(FixedBlend::Screen));
    assert_eq!(Compositor::fixed(3), Some(FixedBlend::Multiply));
    assert!((4..10).chain([1]).all(|m| Compositor::fixed(m).is_none()));
}

#[test]
fn fixed_blit_keeps_letterbox_bars_untouched() {
    let gpu = common::gpu();
    let mut comp = Compositor::new(&gpu, 8, 4).unwrap();
    let red = solid(&gpu, 2, 4, [255, 0, 0, 255]);
    let mut enc = encoder(&gpu);
    comp.begin(&mut enc);
    assert!(comp.blit_fixed(&gpu, &mut enc, &red, Shade::Rgba, fit_rect(2, 4, 8, 4, 0), 0, 1.0));
    gpu.queue.submit([enc.finish()]);
    let px = comp.output().readback(&gpu).unwrap();
    let at = |x: usize, y: usize| &px[(y * 8 + x) * 4..(y * 8 + x) * 4 + 3];
    assert_eq!(at(0, 1), [0, 0, 0]);
    assert_eq!(at(3, 1), [255, 0, 0]);
    assert_eq!(at(7, 2), [0, 0, 0]);
}

#[test]
fn fit_rect_modes() {
    // 1:2 source into 2:1 target
    assert_eq!(fit_rect(2, 4, 8, 4, 0), [3.0, 0.0, 2.0, 4.0]);
    assert_eq!(fit_rect(2, 4, 8, 4, 1), [0.0, -6.0, 8.0, 16.0]);
    assert_eq!(fit_rect(2, 4, 8, 4, 2), [0.0, 0.0, 8.0, 4.0]);
}

#[test]
fn fit_leaves_transparent_bars_fill_covers() {
    let gpu = common::gpu();
    let mut comp = Compositor::new(&gpu, 8, 4).unwrap();
    let red = solid(&gpu, 2, 4, [255, 0, 0, 255]);
    let mut enc = encoder(&gpu);
    comp.begin(&mut enc);
    comp.layer(&gpu, &mut enc, &red, Shade::Rgba, fit_rect(2, 4, 8, 4, 0), 0, 1.0);
    gpu.queue.submit([enc.finish()]);
    let px = comp.output().readback(&gpu).unwrap();
    let at = |x: usize, y: usize| &px[(y * 8 + x) * 4..(y * 8 + x) * 4 + 3];
    assert_eq!(at(0, 1), [0, 0, 0]);
    assert_eq!(at(3, 1), [255, 0, 0]);
    assert_eq!(at(4, 2), [255, 0, 0]);
    assert_eq!(at(7, 2), [0, 0, 0]);

    let mut enc = encoder(&gpu);
    comp.begin(&mut enc);
    comp.layer(&gpu, &mut enc, &red, Shade::Rgba, fit_rect(2, 4, 8, 4, 1), 0, 1.0);
    gpu.queue.submit([enc.finish()]);
    let px = comp.output().readback(&gpu).unwrap();
    assert!(px.chunks(4).all(|p| p[..3] == [255, 0, 0]));
}

#[test]
fn begin_clears_to_black() {
    let gpu = common::gpu();
    let mut comp = Compositor::new(&gpu, 4, 4).unwrap();
    // Something on it first, so the clear has work to do.
    let mut enc = encoder(&gpu);
    comp.begin(&mut enc);
    comp.layer(&gpu, &mut enc, &solid(&gpu, 4, 4, [200, 100, 50, 255]), Shade::Rgba, FULL, 0, 1.0);
    gpu.queue.submit([enc.finish()]);
    let mut enc = encoder(&gpu);
    comp.begin(&mut enc);
    gpu.queue.submit([enc.finish()]);
    let px = comp.output().readback(&gpu).unwrap();
    assert!(px.chunks(4).all(|p| p == [0, 0, 0, 255]), "{:?}", &px[..4]);
}

#[test]
fn many_layers_in_one_encoder() {
    // Eight layers with their own colour, mode and opacity, some through the shader blend and
    // some fixed-function, all recorded in one encoder: each must use its own values.
    let gpu = common::gpu();
    let mut comp = Compositor::new(&gpu, 4, 4).unwrap();
    let layers: [([u8; 4], u32, f32, bool); 8] = [
        ([200, 40, 40, 255], 0, 1.0, false),
        ([20, 180, 60, 255], 0, 0.5, true),
        ([60, 60, 220, 255], 2, 0.75, false),
        ([250, 250, 250, 255], 3, 0.5, true),
        ([120, 200, 30, 255], 4, 0.6, false),
        ([90, 90, 90, 255], 5, 0.3, false),
        ([255, 255, 255, 255], 9, 0.8, false),
        ([10, 200, 255, 255], 2, 0.25, true),
    ];
    let textures: Vec<Texture> = layers.iter().map(|(c, ..)| solid(&gpu, 4, 4, *c)).collect();
    let mut enc = encoder(&gpu);
    comp.begin(&mut enc);
    let mut want = [0.0f64; 3];
    for ((c, mode, opacity, fixed), tex) in layers.iter().zip(&textures) {
        if *fixed {
            assert!(comp.blit_fixed(&gpu, &mut enc, tex, Shade::Rgba, FULL, *mode, *opacity));
        } else {
            comp.layer(&gpu, &mut enc, tex, Shade::Rgba, FULL, *mode, *opacity);
        }
        let s = [0, 1, 2].map(|i| c[i] as f64 / 255.0);
        // the composition is stored as 8-bit after every layer
        want = cpu_blend(*mode, want, s, *opacity as f64).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0);
    }
    gpu.queue.submit([enc.finish()]);
    let px = comp.output().readback(&gpu).unwrap();
    let want = want.map(|v| (v * 255.0).round() as i32);
    for p in px.chunks(4) {
        for c in 0..3 {
            assert!((p[c] as i32 - want[c]).abs() <= 2, "{p:?} vs {want:?}");
        }
    }
}
