//! The player: one egui control window + N output windows showing the same 1920×1080 composition.
//! Everything GPU happens on this (main) thread; decoding runs on one thread per layer.
use crate::blit::Blitter;
use crate::gpu::Gpu;
use crate::player::Layer;
use crate::stats::{FrameStats, Mean, Stats};
use crate::upload::Upload;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::window::{Window, WindowId};

pub const COMP_W: u32 = 1920;
pub const COMP_H: u32 = 1080;
const COMP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Bench: numbers are reset after this much playback (as `evj --bench`).
pub const WARMUP: f64 = 2.0;
/// Without timestamp queries the GPU frame time is sampled every this many frames by waiting
/// for the GPU to go idle, submitting, and timing until the work is done.
/// `EVJ_M0_GPU_SAMPLE=<n>` overrides it (0 = never sample).
fn gpu_sample_every() -> u64 {
    std::env::var("EVJ_M0_GPU_SAMPLE").ok().and_then(|v| v.parse().ok()).unwrap_or(30)
}

#[derive(Clone, Debug)]
pub struct Options {
    pub files: Vec<PathBuf>,
    pub outputs: usize,
    pub upload: Upload,
    /// Bench mode: play this many seconds after the warm-up, write the report, quit.
    pub bench: Option<f64>,
    pub report: Option<PathBuf>,
    /// Log file with a stats line per second (for runs nobody watches).
    pub log: Option<PathBuf>,
    /// Test hook: release the last output window at this playback time, exactly as if its
    /// close button had been clicked (for unattended runs over ssh).
    pub drop_output_at: Option<f64>,
    /// Output 1 in macOS "simple" fullscreen (no Space animation), as a show output would be.
    pub fullscreen: bool,
    /// No control window (bench: isolates the cost of the egui window and its present).
    pub no_ui: bool,
}

impl Options {
    /// `<file>... [--outputs N] [--upload write|staging] [--report path] [--log path]`
    pub fn parse(args: &[String]) -> Result<Options> {
        let mut o = Options { files: Vec::new(), outputs: 1, upload: Upload::Write, bench: None, report: None, log: None, drop_output_at: None, fullscreen: false, no_ui: false };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let mut val = || it.next().cloned().ok_or_else(|| anyhow::anyhow!("{a} needs a value"));
            match a.as_str() {
                "--outputs" => o.outputs = val()?.parse()?,
                "--upload" => o.upload = val()?.parse()?,
                "--report" => o.report = Some(PathBuf::from(val()?)),
                "--log" => o.log = Some(PathBuf::from(val()?)),
                "--drop-output-at" => o.drop_output_at = Some(val()?.parse()?),
                "--fullscreen" => o.fullscreen = true,
                "--no-ui" => o.no_ui = true,
                f if f.starts_with("--") => anyhow::bail!("unknown option {f}"),
                f => o.files.push(PathBuf::from(f)),
            }
        }
        anyhow::ensure!(!o.files.is_empty(), "no clips given");
        Ok(o)
    }
}

struct Output {
    // Field order: the surface must go before its window.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    window: Arc<Window>,
    stats: FrameStats,
    last_present: Option<Instant>,
    refresh_ms: f64,
    lost: u64,
}

struct Control {
    renderer: egui_wgpu::Renderer,
    state: egui_winit::State,
    ctx: egui::Context,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    window: Arc<Window>,
}

pub struct App {
    opts: Options,
    gpu: Gpu,
    layers: Vec<Layer>,
    _comp: wgpu::Texture,
    comp_view: wgpu::TextureView,
    comp_blit: Blitter,
    out_blit: Option<(wgpu::TextureFormat, Blitter)>,
    outputs: Vec<Output>,
    control: Option<Control>,
    started: bool,
    clock: Option<Instant>,
    last_frame: Option<Instant>,
    frame_no: u64,
    /// The interval after a GPU-sampled frame includes our own stall: kept out of the stats.
    skip_interval: bool,
    pub excluded: u64,
    reset_done: bool,
    pub frames: FrameStats,
    upload: Mean,
    ui: Mean,
    acquire: Mean,
    gpu_time: Mean,
    gpu_out: Mean,
    cpu0: Option<(Duration, Instant)>,
    last_log: Instant,
    pub report: Option<String>,
    pub error: Option<anyhow::Error>,
}

impl App {
    pub fn new(opts: Options) -> Result<App> {
        let gpu = Gpu::new()?;
        let layers = opts.files.iter().map(|f| Layer::open(&gpu, f, opts.upload)).collect::<Result<Vec<_>>>()?;
        let comp = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("composition"),
            size: wgpu::Extent3d { width: COMP_W, height: COMP_H, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COMP_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Ok(App {
            comp_view: comp.create_view(&Default::default()),
            _comp: comp,
            comp_blit: Blitter::new(&gpu, COMP_FORMAT),
            out_blit: None,
            gpu,
            layers,
            opts,
            outputs: Vec::new(),
            control: None,
            started: false,
            clock: None,
            last_frame: None,
            frame_no: 0,
            skip_interval: false,
            excluded: 0,
            reset_done: false,
            frames: FrameStats::default(),
            upload: Mean::default(),
            ui: Mean::default(),
            acquire: Mean::default(),
            gpu_time: Mean::default(),
            gpu_out: Mean::default(),
            cpu0: None,
            last_log: Instant::now(),
            report: None,
            error: None,
        })
    }

    fn surface_config(&self, surface: &wgpu::Surface, window: &Window, prefer: &[wgpu::PresentMode]) -> wgpu::SurfaceConfiguration {
        let caps = surface.get_capabilities(&self.gpu.adapter);
        let size = window.inner_size();
        let format = if caps.formats.contains(&wgpu::TextureFormat::Bgra8Unorm) { wgpu::TextureFormat::Bgra8Unorm } else { caps.formats[0] };
        let present_mode = prefer.iter().copied().find(|m| caps.present_modes.contains(m)).unwrap_or(wgpu::PresentMode::Fifo);
        wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
        }
    }

    fn create_windows(&mut self, el: &ActiveEventLoop) -> Result<()> {
        for i in 0..self.opts.outputs {
            let window = Arc::new(el.create_window(
                Window::default_attributes()
                    .with_title(format!("EVJ M0 output {}", i + 1))
                    // 960×540 pt = 1920×1080 px on a Retina panel: the composition 1:1, like a projector.
                    .with_inner_size(LogicalSize::new(960.0, 540.0))
                    .with_position(LogicalPosition::new(480.0 * i as f64, 25.0 + 320.0 * i as f64)),
            )?);
            if i == 0 && self.opts.fullscreen {
                use winit::platform::macos::WindowExtMacOS;
                window.set_simple_fullscreen(true);
            }
            let surface = self.gpu.instance.create_surface(window.clone())?;
            // Output 1 paces the show with vsync; others must never block it.
            let prefer: &[wgpu::PresentMode] = if i == 0 { &[wgpu::PresentMode::Fifo] } else { &[wgpu::PresentMode::Mailbox, wgpu::PresentMode::Fifo] };
            let config = self.surface_config(&surface, &window, prefer);
            surface.configure(&self.gpu.device, &config);
            let refresh_ms = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).map_or(1000.0 / 60.0, |mhz| 1_000_000.0 / mhz as f64);
            self.outputs.push(Output { surface, config, window, stats: FrameStats::default(), last_present: None, refresh_ms, lost: 0 });
        }
        if self.opts.no_ui {
            return Ok(());
        }
        let window = Arc::new(el.create_window(
            Window::default_attributes()
                .with_title("EVJ M0 control")
                .with_inner_size(LogicalSize::new(460.0, 300.0))
                .with_position(LogicalPosition::new(975.0, 25.0)),
        )?);
        let surface = self.gpu.instance.create_surface(window.clone())?;
        // The UI must not add a second vsync wait to the show loop.
        let config = self.surface_config(&surface, &window, &[wgpu::PresentMode::Immediate, wgpu::PresentMode::Mailbox, wgpu::PresentMode::Fifo]);
        surface.configure(&self.gpu.device, &config);
        let ctx = egui::Context::default();
        let state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &window, Some(window.scale_factor() as f32), None, Some(8192));
        let renderer = egui_wgpu::Renderer::new(&self.gpu.device, config.format, egui_wgpu::RendererOptions::default());
        self.control = Some(Control { renderer, state, ctx, surface, config, window });
        Ok(())
    }

    pub fn stats(&self) -> Stats {
        Stats {
            fps: self.frames.fps(),
            p99_ms: self.frames.percentile(99.0),
            dropped: self.frames.dropped,
            upload_ms: self.upload.get(),
            gpu_ms: (self.gpu_time.count() > 0).then(|| self.gpu_time.get()),
            ui_ms: self.ui.get(),
        }
    }

    fn refresh_ms(&self) -> f64 {
        self.outputs.first().map_or(1000.0 / 60.0, |o| o.refresh_ms)
    }

    /// One iteration of the show loop.
    fn frame(&mut self, el: &ActiveEventLoop) {
        if self.clock.is_none() {
            // Start the clock once every layer has its first frame queued.
            if !self.layers.iter_mut().all(|l| l.primed()) {
                std::thread::sleep(Duration::from_millis(1));
                return;
            }
            self.clock = Some(Instant::now());
        }
        let t = self.clock.unwrap().elapsed().as_secs_f64();
        let now = Instant::now();
        if let Some(prev) = self.last_frame.replace(now) {
            if std::mem::take(&mut self.skip_interval) {
                self.excluded += 1;
            } else {
                self.frames.record((now - prev).as_secs_f64() * 1000.0, self.refresh_ms());
            }
        }
        self.frame_no += 1;
        let d = self.gpu.device.clone();
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });

        // Uploads, then the composition (layer 1 on top, as in EVJ).
        let upload: f64 = self.layers.iter_mut().map(|l| l.prepare(&mut enc, t)).sum();
        self.upload.add(upload);
        self.comp_blit.clear(&mut enc, &self.comp_view);
        for l in self.layers.iter().rev() {
            if let Some(f) = l.frame() {
                self.comp_blit.draw(&mut enc, &self.comp_view, &f.views, f.kind, f.uv_scale, 1.0);
            }
        }

        // Composition goes to the GPU on its own, so its cost can be timed apart from the
        // drawables (whose submit may wait on the display).
        let every = gpu_sample_every();
        let sample_gpu = every > 0 && self.frame_no % every == 0;
        if sample_gpu {
            let _ = d.poll(wgpu::PollType::wait_indefinitely());
        }
        let s0 = Instant::now();
        self.gpu.queue.submit([enc.finish()]);
        if sample_gpu {
            let _ = d.poll(wgpu::PollType::wait_indefinitely());
            self.gpu_time.add(s0.elapsed().as_secs_f64() * 1000.0);
        }
        for l in &mut self.layers {
            l.after_submit();
        }
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("outputs") });

        // Outputs.
        let mut acquire = 0.0;
        let mut presents = Vec::new();
        for (i, o) in self.outputs.iter_mut().enumerate() {
            let a0 = Instant::now();
            let st = o.surface.get_current_texture();
            acquire += a0.elapsed().as_secs_f64() * 1000.0;
            let (tex, suboptimal) = match st {
                wgpu::CurrentSurfaceTexture::Success(t) => (t, false),
                wgpu::CurrentSurfaceTexture::Suboptimal(t) => (t, true),
                wgpu::CurrentSurfaceTexture::Outdated => {
                    reconfigure(&self.gpu, o);
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Lost => {
                    o.lost += 1;
                    match self.gpu.instance.create_surface(o.window.clone()) {
                        Ok(s) => {
                            o.surface = s;
                            reconfigure(&self.gpu, o);
                        }
                        Err(e) => eprintln!("output {}: surface lost and not recreated: {e}", i + 1),
                    }
                    continue;
                }
                _ => continue, // Timeout / Occluded / Validation: skip this output this frame
            };
            if self.out_blit.as_ref().is_none_or(|(f, _)| *f != o.config.format) {
                self.out_blit = Some((o.config.format, Blitter::new(&self.gpu, o.config.format)));
            }
            let view = tex.texture.create_view(&Default::default());
            let blit = &self.out_blit.as_ref().unwrap().1;
            blit.clear(&mut enc, &view);
            blit.draw(&mut enc, &view, &[&self.comp_view], crate::blit::BlitKind::Rgba, [1.0, 1.0], 1.0);
            presents.push((i, tex, suboptimal));
        }
        self.acquire.add(acquire);

        // Control window.
        let ui0 = Instant::now();
        let ui_frame = self.draw_control(&mut enc);
        self.ui.add(ui0.elapsed().as_secs_f64() * 1000.0);

        // Submit; keep decoder frames alive until the GPU is done with them.
        let in_use: Vec<_> = self.layers.iter().filter_map(|l| l.in_use()).collect();
        let s1 = Instant::now();
        self.gpu.queue.submit([enc.finish()]);
        self.gpu.queue.on_submitted_work_done(move || drop(in_use));
        if sample_gpu {
            let _ = d.poll(wgpu::PollType::wait_indefinitely());
            self.gpu_out.add(s1.elapsed().as_secs_f64() * 1000.0);
            self.skip_interval = true;
        }
        for (i, tex, suboptimal) in presents {
            tex.present();
            let o = &mut self.outputs[i];
            let now = Instant::now();
            // The interval that ends now contains this iteration's GPU-sampling wait: leave it out
            // (the next one is a normal frame and counts).
            if let Some(prev) = o.last_present.replace(now)
                && !sample_gpu
            {
                o.stats.record((now - prev).as_secs_f64() * 1000.0, o.refresh_ms);
            }
            if suboptimal {
                reconfigure(&self.gpu, o);
            }
        }
        if let Some(t) = ui_frame {
            t.present();
        }
        let _ = d.poll(wgpu::PollType::Poll);
        self.tick(el, t);
    }

    /// Bench timing, per-second log line.
    fn tick(&mut self, el: &ActiveEventLoop, t: f64) {
        if self.opts.drop_output_at.is_some_and(|d| t > d) && self.outputs.len() > 1 {
            self.opts.drop_output_at = None;
            self.close_output(self.outputs.len() - 1);
            self.log_line(&format!("t={t:.1} output {} released (test hook)\n", self.outputs.len() + 1));
        }
        if !self.reset_done && t > WARMUP {
            self.reset_done = true;
            self.frames.reset();
            self.upload = Mean::default();
            self.ui = Mean::default();
            self.acquire = Mean::default();
            self.gpu_time = Mean::default();
            self.gpu_out = Mean::default();
            for o in &mut self.outputs {
                o.stats.reset();
            }
            for l in &mut self.layers {
                (l.late, l.shown) = (0, 0);
            }
            self.excluded = 0;
            self.cpu0 = Some((process_cpu_time(), Instant::now()));
        }
        if self.last_log.elapsed().as_secs_f64() >= 1.0 {
            self.last_log = Instant::now();
            if self.opts.log.is_some() {
                let s = self.stats();
                let line = format!(
                    "t={t:.1} fps={:.1} p99={:.2} dropped={} upload={:.2} ui={:.2} acquire={:.2} gpu_comp={} gpu_out={:.2} outputs={:?} late={:?}\n",
                    s.fps,
                    s.p99_ms,
                    s.dropped,
                    s.upload_ms,
                    s.ui_ms,
                    self.acquire.get(),
                    s.gpu_ms.map_or("n/a".into(), |g| format!("{g:.2}")),
                    self.gpu_out.get(),
                    self.outputs.iter().map(|o| (o.config.width, o.config.height, o.window.scale_factor())).collect::<Vec<_>>(),
                    self.layers.iter().map(|l| l.late).collect::<Vec<_>>()
                );
                self.log_line(&line);
            }
        }
        if let Some(secs) = self.opts.bench
            && t > secs + WARMUP
        {
            self.report = Some(self.bench_report());
            el.exit();
        }
    }

    fn log_line(&self, line: &str) {
        use std::io::Write;
        if let Some(path) = &self.opts.log
            && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
        {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Releases output `i` (its surface, then its window); the show goes on in the others.
    fn close_output(&mut self, i: usize) {
        self.outputs.remove(i);
    }

    pub fn bench_report(&self) -> String {
        let cpu = self.cpu0.map_or(0.0, |(c0, t0)| {
            // CPU % of the whole machine (all cores), like EVJ / Activity Monitor ÷ cores.
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
            (process_cpu_time() - c0).as_secs_f64() / (t0.elapsed().as_secs_f64() * cores) * 100.0
        });
        let outputs = self
            .outputs
            .iter()
            .map(|o| {
                format!(
                    "{}x{} px, scale {}, {:?}, fps {:.1}, p99 {:.2} ms, dropped {}, surface lost {}",
                    o.config.width,
                    o.config.height,
                    o.window.scale_factor(),
                    o.config.present_mode,
                    o.stats.fps(),
                    o.stats.percentile(99.0),
                    o.stats.dropped,
                    o.lost
                )
            })
            .collect();
        let layers = self
            .layers
            .iter()
            .map(|l| {
                format!(
                    "{} {}x{} @ {:.2} fps, {}, shown {}, late {}{}",
                    l.name,
                    l.width,
                    l.height,
                    l.fps,
                    l.upload_mode().map_or("VideoToolbox NV12".to_string(), |u| format!("HAP {u:?}")),
                    l.shown,
                    l.late,
                    l.error.as_deref().map(|e| format!(", error: {e}")).unwrap_or_default()
                )
            })
            .collect();
        crate::bench::format(
            &crate::bench::Report {
                adapter: self.gpu.adapter.get_info().name,
                secs: self.opts.bench.unwrap_or(0.0),
                stats: self.stats(),
                gpu_out_ms: self.gpu_out.get(),
                cpu,
                upload: self.opts.upload,
                acquire_ms: self.acquire.get(),
                frames: self.frames.total,
                excluded: self.excluded,
                outputs,
                layers,
                warnings: self
                    .outputs
                    .iter()
                    .enumerate()
                    .filter(|(_, o)| o.stats.total == 0)
                    .map(|(i, _)| format!("output {} never presented (display asleep, screen locked or window hidden)", i + 1))
                    .collect(),
            },
            gpu_sample_every(),
        )
    }

    fn draw_control(&mut self, enc: &mut wgpu::CommandEncoder) -> Option<wgpu::SurfaceTexture> {
        let stats = self.stats();
        let acquire = self.acquire.get();
        let outputs: Vec<String> = self
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| {
                format!(
                    "output {}: {}x{} px (scale {}), {:?} — {:.1} fps, p99 {:.1} ms, dropped {}",
                    i + 1,
                    o.config.width,
                    o.config.height,
                    o.window.scale_factor(),
                    o.config.present_mode,
                    o.stats.fps(),
                    o.stats.percentile(99.0),
                    o.stats.dropped
                )
            })
            .collect();
        let layers: Vec<String> = self.layers.iter().map(|l| format!("{} — shown {}, late {}{}", l.name, l.shown, l.late, l.error.as_deref().unwrap_or(""))).collect();
        let c = self.control.as_mut()?;
        let tex = match c.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let size = c.window.inner_size();
                (c.config.width, c.config.height) = (size.width.max(1), size.height.max(1));
                c.surface.configure(&self.gpu.device, &c.config);
                return None;
            }
            _ => return None,
        };
        let input = c.state.take_egui_input(&c.window);
        let out = c.ctx.run_ui(input, |ui| {
            egui::Frame::central_panel(ui.style()).show(ui, |ui| {
                ui.heading("EVJ M0 — Mac / wgpu");
                ui.label(format!(
                    "show: {:.1} fps · p99 {:.1} ms · dropped {} · upload {:.2} ms · ui {:.2} ms · acquire {:.2} ms · gpu {}",
                    stats.fps,
                    stats.p99_ms,
                    stats.dropped,
                    stats.upload_ms,
                    stats.ui_ms,
                    acquire,
                    stats.gpu_ms.map_or("n/a".into(), |g| format!("{g:.2} ms"))
                ));
                ui.separator();
                for o in &outputs {
                    ui.label(o);
                }
                ui.separator();
                for l in &layers {
                    ui.label(l);
                }
            });
        });
        c.state.handle_platform_output(&c.window, out.platform_output);
        let jobs = c.ctx.tessellate(out.shapes, out.pixels_per_point);
        for (id, delta) in &out.textures_delta.set {
            c.renderer.update_texture(&self.gpu.device, &self.gpu.queue, *id, delta);
        }
        let sd = egui_wgpu::ScreenDescriptor { size_in_pixels: [c.config.width, c.config.height], pixels_per_point: out.pixels_per_point };
        let extra = c.renderer.update_buffers(&self.gpu.device, &self.gpu.queue, enc, &jobs, &sd);
        debug_assert!(extra.is_empty());
        let view = tex.texture.create_view(&Default::default());
        {
            let mut pass = enc
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.08, g: 0.08, b: 0.09, a: 1.0 }), store: wgpu::StoreOp::Store },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            c.renderer.render(&mut pass, &jobs, &sd);
        }
        for id in &out.textures_delta.free {
            c.renderer.free_texture(id);
        }
        Some(tex)
    }
}

fn reconfigure(gpu: &Gpu, o: &mut Output) {
    let size = o.window.inner_size();
    (o.config.width, o.config.height) = (size.width.max(1), size.height.max(1));
    o.surface.configure(&gpu.device, &o.config);
}

/// User + system CPU time of this process.
pub fn process_cpu_time() -> Duration {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let tv = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    tv(ru.ru_utime) + tv(ru.ru_stime)
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.started {
            return;
        }
        self.started = true;
        el.set_control_flow(ControlFlow::Poll);
        if let Err(e) = self.create_windows(el) {
            self.error = Some(e);
            el.exit();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(c) = &mut self.control
            && c.window.id() == id
        {
            let _ = c.state.on_window_event(&c.window, &event);
            match event {
                WindowEvent::CloseRequested => el.exit(),
                WindowEvent::Resized(size) => {
                    (c.config.width, c.config.height) = (size.width.max(1), size.height.max(1));
                    c.surface.configure(&self.gpu.device, &c.config);
                }
                _ => {}
            }
            return;
        }
        let Some(i) = self.outputs.iter().position(|o| o.window.id() == id) else { return };
        match event {
            // Closing an output releases it; the show goes on in the others.
            WindowEvent::CloseRequested | WindowEvent::Destroyed => {
                self.close_output(i);
                self.log_line(&format!("output {} closed by its window\n", i + 1));
                if self.control.is_none() && self.outputs.is_empty() {
                    el.exit();
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => reconfigure(&self.gpu, &mut self.outputs[i]),
            WindowEvent::Occluded(hidden) => self.log_line(&format!("output {} occluded: {hidden}\n", i + 1)),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.started && self.error.is_none() {
            self.frame(el);
        }
    }
}
