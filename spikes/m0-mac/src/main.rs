//! M0 spike: EVJ on wgpu/Metal. See README.md.
mod app;
mod bench;
mod blit;
mod gpu;
mod hap_tex;
mod player;
mod stats;
mod upload;
// EVJ's pure-Rust MOV / HAP readers, shared with the Windows build (`crate::mov` is what hap.rs imports).
#[path = "../../../crates/evj-media/src/hap.rs"]
mod hap;
#[path = "../../../crates/evj-media/src/mov.rs"]
mod mov;
#[cfg(target_os = "macos")]
mod vt;

use anyhow::{Context, Result, bail};
use gpu::Gpu;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("probe") => probe(),
        Some("play") => run_app(app::Options::parse(&args[1..])?).map(|_| ()),
        Some("bench") => bench(&args[1..]),
        Some("vt-speed") => vt_speed(&args[1..]),
        Some("hap-speed") => hap_speed(&args[1..]),
        Some("gpu-cost") => gpu_cost(&args[1..]),
        _ => bail!(
            "usage: evj-m0-mac probe\n       evj-m0-mac play <file>... [--outputs N] [--upload write|staging] [--log path]\n       evj-m0-mac bench <secs> <file>... [--outputs N] [--upload write|staging] [--report path] [--log path]"
        ),
    }
}

/// `bench <secs> <file>...`: plays for `secs` after the warm-up, prints the report and writes it
/// to `--report` (default `evj-m0-<unix time>.bench.txt` in the current directory).
fn bench(args: &[String]) -> Result<()> {
    let secs: f64 = args.first().context("bench needs a duration in seconds")?.parse().context("bench duration")?;
    let mut opts = app::Options::parse(&args[1..])?;
    opts.bench = Some(secs);
    let path = opts.report.clone().unwrap_or_else(|| {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        format!("evj-m0-{stamp}.bench.txt").into()
    });
    let report = run_app(opts)?.context("bench ended before its report (control window closed?)")?;
    println!("{report}");
    std::fs::write(&path, report).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// Diagnostic: decodes a clip through VtReader as fast as possible, holding `hold` frames
/// (as the player's queue does), and prints the decode rate.
fn vt_speed(args: &[String]) -> Result<()> {
    let path = std::path::PathBuf::from(args.first().context("vt-speed <file> [hold]")?);
    let hold: usize = args.get(1).map_or(Ok(0), |h| h.parse())?;
    let gpu = Gpu::new()?;
    let mut r = vt::VtReader::open(&path)?;
    let t0 = std::time::Instant::now();
    let mut held = std::collections::VecDeque::new();
    let (mut n, mut on_gpu) = (0, 0);
    while let Some(f) = r.next_frame(&gpu)? {
        n += 1;
        on_gpu += f.on_gpu as usize;
        held.push_back(f);
        if held.len() > hold {
            held.pop_front();
        }
    }
    let s = t0.elapsed().as_secs_f64();
    println!("{}: {n} frames ({on_gpu} IOSurface-backed) in {s:.2} s = {:.1} fps (holding {hold})", path.display(), n as f64 / s);
    Ok(())
}

/// Diagnostic: reads + decompresses every frame of a HAP clip on one thread (no GPU) and
/// prints the rate and the slowest frame.
fn hap_speed(args: &[String]) -> Result<()> {
    let path = std::path::PathBuf::from(args.first().context("hap-speed <file>")?);
    let mut src = hap_tex::HapSource::open(&path)?;
    let (mut buf, mut worst) = (Vec::new(), 0.0f64);
    let t0 = std::time::Instant::now();
    for i in 0..src.frames {
        let f0 = std::time::Instant::now();
        src.read(i, &mut buf)?;
        worst = worst.max(f0.elapsed().as_secs_f64() * 1000.0);
    }
    let s = t0.elapsed().as_secs_f64();
    println!(
        "{}: {} frames in {s:.2} s = {:.1} fps, {:.2} ms/frame, worst {worst:.2} ms, {:.1} MB/frame",
        path.display(),
        src.frames,
        src.frames as f64 / s,
        s * 1000.0 / src.frames as f64,
        buf.len() as f64 / 1e6
    );
    Ok(())
}

/// Diagnostic: GPU cost of one show frame without windows or vsync — HAP layers (frame 0,
/// re-uploaded each time with write_texture when `--upload` is given) composited into
/// 1920×1080 and blitted to one 1920×1080 target; submit-to-idle per frame, 300 frames.
fn gpu_cost(args: &[String]) -> Result<()> {
    let upload = args.iter().any(|a| a == "--upload");
    let gpu = Gpu::new()?;
    let mut layers = Vec::new();
    for f in args.iter().filter(|a| !a.starts_with("--")) {
        let mut src = hap_tex::HapSource::open(std::path::Path::new(f))?;
        let mut data = Vec::new();
        src.read(0, &mut data)?;
        let tex = hap_tex::hap_texture(&gpu, &src);
        hap_tex::upload_bc(&gpu, &tex, src.format, &data);
        let view = tex.create_view(&Default::default());
        layers.push((tex, view, src.format, src.uv_scale(), data));
    }
    let target = |format| {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: app::COMP_W, height: app::COMP_H, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    let (comp, out) = (target(wgpu::TextureFormat::Rgba8Unorm), target(wgpu::TextureFormat::Bgra8Unorm));
    let (comp_v, out_v) = (comp.create_view(&Default::default()), out.create_view(&Default::default()));
    let (bc, bo) = (blit::Blitter::new(&gpu, wgpu::TextureFormat::Rgba8Unorm), blit::Blitter::new(&gpu, wgpu::TextureFormat::Bgra8Unorm));
    let mut times = Vec::new();
    for i in 0..330 {
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let t0 = std::time::Instant::now();
        if upload {
            for (tex, _, format, _, data) in &layers {
                hap_tex::upload_bc(&gpu, tex, *format, data);
            }
        }
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        bc.clear(&mut enc, &comp_v);
        for (_, view, format, uv, _) in layers.iter().rev() {
            bc.draw(&mut enc, &comp_v, &[view], hap_tex::blit_kind(*format), *uv, 1.0);
        }
        bo.clear(&mut enc, &out_v);
        bo.draw(&mut enc, &out_v, &[&comp_v], blit::BlitKind::Rgba, [1.0, 1.0], 1.0);
        gpu.queue.submit([enc.finish()]);
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        if i >= 30 {
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
    }
    times.sort_by(f64::total_cmp);
    let q = |p: f64| times[((p / 100.0) * (times.len() - 1) as f64).round() as usize];
    println!("gpu-cost: {} HAP layers{}: median {:.2} ms, p90 {:.2} ms, p99 {:.2} ms, max {:.2} ms", layers.len(), if upload { " + write_texture" } else { "" }, q(50.0), q(90.0), q(99.0), q(100.0));
    Ok(())
}

/// Runs the player until its control window is closed (or the bench time is up).
fn run_app(opts: app::Options) -> Result<Option<String>> {
    let event_loop = EventLoop::new()?;
    let mut app = app::App::new(opts)?;
    event_loop.run_app(&mut app)?;
    if let Some(e) = app.error.take() {
        return Err(e);
    }
    Ok(app.report.take())
}

/// Prints the adapter report, then opens a hidden window to list surface present modes and monitors.
fn probe() -> Result<()> {
    let gpu = Gpu::new()?;
    print!("{}", gpu.probe_report());
    let event_loop = EventLoop::new()?;
    let mut p = Probe { gpu: &gpu, done: false };
    event_loop.run_app(&mut p)?;
    Ok(())
}

struct Probe<'a> {
    gpu: &'a Gpu,
    done: bool,
}

impl ApplicationHandler for Probe<'_> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.done {
            return;
        }
        self.done = true;
        for m in el.available_monitors() {
            println!(
                "monitor: {} {}x{} px, scale {}",
                m.name().unwrap_or_default(),
                m.size().width,
                m.size().height,
                m.scale_factor()
            );
        }
        match el.create_window(Window::default_attributes().with_visible(false).with_title("evj-m0 probe")) {
            Ok(w) => {
                let w = Arc::new(w);
                println!("window scale factor: {}", w.scale_factor());
                match self.gpu.instance.create_surface(w.clone()) {
                    Ok(s) => print!("{}", self.gpu.surface_report(&s)),
                    Err(e) => println!("surface: n/a ({e})"),
                }
            }
            Err(e) => println!("window: n/a ({e})"),
        }
        el.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}
