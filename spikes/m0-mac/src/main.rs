//! M0 spike: EVJ on wgpu/Metal. See README.md.
mod app;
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

use anyhow::{Result, bail};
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
        _ => bail!("usage: evj-m0-mac probe | play <file>... [--outputs N] [--upload write|staging] [--log path]"),
    }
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
