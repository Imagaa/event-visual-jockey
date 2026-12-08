// Blends a composition-sized layer over the composition (port of crates/evj-render/src/compositor.rs).
struct P {
    mode: u32,
    opacity: f32,
    pad: vec2f,
};

@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var base: texture_2d<f32>;
@group(0) @binding(2) var layer: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) id: u32) -> @builtin(position) vec4f {
    let t = vec2f(f32((id << 1u) & 2u), f32(id & 2u));
    return vec4f(t * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
}

fn blendf(b: vec3f, s: vec3f) -> vec3f {
    switch p.mode {
        case 1u: { return saturate(b + s); }
        case 2u: { return 1.0 - (1.0 - b) * (1.0 - s); }
        case 3u: { return b * s; }
        case 4u: { return mix(2.0 * b * s, 1.0 - 2.0 * (1.0 - b) * (1.0 - s), step(vec3f(0.5), b)); }
        case 5u: { return abs(b - s); }
        case 6u: { return max(b, s); }
        case 7u: { return min(b, s); }
        case 8u: { return saturate(b - s); }
        default: { return s; } // 0 alpha, 9 luma key
    }
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let q = vec2i(pos.xy);
    let b = textureLoad(base, q, 0);
    let s = textureLoad(layer, q, 0);
    var a = s.a * p.opacity;
    if (p.mode == 9u) {
        a *= dot(s.rgb, vec3f(0.2126, 0.7152, 0.0722));
    }
    return vec4f(mix(b.rgb, blendf(b.rgb, s.rgb), a), 1.0);
}
