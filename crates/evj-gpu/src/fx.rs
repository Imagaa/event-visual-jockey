//! Runs effect / transition fragment shaders (built by `evj_core::effect::build_wgsl`).
//!
//! A shader is checked by naga before wgpu sees it, so a mistake in a user's `.wgsl` file comes
//! back as `Err("file.wgsl:LINE:COL: message")` with the file's own line numbers, and never
//! reaches wgpu as a validation error (which would panic by default).
use crate::pipeline::{self, FixedBlend};
use crate::{Gpu, RenderTarget, Texture, UniformRing, read_rgba};
use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;
use std::sync::Mutex;

/// The uniform block: time, beat, width, height, progress, blend opacity, pad ×2, p[16]
/// (the D3D11 cbuffer layout).
const PARAMS: u64 = 96;
/// First line of the entry point `build_wgsl` appends after the file.
const ENTRY_MARKER: &str = "// EVJ entry point (generated)";

type Key = (wgpu::TextureFormat, Option<FixedBlend>);

/// Deepest `(`/`[`/`{` nesting a shader may have; real effects stay far below.
const MAX_NESTING: usize = 48;

/// First line (1-based) where bracket nesting goes past `max`, and the depth reached there.
fn too_deep(src: &str, max: usize) -> Option<(usize, usize)> {
    let (mut depth, mut line) = (0usize, 1usize);
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => line += 1,
            // Comments may hold anything.
            '/' if chars.peek() == Some(&'/') => {
                for d in chars.by_ref() {
                    if d == '\n' {
                        line += 1;
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for d in chars.by_ref() {
                    if d == '\n' {
                        line += 1;
                    }
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
            }
            '(' | '[' | '{' => {
                depth += 1;
                if depth > max {
                    return Some((line, depth));
                }
            }
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

pub struct FxProgram {
    vs: wgpu::ShaderModule,
    fs: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    /// One pipeline per target format and blend, made on first use.
    pipelines: Mutex<HashMap<Key, wgpu::RenderPipeline>>,
}

/// Where a naga error points, in the user's terms; true when it is in the generated entry point
/// (the file's `effect` is missing or has the wrong signature).
fn place(wgsl: &str, prelude_lines: usize, file: &str, loc: Option<naga::SourceLocation>) -> (String, bool) {
    let Some(loc) = loc else { return (file.to_string(), false) };
    let line = loc.line_number as usize;
    let entry = wgsl.lines().position(|l| l == ENTRY_MARKER).map(|i| i + 1);
    if line <= prelude_lines {
        (format!("{file}: prelude:{line}:{}", loc.line_position), false)
    } else if entry.is_some_and(|e| line >= e) {
        (format!("{file}: in EVJ's generated evj_main"), true)
    } else {
        (format!("{file}:{}:{}", line - prelude_lines, loc.line_position), false)
    }
}

/// Parses and validates with naga: (location, message) of the first problem.
fn naga_check(wgsl: &str) -> std::result::Result<(), (Option<naga::SourceLocation>, String)> {
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| {
        let mut msg = e.message().to_string();
        if let Some((_, label)) = e.labels().next().filter(|(_, l)| !l.is_empty() && *l != msg) {
            msg += &format!(" ({label})");
        }
        (e.location(wgsl), msg)
    })?;
    let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::default());
    validator.validate(&module).map_err(|e| {
        let mut msg = e.as_inner().to_string();
        let mut source = std::error::Error::source(e.as_inner());
        while let Some(s) = source {
            msg += &format!(": {s}");
            source = s.source();
        }
        // The narrowest span is the expression or statement at fault (wider ones are the function).
        let best = e.spans().filter(|(s, _)| s.is_defined()).min_by_key(|(s, _)| s.to_range().map_or(usize::MAX, |r| r.len()));
        if let Some((_, label)) = best.filter(|(_, l)| !l.is_empty()) {
            msg += &format!(" ({label})");
        }
        (best.map(|(s, _)| s.location(wgsl)), msg)
    })?;
    Ok(())
}

/// Runs `f` with wgpu validation and internal errors captured instead of panicking.
fn scoped<T>(gpu: &Gpu, f: impl FnOnce() -> T) -> Result<T> {
    let validation = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = gpu.device.push_error_scope(wgpu::ErrorFilter::Internal);
    let out = f();
    let internal = pollster::block_on(internal.pop());
    let validation = pollster::block_on(validation.pop());
    match validation.or(internal) {
        Some(e) => Err(anyhow!("{e}")),
        None => Ok(out),
    }
}

impl FxProgram {
    /// Compiles a full effect source (`build_wgsl` output). `prelude_lines`:
    /// `wgsl_prelude_lines(meta)`, to report errors at the file's own line numbers.
    pub fn compile(gpu: &Gpu, wgsl: &str, prelude_lines: usize, file_name: &str) -> Result<FxProgram> {
        // naga parses recursively: absurd nesting would overflow the stack and end the app
        // (and the library loads at start-up). Refuse it before parsing.
        if let Some((line, depth)) = too_deep(wgsl, MAX_NESTING) {
            let user_line = line.saturating_sub(prelude_lines);
            bail!("{file_name}:{user_line}: brackets nest {depth} levels deep (at most {MAX_NESTING})");
        }
        if let Err((loc, msg)) = naga_check(wgsl) {
            let (at, generated) = place(wgsl, prelude_lines, file_name, loc);
            let hint = if generated { " — the file must define fn effect(uv: vec2f) -> vec4f" } else { "" };
            bail!("{at}: {msg}{hint}");
        }
        let fs = scoped(gpu, || {
            gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(file_name), source: wgpu::ShaderSource::Wgsl(wgsl.into()) })
        })
        .map_err(|e| anyhow!("{file_name}: {e}"))?;
        let vs = pipeline::module(gpu, "evj fx vs", include_str!("shaders/fx_vs.wgsl"))?;
        let layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("evj fx"),
            entries: &[
                UniformRing::layout_entry(0, wgpu::ShaderStages::FRAGMENT, PARAMS),
                pipeline::texture_entry(1),
                pipeline::texture_entry(2),
                pipeline::sampler_entry(3),
            ],
        });
        let pipeline_layout = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("evj fx"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let program = FxProgram { vs, fs, layout, pipeline_layout, pipelines: Mutex::new(HashMap::new()) };
        // The plain pipeline now: the backend compiler (Metal / DXC) runs here, and its errors too.
        program.pipeline(gpu, crate::TARGET_FORMAT, None).map_err(|e| anyhow!("{file_name}: {e}"))?;
        Ok(program)
    }

    fn pipeline(&self, gpu: &Gpu, format: wgpu::TextureFormat, blend: Option<FixedBlend>) -> Result<wgpu::RenderPipeline> {
        let mut cache = self.pipelines.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(p) = cache.get(&(format, blend)) {
            return Ok(p.clone());
        }
        let p = scoped(gpu, || pipeline::render_pipeline(gpu, "evj fx", &self.pipeline_layout, (&self.vs, "vs"), (&self.fs, "evj_main"), format, blend))?;
        cache.insert((format, blend), p.clone());
        Ok(p)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FxParams {
    pub time: f32,
    pub beat: f32,
    /// Transitions: 0 = all source, 1 = all destination.
    pub progress: f32,
    pub values: [f32; 16],
}

/// Ping-pongs between two targets so a chain of passes never reads what it writes.
pub struct FxRunner {
    pub width: u32,
    pub height: u32,
    targets: [RenderTarget; 2],
    next: usize,
    ring: UniformRing,
    sampler: wgpu::Sampler,
}

impl FxRunner {
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Result<FxRunner> {
        Ok(FxRunner {
            width,
            height,
            targets: [RenderTarget::new(gpu, width, height)?, RenderTarget::new(gpu, width, height)?],
            next: 0,
            ring: UniformRing::new(gpu, 64),
            sampler: pipeline::sampler(gpu),
        })
    }

    /// Start of a frame: uniform slots are reused (the previous frame's encoder must have been submitted).
    pub fn begin_frame(&mut self) {
        self.ring.reset();
    }

    /// One pass of `program` over `input` (`second` = previous output for feedback, or the
    /// destination for transitions; None = `input`). The result stays valid until the pass after next.
    pub fn pass(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, program: &FxProgram, input: &Texture, second: Option<&Texture>, p: &FxParams) -> Texture {
        let out = self.targets[self.next].as_texture();
        self.next = 1 - self.next;
        self.run(gpu, enc, program, input, second, p, &out.view, None, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
        out
    }

    /// The pass drawn into another target (e.g. a layer tap), plain output, over what is there.
    #[allow(clippy::too_many_arguments)]
    pub fn pass_to(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, program: &FxProgram, input: &Texture, second: Option<&Texture>, p: &FxParams, target: &wgpu::TextureView) {
        self.run(gpu, enc, program, input, second, p, target, None, wgpu::LoadOp::Load);
    }

    /// The pass drawn straight onto `target` with a fixed-function blend (premultiplied output ×
    /// `opacity`, see `build_wgsl`). Used for a layer's last pass onto the composition.
    #[allow(clippy::too_many_arguments)]
    pub fn pass_blend(
        &mut self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        program: &FxProgram,
        input: &Texture,
        second: Option<&Texture>,
        p: &FxParams,
        target: &wgpu::TextureView,
        blend: FixedBlend,
        opacity: f32,
    ) {
        self.run(gpu, enc, program, input, second, p, target, Some((blend, opacity)), wgpu::LoadOp::Load);
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        program: &FxProgram,
        input: &Texture,
        second: Option<&Texture>,
        p: &FxParams,
        target: &wgpu::TextureView,
        blend: Option<(FixedBlend, f32)>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let tt = target.texture();
        // Reading the target in the same pass is a wgpu validation error (D3D11 unbound the input).
        if *tt == input.tex || second.is_some_and(|s| s.tex == *tt) {
            return;
        }
        // Only fails for a format the effect cannot render to (programming error): draw nothing.
        let Ok(pipeline) = program.pipeline(gpu, tt.format(), blend.map(|(b, _)| b)) else { return };
        let mut cb = [0f32; 24];
        cb[..4].copy_from_slice(&[p.time, p.beat, self.width as f32, self.height as f32]);
        cb[4] = p.progress;
        // evj.blend: > 0 = premultiplied output scaled by this opacity (fixed-function blend)
        cb[5] = blend.map_or(0.0, |(_, o)| o.max(1e-6));
        cb[8..].copy_from_slice(&p.values);
        let offset = self.ring.push(gpu, bytemuck::cast_slice(&cb));
        let second = second.unwrap_or(input);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("evj fx"),
            layout: &program.layout,
            entries: &[
                self.ring.entry(0, PARAMS),
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&input.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&second.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        let mut pass = pipeline::begin_pass(enc, "evj fx", target, load);
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[offset]);
        pass.set_viewport(0.0, 0.0, self.width.min(tt.width()) as f32, self.height.min(tt.height()) as f32, 0.0, 1.0);
        pass.draw(0..3, 0..1);
    }

    /// Keeps `out` as next frame's `PREV` for a feedback effect (same size and format; otherwise nothing).
    pub fn keep(&self, enc: &mut wgpu::CommandEncoder, out: &Texture, history: &RenderTarget) {
        if out.tex.size() != history.tex.size() || out.tex.format() != history.tex.format() || out.tex == history.tex {
            return;
        }
        enc.copy_texture_to_texture(out.tex.as_image_copy(), history.tex.as_image_copy(), out.tex.size());
    }

    /// Tight RGBA8 copy of a pass result (submit the encoder first).
    pub fn readback(&self, gpu: &Gpu, tex: &Texture) -> Result<Vec<u8>> {
        read_rgba(gpu, &tex.tex)
    }
}
