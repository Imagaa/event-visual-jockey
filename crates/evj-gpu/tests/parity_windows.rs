//! HLSL (evj-render, Direct3D 11 WARP) against WGSL (evj-gpu, DX12 WARP): every built-in effect
//! (defaults and the golden "alt" values) and transition (progress 0.25 / 0.5 / 0.75) from the
//! same pattern must agree. Run at the final Windows test (software adapters, no GPU needed):
//! `cargo test -p evj-gpu --test parity_windows -- --ignored`
#![cfg(windows)]
use evj_core::effect::{EffectMeta, EffectRef, Kind, build_shader, build_wgsl, parse_meta, resolve, wgsl_prelude_lines};
use std::path::PathBuf;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

const W: u32 = 64;
const H: u32 = 36;

fn pattern() -> Vec<u8> {
    let mut px = Vec::new();
    for y in 0..H {
        for x in 0..W {
            let n = ((x * 7919 + y * 104729) % 97) as u8;
            px.extend_from_slice(&[(x * 256 / W) as u8, (y * 256 / H) as u8, n.wrapping_mul(2), 255]);
        }
    }
    px
}

/// The incoming picture of transitions: partly transparent at the bottom (premultiplied paths).
fn second() -> Vec<u8> {
    (0..H).flat_map(|y| (0..W).flat_map(move |x| [255 - (x * 4) as u8, 60 + y as u8 * 4, (x * y % 200) as u8, if y > H * 3 / 4 { 128 } else { 255 }])).collect()
}

/// Parameter sets: defaults, and every parameter at 70% of its range (30% where that is the default).
fn value_sets(meta: &EffectMeta) -> Vec<(&'static str, [f32; 16])> {
    let defaults = resolve(meta, &EffectRef::new(&meta.name), 0.25);
    let mut alt = defaults;
    for (i, d) in meta.params.iter().enumerate() {
        let v = d.min + 0.7 * (d.max - d.min);
        alt[i] = if (v - d.default).abs() < 1e-6 { d.min + 0.3 * (d.max - d.min) } else { v };
    }
    if meta.params.is_empty() { vec![("default", defaults)] } else { vec![("default", defaults), ("alt", alt)] }
}

struct D3d {
    gpu: evj_render::Gpu,
    from: evj_render::Texture,
    to: evj_render::Texture,
}

impl D3d {
    fn new() -> D3d {
        let gpu = evj_render::Gpu::new(evj_render::DeviceKind::Warp).unwrap();
        let tex = |px: &[u8]| {
            let t = evj_render::Texture::new_color(&gpu, DXGI_FORMAT_R8G8B8A8_UNORM, W, H).unwrap();
            t.upload(&gpu.ctx, px, W * 4);
            t
        };
        let (from, to) = (tex(&pattern()), tex(&second()));
        D3d { gpu, from, to }
    }

    fn render(&self, hlsl: &str, kind: Kind, values: [f32; 16], progress: f32) -> Result<Vec<u8>, String> {
        let program = evj_render::FxProgram::compile(&self.gpu, hlsl).map_err(|e| format!("{e:#}"))?;
        let mut fx = evj_render::FxRunner::new(&self.gpu, W, H).unwrap();
        let p = evj_render::FxParams { time: 0.25, beat: 0.25, progress, values };
        let second = (kind == Kind::Transition).then_some(&self.to);
        let out = fx.pass(&self.gpu, &program, &self.from, second, &p);
        fx.readback(&self.gpu, &out).map_err(|e| format!("{e:#}"))
    }
}

struct Wg {
    gpu: evj_gpu::Gpu,
    from: evj_gpu::Texture,
    to: evj_gpu::Texture,
}

impl Wg {
    fn new() -> Wg {
        let gpu = evj_gpu::Gpu::new(evj_gpu::GpuOptions { software: true }).expect("DX12 WARP adapter");
        let tex = |px: &[u8]| {
            let t = evj_gpu::Texture::new_rgba(&gpu, W, H).unwrap();
            t.upload(&gpu, px, W * 4).unwrap();
            t
        };
        let (from, to) = (tex(&pattern()), tex(&second()));
        Wg { gpu, from, to }
    }

    fn render(&self, meta: &EffectMeta, src: &str, file: &str, values: [f32; 16], progress: f32) -> Result<Vec<u8>, String> {
        let program = evj_gpu::FxProgram::compile(&self.gpu, &build_wgsl(meta, src), wgsl_prelude_lines(meta), file).map_err(|e| format!("{e:#}"))?;
        let mut fx = evj_gpu::FxRunner::new(&self.gpu, W, H).unwrap();
        let p = evj_gpu::FxParams { time: 0.25, beat: 0.25, progress, values };
        let second = (meta.kind == Kind::Transition).then_some(&self.to);
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        let out = fx.pass(&self.gpu, &mut enc, &program, &self.from, second, &p);
        self.gpu.queue.submit([enc.finish()]);
        fx.readback(&self.gpu, &out).map_err(|e| format!("{e:#}"))
    }
}

#[test]
#[ignore = "Windows final test: D3D11 WARP vs DX12 WARP"]
fn hlsl_and_wgsl_builtins_agree() {
    let effects = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../effects");
    let mut files: Vec<PathBuf> = [effects.clone(), effects.join("transitions")]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "wgsl"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 31);
    let (d3d, wg) = (D3d::new(), Wg::new());
    let mut failures = Vec::new();
    let mut compared = 0;
    for wgsl_path in files {
        let file = wgsl_path.file_name().unwrap().to_string_lossy().into_owned();
        let wgsl = std::fs::read_to_string(&wgsl_path).unwrap();
        let hlsl = std::fs::read_to_string(wgsl_path.with_extension("hlsl")).unwrap();
        let meta = parse_meta(&wgsl).unwrap();
        let hlsl_full = build_shader(&parse_meta(&hlsl).unwrap(), &hlsl, &file.replace(".wgsl", ".hlsl"));
        let cases: Vec<(String, [f32; 16], f32)> = match meta.kind {
            Kind::Effect => value_sets(&meta).into_iter().map(|(tag, v)| (tag.to_string(), v, 0.0)).collect(),
            Kind::Transition => [0.25f32, 0.5, 0.75].iter().map(|&p| (format!("progress {p}"), resolve(&meta, &EffectRef::new(&meta.name), 0.0), p)).collect(),
        };
        for (tag, values, progress) in cases {
            let a = d3d.render(&hlsl_full, meta.kind, values, progress);
            let b = wg.render(&meta, &wgsl, &file, values, progress);
            let (a, b) = match (a, b) {
                (Ok(a), Ok(b)) => (a, b),
                (a, b) => {
                    failures.push(format!("{} ({tag}): HLSL {:?} / WGSL {:?}", meta.name, a.err(), b.err()));
                    continue;
                }
            };
            let diffs: Vec<i32> = a.iter().zip(&b).map(|(x, y)| (*x as i32 - *y as i32).abs()).collect();
            let mean = diffs.iter().map(|&d| d as f64).sum::<f64>() / diffs.len() as f64;
            let max = diffs.iter().copied().max().unwrap_or(0);
            compared += 1;
            if mean > 1.0 || max > 6 {
                failures.push(format!("{} ({tag}): mean diff {mean:.2}, max {max}", meta.name));
            }
        }
    }
    assert!(compared >= 19 + 12 * 3, "{compared}");
    assert!(failures.is_empty(), "HLSL and WGSL differ:\n{}", failures.join("\n"));
}
