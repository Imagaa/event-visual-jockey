mod common;
use evj_core::effect::{build_wgsl, parse_meta, wgsl_prelude_lines};
use evj_gpu::{FixedBlend, FxParams, FxProgram, FxRunner, Gpu, RenderTarget, Texture};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn program(g: &Gpu, src: &str) -> anyhow::Result<FxProgram> {
    let meta = parse_meta(src)?;
    FxProgram::compile(g, &build_wgsl(&meta, src), wgsl_prelude_lines(&meta), "my.wgsl")
}

fn solid(g: &Gpu, w: u32, h: u32, rgba: [u8; 4]) -> Texture {
    let t = Texture::new_rgba(g, w, h).unwrap();
    t.upload(g, &rgba.repeat((w * h) as usize), w * 4).unwrap();
    t
}

fn params(values: &[f32]) -> FxParams {
    let mut v = [0.0; 16];
    v[..values.len()].copy_from_slice(values);
    FxParams { time: 0.0, beat: 0.0, progress: 0.0, values: v }
}

fn encoder(g: &Gpu) -> wgpu::CommandEncoder {
    g.device.create_command_encoder(&Default::default())
}

/// Counts wgpu errors no error scope caught (the default handler would panic).
fn count_uncaptured(g: &Gpu) -> Arc<AtomicUsize> {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    g.device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
        eprintln!("uncaptured wgpu error: {e}");
        c.fetch_add(1, Ordering::SeqCst);
    }));
    n
}

const HEADER: &str = r#"/*@evj { "name": "T", "params": [ { "name": "amount", "min": 0, "max": 1, "default": 1 } ] } */"#;

#[test]
fn compile_errors_point_at_the_users_line() {
    let g = common::gpu();
    let leaks = count_uncaptured(&g);
    // The header is line 1 of the file; each body starts on line 2.
    let cases: [(&str, &str); 6] = [
        // syntax error on line 7
        ("\n\n\nfn effect(uv: vec2f) -> vec4f {\n    let c = SRC(uv);\n    return c +* 2.0;\n}\n", "my.wgsl:7:"),
        // unknown name on line 3
        ("fn effect(uv: vec2f) -> vec4f {\n    return SRC(uv) * oops;\n}\n", "my.wgsl:3:"),
        // type error on line 3
        ("fn effect(uv: vec2f) -> vec4f {\n    let x: f32 = vec2f(1.0, 2.0);\n    return SRC(uv) * x;\n}\n", "my.wgsl:3:"),
        // assigning to a constant on line 4
        ("fn effect(uv: vec2f) -> vec4f {\n    let k = 2.0;\n    k = 3.0;\n    return SRC(uv) * k;\n}\n", "my.wgsl:4:"),
        // wrong return type: the generated entry point cannot use it
        ("fn effect(uv: vec2f) -> f32 { return 1.0; }\n", "generated evj_main"),
        // no effect() at all
        ("fn other(uv: vec2f) -> vec4f { return SRC(uv); }\n", "fn effect(uv: vec2f) -> vec4f"),
    ];
    for (body, want) in cases {
        let src = format!("{HEADER}\n{body}");
        let err = match program(&g, &src) {
            Ok(_) => panic!("compiled:\n{src}"),
            Err(e) => format!("{e:#}"),
        };
        eprintln!("{err}");
        assert!(err.contains(want), "{want:?} not in {err:?}");
    }
    let _ = g.device.poll(wgpu::PollType::wait_indefinitely());
    assert_eq!(leaks.load(Ordering::SeqCst), 0, "a broken shader leaked a wgpu error past the error scope");
}

#[test]
fn non_uniform_sampling_compiles() {
    let g = common::gpu();
    let src = format!("{HEADER}\nfn effect(uv: vec2f) -> vec4f {{\n    if (uv.x > 0.5) {{ return SRC(uv); }}\n    return vec4f(0.0, 0.0, 0.0, 1.0);\n}}\n");
    let p = program(&g, &src).unwrap_or_else(|e| panic!("{e:#}"));
    let input = solid(&g, 8, 2, [200, 100, 50, 255]);
    let mut fx = FxRunner::new(&g, 8, 2).unwrap();
    let mut enc = encoder(&g);
    let out = fx.pass(&g, &mut enc, &p, &input, None, &params(&[1.0]));
    g.queue.submit([enc.finish()]);
    let px = fx.readback(&g, &out).unwrap();
    assert_eq!(&px[..4], &[0, 0, 0, 255], "left half black");
    assert_eq!(&px[7 * 4..8 * 4], &[200, 100, 50, 255], "right half = input");
}

#[test]
fn chained_passes_in_one_encoder_use_their_own_values() {
    let g = common::gpu();
    let p = program(&g, &format!("{HEADER}\nfn effect(uv: vec2f) -> vec4f {{ return SRC(uv) * amount; }}\n")).unwrap();
    let white = solid(&g, 4, 4, [255; 4]);
    let mut fx = FxRunner::new(&g, 4, 4).unwrap();
    let mut enc = encoder(&g);
    fx.begin_frame();
    let a = fx.pass(&g, &mut enc, &p, &white, None, &params(&[0.5]));
    let b = fx.pass(&g, &mut enc, &p, &a, None, &params(&[1.0]));
    let c = fx.pass(&g, &mut enc, &p, &b, None, &params(&[0.5]));
    g.queue.submit([enc.finish()]);
    let px = fx.readback(&g, &c).unwrap();
    for v in px {
        assert!((v as i32 - 64).abs() <= 2, "0.5 × 1.0 × 0.5 of white = 64, got {v}");
    }
}

#[test]
fn feedback_reads_the_kept_frame() {
    let g = common::gpu();
    let src = r#"/*@evj { "name": "Trail", "feedback": true, "params": [] } */
fn effect(uv: vec2f) -> vec4f { return mix(SRC(uv), PREV(uv), 0.5); }
"#;
    let p = program(&g, src).unwrap();
    let mut fx = FxRunner::new(&g, 4, 4).unwrap();
    let history = RenderTarget::new(&g, 4, 4).unwrap();
    let red = solid(&g, 4, 4, [255, 0, 0, 255]);
    let blue = solid(&g, 4, 4, [0, 0, 255, 255]);
    // history starts opaque black
    g.queue.write_texture(
        history.tex.as_image_copy(),
        &[0, 0, 0, 255].repeat(16),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16), rows_per_image: Some(4) },
        history.tex.size(),
    );
    let mut enc = encoder(&g);
    fx.begin_frame();
    let out = fx.pass(&g, &mut enc, &p, &red, Some(&history.as_texture()), &params(&[]));
    fx.keep(&mut enc, &out, &history);
    g.queue.submit([enc.finish()]);
    let first = fx.readback(&g, &out).unwrap();
    assert!((first[0] as i32 - 128).abs() <= 2 && first[2] <= 2, "{:?}", &first[..4]);

    let mut enc = encoder(&g);
    fx.begin_frame();
    let out = fx.pass(&g, &mut enc, &p, &blue, Some(&history.as_texture()), &params(&[]));
    g.queue.submit([enc.finish()]);
    let second = fx.readback(&g, &out).unwrap();
    assert!((second[0] as i32 - 64).abs() <= 2 && (second[2] as i32 - 128).abs() <= 2, "PREV is the kept frame: {:?}", &second[..4]);
}

#[test]
fn pass_blend_draws_premultiplied_over_the_target() {
    let g = common::gpu();
    let p = program(&g, &format!("{HEADER}\nfn effect(uv: vec2f) -> vec4f {{ return SRC(uv); }}\n")).unwrap();
    let half_red = solid(&g, 4, 4, [255, 0, 0, 128]);
    let mut fx = FxRunner::new(&g, 4, 4).unwrap();
    for (opacity, want) in [(1.0f32, [128, 0, 127]), (0.5, [64, 0, 191])] {
        let target = RenderTarget::new(&g, 4, 4).unwrap();
        g.queue.write_texture(
            target.tex.as_image_copy(),
            &[0, 0, 255, 255].repeat(16),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16), rows_per_image: Some(4) },
            target.tex.size(),
        );
        let mut enc = encoder(&g);
        fx.begin_frame();
        fx.pass_blend(&g, &mut enc, &p, &half_red, None, &params(&[1.0]), &target.view, FixedBlend::Alpha, opacity);
        g.queue.submit([enc.finish()]);
        let px = target.readback(&g).unwrap();
        for q in px.chunks(4) {
            for c in 0..3 {
                assert!((q[c] as i32 - want[c]).abs() <= 2, "opacity {opacity}: {q:?} vs {want:?}");
            }
            assert_eq!(q[3], 255, "the target's alpha is kept");
        }
    }
}

#[test]
fn pass_to_draws_into_another_target() {
    let g = common::gpu();
    let p = program(&g, &format!("{HEADER}\nfn effect(uv: vec2f) -> vec4f {{ return vec4f(1.0 - SRC(uv).rgb, 1.0); }}\n")).unwrap();
    let input = solid(&g, 4, 4, [255, 0, 100, 255]);
    let target = RenderTarget::new(&g, 4, 4).unwrap();
    let mut fx = FxRunner::new(&g, 4, 4).unwrap();
    let mut enc = encoder(&g);
    fx.pass_to(&g, &mut enc, &p, &input, None, &params(&[1.0]), &target.view);
    g.queue.submit([enc.finish()]);
    assert!(target.readback(&g).unwrap().chunks(4).all(|q| q == [0, 255, 155, 255]));
}

#[test]
fn a_pass_that_would_read_its_own_target_draws_nothing() {
    // D3D11 silently unbound such an input; wgpu would raise a validation error (a panic).
    let g = common::gpu();
    let leaks = count_uncaptured(&g);
    let p = program(&g, &format!("{HEADER}\nfn effect(uv: vec2f) -> vec4f {{ return SRC(uv); }}\n")).unwrap();
    let target = RenderTarget::new(&g, 4, 4).unwrap();
    let mut fx = FxRunner::new(&g, 4, 4).unwrap();
    let mut enc = encoder(&g);
    fx.pass_to(&g, &mut enc, &p, &target.as_texture(), None, &params(&[1.0]), &target.view);
    g.queue.submit([enc.finish()]);
    let _ = g.device.poll(wgpu::PollType::wait_indefinitely());
    assert_eq!(leaks.load(Ordering::SeqCst), 0);
}

#[test]
fn implicit_derivative_sampling_in_a_branch_is_harmless() {
    // naga 29 (and so wgpu) does not enforce derivative uniformity in fragment shaders; EVJ's
    // textures have a single mip level, so `textureSample` in a non-uniform branch samples level 0
    // exactly like SRC(). It must compile, render, and leak no device error.
    let g = common::gpu();
    let leaks = count_uncaptured(&g);
    let raw = program(&g, &format!("{HEADER}\nfn effect(uv: vec2f) -> vec4f {{\n    if (uv.x > 0.5) {{ return textureSample(evj_src, evj_samp, uv); }}\n    return vec4f(0.0, 0.0, 0.0, 1.0);\n}}\n")).unwrap();
    let safe = program(&g, &format!("{HEADER}\nfn effect(uv: vec2f) -> vec4f {{\n    if (uv.x > 0.5) {{ return SRC(uv); }}\n    return vec4f(0.0, 0.0, 0.0, 1.0);\n}}\n")).unwrap();
    let input: Vec<u8> = (0..16u32).flat_map(|i| [(i * 13) as u8, (i * 29) as u8, (i * 7) as u8, 255]).collect();
    let t = Texture::new_rgba(&g, 4, 4).unwrap();
    t.upload(&g, &input, 16).unwrap();
    let mut px = Vec::new();
    for p in [&raw, &safe] {
        // 7×5 from 4×4: magnified, so a wrong mip/derivative choice would show
        let mut fx = FxRunner::new(&g, 7, 5).unwrap();
        let mut enc = encoder(&g);
        let out = fx.pass(&g, &mut enc, p, &t, None, &params(&[1.0]));
        g.queue.submit([enc.finish()]);
        px.push(fx.readback(&g, &out).unwrap());
    }
    assert_eq!(px[0], px[1]);
    assert_eq!(leaks.load(Ordering::SeqCst), 0);
}

#[test]
fn deeply_nested_files_are_refused_not_a_crash() {
    let g = common::gpu();
    let parens = format!(
        "/*@evj {{ \"name\": \"Deep\", \"params\": [] }} */\nfn effect(uv: vec2f) -> vec4f {{\n  let x = {}1.0{};\n  return SRC(uv) * x;\n}}\n",
        "(".repeat(5000),
        ")".repeat(5000)
    );
    let err = program(&g, &parens).err().expect("refused").to_string();
    assert!(err.contains("my.wgsl:3") && err.contains("nest"), "{err}");
    let mut blocks = String::from("/*@evj { \"name\": \"Deep2\", \"params\": [] } */\nfn effect(uv: vec2f) -> vec4f {\n");
    blocks += &"{".repeat(2000);
    blocks += &"}".repeat(2000);
    blocks += "\nreturn SRC(uv);\n}\n";
    assert!(program(&g, &blocks).is_err());
    // Ordinary nesting still compiles.
    let ok = "/*@evj { \"name\": \"Ok\", \"params\": [] } */\nfn effect(uv: vec2f) -> vec4f { return SRC(uv) * ((((1.0)))); }\n";
    assert!(program(&g, ok).is_ok());
}
