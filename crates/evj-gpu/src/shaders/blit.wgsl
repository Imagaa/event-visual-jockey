// Blit with EVJ's colour conversions (port of the HLSL in crates/evj-render/src/blit.rs).
// `blend` > 0: premultiplied output scaled by that opacity (drawn with a fixed-function blend).
struct P {
    uv_scale: vec2f,
    bt709: f32,
    blend: f32,
    // Part of the source to show (x, y, w, h in 0..1): samples stay half a texel inside it.
    crop: vec4f,
    // The same, narrowed to the part of the viewport that lies inside the target.
    vcrop: vec4f,
};

@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var src_uv: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs(@builtin(vertex_index) id: u32) -> V {
    let t = vec2f(f32((id << 1u) & 2u), f32(id & 2u));
    var o: V;
    o.pos = vec4f(t * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    o.uv = (p.vcrop.xy + t * p.vcrop.zw) * p.uv_scale;
    return o;
}

fn fin(c: vec4f) -> vec4f {
    if (p.blend > 0.0) {
        let a = saturate(c.a) * p.blend;
        return vec4f(saturate(c.rgb) * a, a);
    }
    return c;
}

// Samples stay half a texel inside the crop, so slices never bleed neighbouring pixels and BC
// padding never shows.
fn inside(uv: vec2f, tex: texture_2d<f32>) -> vec2f {
    let hp = 0.5 / vec2f(textureDimensions(tex));
    let lo = p.crop.xy * p.uv_scale + hp;
    let hi = (p.crop.xy + p.crop.zw) * p.uv_scale - hp;
    return clamp(uv, lo, max(lo, hi));
}

@fragment
fn fs_rgba(i: V) -> @location(0) vec4f {
    return fin(textureSample(src, samp, inside(i.uv, src)));
}

// HAP Q: scaled YCoCg in BC3 (reference: Vidvox ScaledCoCgYToRGBA.frag)
@fragment
fn fs_ycocg(i: V) -> @location(0) vec4f {
    let c = textureSample(src, samp, inside(i.uv, src)) - vec4f(0.50196078431373, 0.50196078431373, 0.0, 0.0);
    let scale = c.z * (255.0 / 8.0) + 1.0;
    let co = c.x / scale;
    let cg = c.y / scale;
    let y = c.w;
    return fin(vec4f(y + co - cg, y + cg, y - co - cg, 1.0));
}

// NV12, limited range, BT.709 or BT.601
@fragment
fn fs_nv12(i: V) -> @location(0) vec4f {
    let y = (textureSample(src, samp, inside(i.uv, src)).r - 16.0 / 255.0) * (255.0 / 219.0);
    let c = (textureSample(src_uv, samp, inside(i.uv, src_uv)).rg - 128.0 / 255.0) * (255.0 / 224.0);
    var rgb: vec3f;
    if (p.bt709 > 0.5) {
        rgb = vec3f(y + 1.5748 * c.y, y - 0.1873 * c.x - 0.4681 * c.y, y + 1.8556 * c.x);
    } else {
        rgb = vec3f(y + 1.402 * c.y, y - 0.344136 * c.x - 0.714136 * c.y, y + 1.772 * c.x);
    }
    return fin(vec4f(saturate(rgb), 1.0));
}
