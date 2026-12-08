/*@evj
{ "name": "Pointer", "hidden": true, "params": [
    { "name": "px", "min": 0, "max": 1, "default": 0.5 },
    { "name": "py", "min": 0, "max": 1, "default": 0.5 },
    { "name": "spotlight", "min": 0, "max": 1, "default": 0 },
    { "name": "size", "min": 0.005, "max": 0.5, "default": 0.02 },
    { "name": "dim", "min": 0, "max": 1, "default": 0.65 }
] }
*/
// Digital presenter pointer: a red laser dot with glow, or a spotlight that dims everything else.
// smoothstep that also runs downhill (e0 > e1) as HLSL's does; WGSL / Metal leave that undefined.
fn ramp(e0: f32, e1: f32, x: f32) -> f32 {
    let t = saturate((x - e0) / (e1 - e0));
    return t * t * (3.0 - 2.0 * t);
}
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    let r = length((uv - vec2f(px, py)) * vec2f(RESOLUTION.x / RESOLUTION.y, 1.0));
    if (spotlight > 0.5) {
        let inside = ramp(size * 1.15, size, r);
        return vec4f(c.rgb * mix(1.0 - dim, 1.0, inside), c.a);
    }
    let core = ramp(size, size * 0.55, r);
    let glow = ramp(size * 2.5, size, r) * 0.45;
    let a = max(core, glow);
    return vec4f(mix(c.rgb, vec3f(1.0, 0.12, 0.1), a), max(c.a, a));
}
