//! The built-in effects and transitions in WGSL (port of `evj-engine/tests/effects.rs`), their
//! metadata against the HLSL originals, and golden images.
//! `EVJ_UPDATE_GOLDEN=1 cargo test -p evj-gpu --test effects` rewrites the golden images of the
//! backend it runs on (`tests/golden/<backend>/`).
mod common;
use evj_core::effect::{EffectRef, Kind, parse_meta, resolve};
use evj_gpu::{FxParams, FxRunner, Gpu, Library, Texture};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const W: u32 = 32;
const H: u32 = 16;

/// One device and built-in library for the tests that only read it (compiling 31 programs per
/// test would dominate the run time on the 2-core test Mac).
fn shared() -> &'static (Gpu, Library) {
    static LIB: OnceLock<(Gpu, Library)> = OnceLock::new();
    LIB.get_or_init(|| {
        let gpu = common::gpu();
        let lib = Library::new(&gpu, vec![]);
        (gpu, lib)
    })
}

fn encoder(g: &Gpu) -> wgpu::CommandEncoder {
    g.device.create_command_encoder(&Default::default())
}

/// Gradient + noise so geometric effects visibly move things.
fn pattern_px(w: u32, h: u32) -> Vec<u8> {
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let n = ((x * 7919 + y * 104729) % 97) as u8;
            px.extend_from_slice(&[(x * 256 / w) as u8, (y * 256 / h) as u8, n.wrapping_mul(2), 255]);
        }
    }
    px
}

fn upload(gpu: &Gpu, w: u32, h: u32, px: &[u8]) -> Texture {
    let t = Texture::new_rgba(gpu, w, h).unwrap();
    t.upload(gpu, px, w * 4).unwrap();
    t
}

fn pattern(gpu: &Gpu) -> (Texture, Vec<u8>) {
    let px = pattern_px(W, H);
    (upload(gpu, W, H, &px), px)
}

/// One pass of a built-in effect at its defaults over `src` (`w`×`h`).
fn pass(gpu: &Gpu, lib: &Library, name: &str, src: &Texture, w: u32, h: u32, values: [f32; 16]) -> Vec<u8> {
    let e = lib.find(name).unwrap_or_else(|| panic!("{name} missing"));
    let program = e.program.as_ref().unwrap_or_else(|| panic!("{name}: {:?}", e.error));
    let mut fx = FxRunner::new(gpu, w, h).unwrap();
    let params = FxParams { time: 0.25, beat: 0.25, progress: 0.0, values };
    let mut enc = encoder(gpu);
    let out = fx.pass(gpu, &mut enc, program, src, None, &params);
    gpu.queue.submit([enc.finish()]);
    fx.readback(gpu, &out).unwrap()
}

fn run(name: &str) -> (Vec<u8>, Vec<u8>) {
    let (gpu, lib) = shared();
    let e = lib.find(name).unwrap_or_else(|| panic!("{name} missing"));
    let (src, px) = pattern(gpu);
    (pass(gpu, lib, name, &src, W, H, resolve(&e.meta, &EffectRef::new(name), 0.25)), px)
}

fn max_diff(a: &[u8], b: &[u8]) -> i32 {
    a.iter().zip(b).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap_or(0)
}

#[test]
fn every_builtin_compiles() {
    let (_, lib) = shared();
    assert!(lib.entries.len() >= 16, "{}", lib.entries.len());
    assert_eq!(lib.entries.len(), 31, "19 effects + 12 transitions, one per .hlsl");
    for e in &lib.entries {
        assert!(e.program.is_some(), "{}: {:?}", e.meta.name, e.error);
    }
}

#[test]
fn defaults_are_identity() {
    for name in [
        "Transform", "Brightness/Contrast", "Hue Shift", "Colorize", "Blur", "RGB Shift", "Pixelate", "Posterize", "Edge", "Strobe", "Wave",
        "Feedback", "Vignette",
    ] {
        let (out, input) = run(name);
        assert!(max_diff(&out, &input) <= 3, "{name} changed the image at default settings (max diff {})", max_diff(&out, &input));
    }
}

#[test]
fn some_effects_change_the_image_by_default() {
    for name in ["Invert", "Kaleidoscope", "Mirror"] {
        let (out, input) = run(name);
        assert!(max_diff(&out, &input) > 20, "{name} did nothing");
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("evj-gpu-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn custom_folder_hot_reload_and_errors() {
    let dir = temp_dir("fx");
    let good = r#"/*@evj { "name": "My Red", "params": [] } */
fn effect(uv: vec2f) -> vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }"#;
    std::fs::write(dir.join("red.wgsl"), good).unwrap();
    std::fs::write(dir.join("broken.wgsl"), "/*@evj { \"name\": \"Broken\" } */\nfn effect(uv: vec2f) -> vec4f { return oops; }").unwrap();
    // HLSL effects are not loaded any more (README explains how to port them).
    std::fs::write(dir.join("old.hlsl"), "/*@evj { \"name\": \"Old HLSL\" } */ float4 effect(float2 uv) { return 1; }").unwrap();

    let gpu = common::gpu();
    let mut lib = Library::new(&gpu, vec![dir.clone()]);
    assert!(lib.find("My Red").and_then(|e| e.program.as_ref()).is_some());
    assert!(lib.find("Old HLSL").is_none(), ".hlsl files are ignored");
    let broken = lib.find("Broken").expect("broken effect listed with its error");
    let err = broken.error.as_deref().unwrap_or("");
    assert!(broken.program.is_none() && err.contains("oops") && err.contains("broken.wgsl:2:"), "{err:?}");

    let v = lib.version;
    std::thread::sleep(std::time::Duration::from_millis(1100)); // mtime resolution
    std::fs::write(dir.join("red.wgsl"), good.replace("My Red", "My Green")).unwrap();
    assert!(lib.reload_changed(&gpu));
    assert!(lib.version > v);
    assert!(lib.find("My Green").is_some() && lib.find("My Red").is_none());
    assert!(!lib.reload_changed(&gpu), "nothing changed since");

    std::fs::remove_file(dir.join("broken.wgsl")).unwrap();
    lib.rescan(&gpu);
    assert!(lib.find("Broken").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transitions_start_at_source_and_end_at_destination() {
    let (gpu, lib) = shared();
    let names: Vec<String> = lib.transitions().map(|e| e.meta.name.clone()).collect();
    assert!(names.len() >= 12, "{names:?}");
    let (from, _) = pattern(gpu);
    let from_px = {
        let mut fx = FxRunner::new(gpu, W, H).unwrap();
        let copy = lib.find("Invert").unwrap();
        // two inversions = the pattern itself, read back through the runner
        let p = FxParams { time: 0.0, beat: 0.0, progress: 0.0, values: resolve(&copy.meta, &EffectRef::new("Invert"), 0.0) };
        let mut enc = encoder(gpu);
        let a = fx.pass(gpu, &mut enc, copy.program.as_ref().unwrap(), &from, None, &p);
        let b = fx.pass(gpu, &mut enc, copy.program.as_ref().unwrap(), &a, None, &p);
        gpu.queue.submit([enc.finish()]);
        fx.readback(gpu, &b).unwrap()
    };
    let to = upload(gpu, W, H, &[20u8, 200, 90, 255].repeat((W * H) as usize));
    let to_px = [20u8, 200, 90, 255].repeat((W * H) as usize);
    for name in names {
        let e = lib.find_transition(&name).unwrap();
        let program = e.program.as_ref().unwrap_or_else(|| panic!("{name}: {:?}", e.error));
        let mut fx = FxRunner::new(gpu, W, H).unwrap();
        for (progress, want) in [(0.0f32, &from_px), (1.0, &to_px)] {
            let p = FxParams { time: 0.0, beat: 0.0, progress, values: resolve(&e.meta, &EffectRef::new(&name), 0.0) };
            let mut enc = encoder(gpu);
            let out = fx.pass(gpu, &mut enc, program, &from, Some(&to), &p);
            gpu.queue.submit([enc.finish()]);
            let px = fx.readback(gpu, &out).unwrap();
            assert!(max_diff(&px, want) <= 3, "{name} at progress {progress}: max diff {}", max_diff(&px, want));
        }
    }
}

#[test]
fn effect_and_transition_names_do_not_collide() {
    let (_, lib) = shared();
    assert_eq!(lib.find("Pixelate").unwrap().meta.kind, Kind::Effect);
    assert_eq!(lib.find_transition("Pixelate").unwrap().meta.kind, Kind::Transition);
}

#[test]
fn custom_transition_is_imported_from_the_folder() {
    let dir = temp_dir("tr");
    std::fs::write(
        dir.join("iris.wgsl"),
        r#"/*@evj { "name": "Iris", "kind": "transition", "params": [] } */
fn effect(uv: vec2f) -> vec4f { return select(SRC(uv), DST(uv), length(uv - 0.5) < PROGRESS * 0.75); }"#,
    )
    .unwrap();
    let gpu = common::gpu();
    let lib = Library::new(&gpu, vec![dir.clone()]);
    let iris = lib.find_transition("Iris").expect("custom transition listed");
    assert!(iris.program.is_some(), "{:?}", iris.error);
    assert!(lib.find("Iris").is_none(), "not offered as an effect");
    let _ = std::fs::remove_dir_all(&dir);
}

/// One row of `pixels` (RGBA) through `name` with `set` params; RGBA back.
fn key(name: &str, pixels: &[[u8; 4]], set: &[(&str, f64)]) -> Vec<[u8; 4]> {
    let (gpu, lib) = shared();
    let e = lib.find(name).unwrap_or_else(|| panic!("{name} missing"));
    let w = pixels.len() as u32;
    let src = upload(gpu, w, 1, &pixels.concat());
    let mut r = EffectRef::new(name);
    for (p, v) in set {
        r.param_mut(p, 0.0).value = *v;
    }
    pass(gpu, lib, name, &src, w, 1, resolve(&e.meta, &r, 0.0)).chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect()
}

#[test]
fn chroma_key_removes_a_green_screen_and_keeps_the_rest() {
    let px = key("Chroma Key", &[[0, 177, 64, 255], [20, 150, 50, 255], [220, 40, 40, 255], [230, 200, 170, 255]], &[]);
    assert!(px[0][3] < 10, "the green screen goes: {:?}", px[0]);
    assert!(px[1][3] < 60, "a darker green (shadow) goes too: {:?}", px[1]);
    assert!(px[2][3] > 245, "red stays: {:?}", px[2]);
    assert!(px[3][3] > 245, "skin stays: {:?}", px[3]);
}

#[test]
fn chroma_key_sliders_at_their_top_do_not_wipe_the_picture() {
    let px = key("Chroma Key", &[[220, 40, 40, 255], [40, 60, 140, 255]], &[("tolerance", 1.0), ("softness", 1.0)]);
    assert!(px[0][3] > 20 && px[1][3] > 20, "red and a blue suit keep something: {px:?}");
}

#[test]
fn chroma_key_on_white_keeps_grey_text() {
    let white = [("key_r", 1.0), ("key_g", 1.0), ("key_b", 1.0)];
    let px = key("Chroma Key", &[[255, 255, 255, 255], [250, 250, 248, 255], [120, 120, 120, 255], [0, 0, 0, 255]], &white);
    assert!(px[0][3] < 10 && px[1][3] < 30, "white background goes: {:?}", &px[..2]);
    assert!(px[2][3] > 245 && px[3][3] > 245, "grey and black stay: {:?}", &px[2..]);
}

#[test]
fn chroma_key_spill_takes_the_green_out_of_edges() {
    let edge = [[150, 200, 110, 255]];
    let none = key("Chroma Key", &edge, &[("spill", 0.0)]);
    let full = key("Chroma Key", &edge, &[("spill", 1.0)]);
    assert!(full[0][3] > 200, "an edge pixel stays mostly opaque: {:?}", full[0]);
    let cast = |p: [u8; 4]| p[1] as i32 - (p[0].max(p[2]) as i32);
    assert!(cast(none[0]) > 40, "without spill the edge stays green: {:?}", none[0]);
    assert!(cast(full[0]) <= 0, "with spill it is no longer green: {:?}", full[0]);
}

fn effects_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../effects")
}

/// Every `.wgsl` under `effects/` (and `effects/transitions/`).
fn wgsl_files() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [effects_dir(), effects_dir().join("transitions")]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "wgsl"))
        .collect();
    v.sort();
    v
}

#[test]
fn metadata_matches_the_hlsl_originals() {
    let files = wgsl_files();
    assert_eq!(files.len(), 31, "{files:?}");
    for wgsl in files {
        let hlsl = wgsl.with_extension("hlsl");
        let a = parse_meta(&std::fs::read_to_string(&wgsl).unwrap()).unwrap_or_else(|e| panic!("{}: {e:#}", wgsl.display()));
        let b = parse_meta(&std::fs::read_to_string(&hlsl).unwrap_or_else(|e| panic!("{}: {e}", hlsl.display()))).unwrap();
        assert_eq!(a, b, "{}", wgsl.display());
    }
}

// ---- golden images ----

const GW: u32 = 64;
const GH: u32 = 36;

/// Golden images per backend (`metal`, `dx12`): hash- and `sin`-based shaders (Dissolve) and
/// float rounding differ between GPU vendors, so each backend keeps its own reference.
/// Whether HLSL and WGSL agree is `parity_windows.rs`'s job.
fn golden_dir(gpu: &Gpu) -> PathBuf {
    let backend = format!("{:?}", gpu.adapter.get_info().backend).to_lowercase();
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden").join(backend)
}

fn slug(name: &str) -> String {
    name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

fn save_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(rgba).unwrap();
    }
    std::fs::write(path, out).unwrap();
}

fn load_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut r = dec.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba, "{}", path.display());
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

/// (mean absolute difference per channel, share of pixels with a channel off by more than 8).
fn compare(a: &[u8], b: &[u8]) -> (f64, f64) {
    let mut sum = 0u64;
    let mut bad = 0usize;
    for (p, q) in a.chunks(4).zip(b.chunks(4)) {
        let d: Vec<u32> = (0..4).map(|k| (p[k] as i32 - q[k] as i32).unsigned_abs()).collect();
        sum += d.iter().map(|&x| x as u64).sum::<u64>();
        bad += (d.iter().copied().max().unwrap_or(0) > 8) as usize;
    }
    let n = (a.len() / 4) as f64;
    (sum as f64 / (n * 4.0), bad as f64 / n)
}

fn check(dir: &Path, name: &str, px: &[u8], failures: &mut Vec<String>) {
    let path = dir.join(format!("{name}.png"));
    if std::env::var_os("EVJ_UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(dir).unwrap();
        save_png(&path, GW, GH, px);
        return;
    }
    if !path.exists() {
        failures.push(format!("{name}: no golden image (run with EVJ_UPDATE_GOLDEN=1 to create it)"));
        return;
    }
    let (w, h, want) = load_png(&path);
    let (mean, bad) = if (w, h) == (GW, GH) { compare(px, &want) } else { (255.0, 1.0) };
    // Float rounding and transcendental functions differ a little between GPUs: allow small noise.
    if mean > 0.8 || bad > 0.004 {
        let got = std::env::temp_dir().join(format!("evj-gpu-golden-{name}.png"));
        save_png(&got, GW, GH, px);
        failures.push(format!("{name}: mean diff {mean:.2}, {:.2}% pixels off by > 8 (got {})", bad * 100.0, got.display()));
    }
}

#[test]
fn builtins_match_golden_images() {
    let (gpu, lib) = shared();
    let dir = golden_dir(gpu);
    if !dir.exists() && std::env::var_os("EVJ_UPDATE_GOLDEN").is_none() {
        eprintln!("no golden images for this backend ({}): skipped; EVJ_UPDATE_GOLDEN=1 creates them", dir.display());
        return;
    }
    let from = upload(gpu, GW, GH, &pattern_px(GW, GH));
    // The incoming picture for transitions: another gradient, partly transparent at the bottom.
    let to_px: Vec<u8> = (0..GH)
        .flat_map(|y| (0..GW).flat_map(move |x| [255 - (x * 4) as u8, 60 + y as u8 * 4, (x * y % 200) as u8, if y > GH * 3 / 4 { 128 } else { 255 }]))
        .collect();
    let to = upload(gpu, GW, GH, &to_px);
    let mut failures = Vec::new();
    let mut checked = 0;
    for e in &lib.entries {
        let name = &e.meta.name;
        let program = e.program.as_ref().unwrap_or_else(|| panic!("{name}: {:?}", e.error));
        let defaults = resolve(&e.meta, &EffectRef::new(name), 0.25);
        let mut fx = FxRunner::new(gpu, GW, GH).unwrap();
        let mut render = |values: [f32; 16], progress: f32, second: Option<&Texture>| {
            let p = FxParams { time: 0.25, beat: 0.25, progress, values };
            let mut enc = encoder(gpu);
            let out = fx.pass(gpu, &mut enc, program, &from, second, &p);
            gpu.queue.submit([enc.finish()]);
            fx.readback(gpu, &out).unwrap()
        };
        match e.meta.kind {
            Kind::Effect => {
                check(&dir, &format!("fx-{}-default", slug(name)), &render(defaults, 0.0, None), &mut failures);
                // Every parameter moved to 70% of its range (30% where 70% is the default).
                let mut alt = defaults;
                for (i, d) in e.meta.params.iter().enumerate() {
                    let v = d.min + 0.7 * (d.max - d.min);
                    alt[i] = if (v - d.default).abs() < 1e-6 { d.min + 0.3 * (d.max - d.min) } else { v };
                }
                check(&dir, &format!("fx-{}-alt", slug(name)), &render(alt, 0.0, None), &mut failures);
                checked += 2;
            }
            Kind::Transition => {
                check(&dir, &format!("tr-{}-mid", slug(name)), &render(defaults, 0.5, Some(&to)), &mut failures);
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 19 * 2 + 12);
    assert!(failures.is_empty(), "golden mismatches:\n{}", failures.join("\n"));
}

#[test]
fn readme_examples_compile() {
    let (gpu, _) = shared();
    let readme = std::fs::read_to_string(effects_dir().join("README.md")).unwrap();
    let blocks: Vec<&str> = readme.split("```wgsl\n").skip(1).map(|b| &b[..b.find("```").unwrap()]).collect();
    assert_eq!(blocks.len(), 2, "an effect and a transition");
    for src in blocks {
        let meta = parse_meta(src).unwrap();
        let wgsl = evj_core::effect::build_wgsl(&meta, src);
        evj_gpu::FxProgram::compile(gpu, &wgsl, evj_core::effect::wgsl_prelude_lines(&meta), "README.md").unwrap_or_else(|e| panic!("{e:#}\n{src}"));
    }
}
