//! Effect (and transition) shaders: an HLSL file with a JSON header, e.g.
//!
//! ```text
//! /*@evj { "name": "Invert", "params": [ { "name": "amount", "min": 0, "max": 1, "default": 1 } ] } */
//! float4 effect(float2 uv) { float4 c = SRC(uv); return float4(lerp(c.rgb, 1 - c.rgb, amount), c.a); }
//! ```
//!
//! Parameters are usable by name; `SRC(uv)`, `PREV(uv)` (feedback), `TIME`, `BEAT`, `RESOLUTION` come from the prelude.
//!
//! The same header works for WGSL (`fn effect(uv: vec2f) -> vec4f { ... }`, [`build_wgsl`]), the
//! shader language of the wgpu engine (`evj-gpu`).
use crate::lfo::Lfo;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub const MAX_PARAMS: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamDef {
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Effect,
    /// Two inputs (`SRC` = from, `DST(uv)` = to) and `PROGRESS` 0..1.
    Transition,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectMeta {
    pub name: String,
    #[serde(default)]
    pub params: Vec<ParamDef>,
    /// Needs its own previous output (`PREV(uv)`).
    #[serde(default)]
    pub feedback: bool,
    #[serde(default)]
    pub kind: Kind,
    /// Used internally (e.g. the presenter pointer): not offered in the effect lists.
    #[serde(default)]
    pub hidden: bool,
}

/// A parameter value stored in the project (by name, so effects can gain parameters later).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamValue {
    pub name: String,
    pub value: f64,
    #[serde(default)]
    pub lfo: Option<Lfo>,
}

/// An effect in a clip / layer / composition chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct EffectRef {
    pub name: String,
    pub bypass: bool,
    pub params: Vec<ParamValue>,
}

impl EffectRef {
    pub fn new(name: &str) -> EffectRef {
        EffectRef { name: name.to_string(), bypass: false, params: Vec::new() }
    }

    pub fn param_mut(&mut self, name: &str, default: f64) -> &mut ParamValue {
        if let Some(i) = self.params.iter().position(|p| p.name == name) {
            return &mut self.params[i];
        }
        self.params.push(ParamValue { name: name.to_string(), value: default, lfo: None });
        self.params.last_mut().expect("just pushed")
    }
}

/// `x`, `xy`, `rgba`... would be rewritten inside every swizzle by the parameter `#define`.
fn is_swizzle(s: &str) -> bool {
    s.len() <= 4 && (s.chars().all(|c| "xyzw".contains(c)) || s.chars().all(|c| "rgba".contains(c)))
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_alphabetic() || f == '_') && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

pub fn parse_meta(src: &str) -> Result<EffectMeta> {
    let body = src.trim_start().strip_prefix("/*@evj").context("effect file must start with a /*@evj { ... } */ header")?;
    let end = body.find("*/").context("unterminated /*@evj header")?;
    let meta: EffectMeta = serde_json::from_str(&body[..end]).context("invalid JSON in /*@evj header")?;
    ensure!(!meta.name.trim().is_empty(), "effect name is empty");
    ensure!(meta.params.len() <= MAX_PARAMS, "at most {MAX_PARAMS} parameters");
    for p in &meta.params {
        if !is_ident(&p.name) {
            bail!("parameter name '{}' is not a valid identifier", p.name);
        }
        if is_swizzle(&p.name) {
            bail!("parameter name '{}' clashes with HLSL swizzles (.x/.rgba) — use e.g. '{}_pos'", p.name, p.name);
        }
        ensure!(p.min <= p.max, "parameter '{}': min > max", p.name);
    }
    Ok(meta)
}

/// WGSL-only rules for parameter names (keywords, built-ins, EVJ's own names): checked before a
/// `.wgsl` effect is compiled. HLSL effects (EVJ v0.2) are not affected.
pub fn check_wgsl_names(meta: &EffectMeta) -> Result<()> {
    for p in &meta.params {
        if let Some(why) = wgsl_name_clash(&p.name) {
            bail!("parameter name '{}' {why} — use e.g. '{}_amount'", p.name, p.name.trim_start_matches('_'));
        }
    }
    Ok(())
}

const PRELUDE: &str = r#"
cbuffer EvjFx : register(b0) { float evj_time; float evj_beat; float2 evj_resolution; float evj_progress; float3 evj_pad; float4 evj_p[4]; };
Texture2D evj_src : register(t0);
Texture2D evj_prev : register(t1);
SamplerState evj_samp : register(s0);
#define TIME evj_time
#define BEAT evj_beat
#define RESOLUTION evj_resolution
#define PROGRESS evj_progress
static const float PI = 3.14159265359;
"#;

const EFFECT_IO: &str = r#"
float4 SRC(float2 uv) { return evj_src.Sample(evj_samp, uv); }
float4 PREV(float2 uv) { return evj_prev.Sample(evj_samp, uv); }
"#;

// Transitions mix premultiplied colours (so fading to transparent does not darken) and
// hand straight alpha back to the compositor.
const TRANSITION_IO: &str = r#"
float4 evj_pm(float4 c) { return float4(c.rgb * c.a, c.a); }
float4 SRC(float2 uv) { float4 c = evj_src.Sample(evj_samp, uv); return evj_pm(c); }
float4 DST(float2 uv) { float4 c = evj_prev.Sample(evj_samp, uv); return evj_pm(c); }
"#;

/// Full HLSL: prelude + parameter defines + the file (errors keep the file's own line numbers).
pub fn build_shader(meta: &EffectMeta, src: &str, file_name: &str) -> String {
    let mut s = String::from(PRELUDE);
    s += if meta.kind == Kind::Transition { TRANSITION_IO } else { EFFECT_IO };
    for (i, p) in meta.params.iter().enumerate() {
        s += &format!("#define {} evj_p[{}].{}\n", p.name, i / 4, ["x", "y", "z", "w"][i % 4]);
    }
    s += &format!("#line 1 \"{}\"\n", file_name.replace('"', ""));
    s += src;
    s += match meta.kind {
        // evj_pad.x > 0: the pass is drawn straight onto the composition with a fixed-function
        // blend — hand back premultiplied colour scaled by that opacity.
        Kind::Effect => "\nfloat4 evj_main(float4 pos : SV_Position, float2 uv : TEXCOORD0) : SV_Target { float4 c = effect(uv); if (evj_pad.x > 0) { float a = saturate(c.a) * evj_pad.x; return float4(saturate(c.rgb) * a, a); } return c; }\n",
        Kind::Transition => "\nfloat4 evj_main(float4 pos : SV_Position, float2 uv : TEXCOORD0) : SV_Target { float4 r = effect(uv); if (evj_pad.x > 0) return saturate(r) * evj_pad.x; return r.a > 1e-5 ? float4(saturate(r.rgb / r.a), r.a) : 0; }\n",
    };
    s
}

/// WGSL keywords and reserved words (WGSL spec §15), the predeclared types, and the builtins EVJ's
/// generated code calls: a parameter becomes a module-scope `var<private>` of that name.
const WGSL_RESERVED: &[&str] = &[
    // keywords
    "alias", "break", "case", "const", "const_assert", "continue", "continuing", "default", "diagnostic", "discard", "else",
    "enable", "false", "fn", "for", "if", "let", "loop", "override", "requires", "return", "struct", "switch", "true", "var",
    "while",
    // reserved words
    "NULL", "Self", "abstract", "active", "alignas", "alignof", "as", "asm", "asm_fragment", "async", "attribute", "auto",
    "await", "become", "cast", "catch", "class", "co_await", "co_return", "co_yield", "coherent", "column_major", "common",
    "compile", "compile_fragment", "concept", "const_cast", "consteval", "constexpr", "constinit", "crate", "debugger",
    "decltype", "delete", "demote", "demote_to_helper", "do", "dynamic_cast", "enum", "explicit", "export", "extends",
    "extern", "external", "fallthrough", "filter", "final", "finally", "friend", "from", "fxgroup", "get", "goto",
    "groupshared", "highp", "impl", "implements", "import", "inline", "instanceof", "interface", "layout", "lowp", "macro",
    "macro_rules", "match", "mediump", "meta", "mod", "module", "move", "mut", "mutable", "namespace", "new", "nil",
    "noexcept", "noinline", "nointerpolation", "non_coherent", "noncoherent", "noperspective", "null", "nullptr", "of",
    "operator", "package", "packoffset", "partition", "pass", "patch", "pixelfragment", "precise", "precision", "premerge",
    "priv", "protected", "pub", "public", "readonly", "ref", "regardless", "register", "reinterpret_cast", "require",
    "resource", "restrict", "self", "set", "shared", "sizeof", "smooth", "snorm", "static", "static_assert", "static_cast",
    "std", "subroutine", "super", "target", "template", "this", "thread_local", "throw", "trait", "try", "type", "typedef",
    "typeid", "typename", "typeof", "union", "unless", "unorm", "unsafe", "unsized", "use", "using", "varying", "virtual",
    "volatile", "wgsl", "where", "with", "writeonly", "yield",
    // predeclared types
    "bool", "f16", "f32", "i32", "u32", "vec2", "vec3", "vec4", "vec2f", "vec3f", "vec4f", "vec2i", "vec3i", "vec4i",
    "vec2u", "vec3u", "vec4u", "vec2h", "vec3h", "vec4h", "mat2x2", "mat2x3", "mat2x4", "mat3x2", "mat3x3", "mat3x4",
    "mat4x2", "mat4x3", "mat4x4", "mat2x2f", "mat3x3f", "mat4x4f", "array", "atomic", "ptr", "sampler", "sampler_comparison",
    "texture_2d",
    // builtins the generated code calls
    "saturate", "textureSampleLevel",
];

/// Names EVJ's WGSL prelude defines.
const EVJ_NAMES: &[&str] = &["TIME", "BEAT", "RESOLUTION", "PROGRESS", "PI", "SRC", "DST", "PREV", "effect", "EvjFx", "pos", "uv"];

/// Why `name` cannot be a parameter in a WGSL effect, if it cannot.
fn wgsl_name_clash(name: &str) -> Option<String> {
    if name == "_" || name.starts_with("__") {
        return Some("is not allowed in WGSL (a single '_' or a leading '__')".into());
    }
    if WGSL_RESERVED.contains(&name) {
        return Some("is a reserved word in WGSL".into());
    }
    if EVJ_NAMES.contains(&name) || name == "evj" || name.starts_with("evj_") {
        return Some("clashes with a name EVJ's shader prelude defines".into());
    }
    None
}

const WGSL_PRELUDE: &str = "// EVJ effect prelude (generated): uniforms, inputs and parameters.
struct EvjFx { time: f32, beat: f32, resolution: vec2f, progress: f32, blend: f32, pad: vec2f, p: array<vec4f, 4> }
@group(0) @binding(0) var<uniform> evj: EvjFx;
@group(0) @binding(1) var evj_src: texture_2d<f32>;
@group(0) @binding(2) var evj_prev: texture_2d<f32>;
@group(0) @binding(3) var evj_samp: sampler;
var<private> TIME: f32;
var<private> BEAT: f32;
var<private> RESOLUTION: vec2f;
var<private> PROGRESS: f32;
const PI: f32 = 3.14159265359;
";

// Explicit level 0: sampling is allowed anywhere, also inside non-uniform branches.
const WGSL_EFFECT_IO: &str = "fn SRC(uv: vec2f) -> vec4f { return textureSampleLevel(evj_src, evj_samp, uv, 0.0); }
fn PREV(uv: vec2f) -> vec4f { return textureSampleLevel(evj_prev, evj_samp, uv, 0.0); }
";

// Transitions mix premultiplied colours (so fading to transparent does not darken) and
// hand straight alpha back to the compositor.
const WGSL_TRANSITION_IO: &str = "fn evj_pm(c: vec4f) -> vec4f { return vec4f(c.rgb * c.a, c.a); }
fn SRC(uv: vec2f) -> vec4f { let c = textureSampleLevel(evj_src, evj_samp, uv, 0.0); return evj_pm(c); }
fn DST(uv: vec2f) -> vec4f { let c = textureSampleLevel(evj_prev, evj_samp, uv, 0.0); return evj_pm(c); }
";

fn wgsl_prelude(meta: &EffectMeta) -> String {
    let mut s = String::from(WGSL_PRELUDE);
    s += if meta.kind == Kind::Transition { WGSL_TRANSITION_IO } else { WGSL_EFFECT_IO };
    for p in &meta.params {
        s += &format!("var<private> {}: f32;\n", p.name);
    }
    s
}

/// Lines before the file's first line in [`build_wgsl`]'s output (to map error line numbers back).
pub fn wgsl_prelude_lines(meta: &EffectMeta) -> usize {
    wgsl_prelude(meta).matches('\n').count()
}

/// Full WGSL: prelude + the file + the `evj_main` fragment entry point. Same uniform layout as
/// [`build_shader`]'s cbuffer (96 bytes: time, beat, resolution, progress, blend opacity, pad, p[4]).
pub fn build_wgsl(meta: &EffectMeta, src: &str) -> String {
    let mut s = wgsl_prelude(meta);
    s += src;
    s += "\n// EVJ entry point (generated)\n@fragment\nfn evj_main(@builtin(position) pos: vec4f, @location(0) uv: vec2f) -> @location(0) vec4f {\n";
    s += "    TIME = evj.time;\n    BEAT = evj.beat;\n    RESOLUTION = evj.resolution;\n    PROGRESS = evj.progress;\n";
    for (i, p) in meta.params.iter().enumerate() {
        s += &format!("    {} = evj.p[{}].{};\n", p.name, i / 4, ["x", "y", "z", "w"][i % 4]);
    }
    s += match meta.kind {
        // evj.blend > 0: the pass is drawn straight onto the composition with a fixed-function
        // blend — hand back premultiplied colour scaled by that opacity.
        Kind::Effect => "    let c = effect(uv);\n    if (evj.blend > 0.0) {\n        let a = saturate(c.a) * evj.blend;\n        return vec4f(saturate(c.rgb) * a, a);\n    }\n    return c;\n}\n",
        Kind::Transition => "    let r = effect(uv);\n    if (evj.blend > 0.0) {\n        return saturate(r) * evj.blend;\n    }\n    if (r.a > 1e-5) {\n        return vec4f(saturate(r.rgb / r.a), r.a);\n    }\n    return vec4f(0.0);\n}\n",
    };
    s
}

/// Parameter values for the shader at `beat`: defaults, overridden by stored values or LFOs, clamped.
pub fn resolve(meta: &EffectMeta, e: &EffectRef, beat: f64) -> [f32; MAX_PARAMS] {
    let mut out = [0.0; MAX_PARAMS];
    for (i, d) in meta.params.iter().enumerate() {
        let v = match e.params.iter().find(|p| p.name == d.name) {
            Some(ParamValue { lfo: Some(l), .. }) => d.min as f64 + (d.max - d.min) as f64 * l.value(beat),
            Some(p) => p.value,
            None => d.default as f64,
        };
        out[i] = (v as f32).clamp(d.min, d.max);
    }
    out
}
