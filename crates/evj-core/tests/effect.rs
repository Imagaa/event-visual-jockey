use evj_core::effect::{EffectMeta, EffectRef, ParamValue, build_shader, build_wgsl, check_wgsl_names, parse_meta, resolve, wgsl_prelude_lines};
use evj_core::lfo::{Lfo, Wave};

const SRC: &str = r#"/*@evj
{ "name": "Twist", "params": [
    { "name": "amount", "min": 0, "max": 2, "default": 0.5 },
    { "name": "angle", "min": -180, "max": 180, "default": 0 }
] }
*/
float4 effect(float2 uv) { return SRC(uv) * amount; }
"#;

#[test]
fn parses_header() {
    let m = parse_meta(SRC).unwrap();
    assert_eq!(m.name, "Twist");
    assert_eq!(m.params.len(), 2);
    assert_eq!((m.params[1].min, m.params[1].max, m.params[1].default), (-180.0, 180.0, 0.0));
    assert!(!m.feedback);
}

#[test]
fn header_errors_are_clear() {
    assert!(parse_meta("float4 effect(float2 uv) { return 0; }").unwrap_err().to_string().contains("/*@evj"));
    let bad_name = SRC.replace("\"amount\"", "\"2amount\"");
    assert!(parse_meta(&bad_name).unwrap_err().to_string().contains("2amount"));
    let many: Vec<String> = (0..17).map(|i| format!(r#"{{"name":"p{i}","min":0,"max":1,"default":0}}"#)).collect();
    let too_many = format!("/*@evj {{\"name\":\"X\",\"params\":[{}]}} */", many.join(","));
    assert!(parse_meta(&too_many).is_err());
    assert!(parse_meta("/*@evj { not json } */").is_err());
}

#[test]
fn shader_source_maps_params_to_cbuffer() {
    let m = parse_meta(SRC).unwrap();
    let hlsl = build_shader(&m, SRC, "twist.hlsl");
    assert!(hlsl.contains("#define amount evj_p[0].x"));
    assert!(hlsl.contains("#define angle evj_p[0].y"));
    assert!(hlsl.contains("#line 1 \"twist.hlsl\""));
    assert!(hlsl.contains("evj_main"));
}

#[test]
fn resolve_defaults_overrides_and_lfo() {
    let m: EffectMeta = parse_meta(SRC).unwrap();
    let mut e = EffectRef::new("Twist");
    assert_eq!(&resolve(&m, &e, 0.0)[..2], &[0.5, 0.0]);
    e.params.push(ParamValue { name: "angle".into(), value: 999.0, lfo: None });
    assert_eq!(resolve(&m, &e, 0.0)[1], 180.0, "clamped to range");
    e.params[0] = ParamValue { name: "angle".into(), value: 0.0, lfo: Some(Lfo { wave: Wave::Saw, beats: 1.0, min: 0.0, max: 1.0 }) };
    assert!((resolve(&m, &e, 0.25)[1] - (-90.0)).abs() < 1e-3, "LFO spans the param range");
}

#[test]
fn swizzle_like_param_names_are_rejected() {
    for bad in ["x", "y", "xy", "rgba", "w"] {
        let src = SRC.replace("\"angle\"", &format!("\"{bad}\""));
        let err = parse_meta(&src).unwrap_err().to_string();
        assert!(err.contains(bad) && err.contains("swizzle"), "{bad}: {err}");
    }
    assert!(parse_meta(&SRC.replace("\"angle\"", "\"offset_x\"")).is_ok());
}

#[test]
fn transitions_mix_in_premultiplied_alpha() {
    let src = r#"/*@evj { "name": "X", "kind": "transition" } */ float4 effect(float2 uv) { return lerp(SRC(uv), DST(uv), PROGRESS); }"#;
    let hlsl = build_shader(&parse_meta(src).unwrap(), src, "x.hlsl");
    assert!(hlsl.contains("c.rgb * c.a"), "inputs premultiplied");
    assert!(hlsl.contains("r.rgb / r.a"), "output back to straight alpha");
    let fx = build_shader(&parse_meta(SRC).unwrap(), SRC, "t.hlsl");
    assert!(!fx.contains("r.rgb / r.a"), "effects stay straight");
}

const WGSL: &str = r#"/*@evj
{ "name": "Six", "params": [
    { "name": "amount", "min": 0, "max": 1, "default": 0.5 },
    { "name": "b2", "min": 0, "max": 1, "default": 0 },
    { "name": "c3", "min": 0, "max": 1, "default": 0 },
    { "name": "d4", "min": 0, "max": 1, "default": 0 },
    { "name": "e5", "min": 0, "max": 1, "default": 0 },
    { "name": "sixth", "min": 0, "max": 1, "default": 0 }
] }
*/
fn effect(uv: vec2f) -> vec4f { return SRC(uv) * amount * sixth; }
"#;

#[test]
fn wgsl_declares_every_param_in_order() {
    let m = parse_meta(WGSL).unwrap();
    let w = build_wgsl(&m, WGSL);
    assert!(w.contains("var<private> amount: f32;"), "{w}");
    assert!(w.contains("amount = evj.p[0].x;"), "{w}");
    assert!(w.contains("b2 = evj.p[0].y;") && w.contains("d4 = evj.p[0].w;"), "{w}");
    assert!(w.contains("var<private> sixth: f32;") && w.contains("sixth = evj.p[1].y;"), "{w}");
    assert!(w.contains("@fragment") && w.contains("fn evj_main("), "{w}");
    assert!(w.contains("@group(0) @binding(0) var<uniform> evj: EvjFx;"), "{w}");
    // Sampling that is safe in non-uniform control flow (no implicit derivatives).
    assert!(w.contains("textureSampleLevel(evj_src, evj_samp, uv, 0.0)") && !w.contains("textureSample("), "{w}");
    assert!(w.contains("fn PREV(") && !w.contains("fn DST("), "{w}");
}

#[test]
fn wgsl_prelude_line_count_matches() {
    for src in [WGSL, SRC] {
        let m = parse_meta(src).unwrap();
        let w = build_wgsl(&m, src);
        let n = wgsl_prelude_lines(&m);
        let lines: Vec<&str> = w.lines().collect();
        assert_eq!(lines[n], src.lines().next().unwrap(), "line {} of the shader is line 1 of the file", n + 1);
        let last = src.lines().count() - 1;
        assert_eq!(lines[n + last], src.lines().last().unwrap());
    }
}

#[test]
fn transition_wgsl_uses_dst_and_premultiplies() {
    let src = r#"/*@evj { "name": "X", "kind": "transition" } */ fn effect(uv: vec2f) -> vec4f { return mix(SRC(uv), DST(uv), PROGRESS); }"#;
    let w = build_wgsl(&parse_meta(src).unwrap(), src);
    assert!(w.contains("fn DST(") && !w.contains("fn PREV("), "{w}");
    assert!(w.contains("c.rgb * c.a"), "inputs premultiplied: {w}");
    assert!(w.contains("r.rgb / r.a"), "output back to straight alpha: {w}");
    let fx = build_wgsl(&parse_meta(WGSL).unwrap(), WGSL);
    assert!(!fx.contains("r.rgb / r.a"), "effects stay straight");
}

#[test]
fn wgsl_reserved_param_names_are_refused() {
    for bad in ["loop", "PROGRESS", "evj_x", "TIME", "PI", "SRC", "DST", "PREV", "effect", "struct", "f32", "vec4f", "_", "__x", "saturate", "pos", "uv"] {
        let src = SRC.replace("\"angle\"", &format!("\"{bad}\""));
        let Ok(meta) = parse_meta(&src) else { continue }; // refused by the shared rules already
        let err = check_wgsl_names(&meta).expect_err(bad).to_string();
        assert!(err.contains(&format!("'{bad}'")), "{bad}: {err}");
    }
    for ok in ["offset_x", "loops", "time", "progress", "evjx", "source"] {
        let meta = parse_meta(&SRC.replace("\"angle\"", &format!("\"{ok}\""))).unwrap();
        assert!(check_wgsl_names(&meta).is_ok(), "{ok}");
    }
}

#[test]
fn hlsl_effects_keep_their_parameter_names() {
    // EVJ v0.2 (HLSL) loads these today: the WGSL-only rules must not refuse them there.
    for name in ["filter", "target", "type", "smooth", "active", "mod", "layout", "loop"] {
        assert!(parse_meta(&SRC.replace("\"angle\"", &format!("\"{name}\""))).is_ok(), "{name}");
    }
}
