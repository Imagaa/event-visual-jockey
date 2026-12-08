/*@evj
{ "name": "Vignette", "params": [
    { "name": "amount", "min": 0, "max": 1, "default": 0 },
    { "name": "softness", "min": 0.05, "max": 1, "default": 0.45 }
] }
*/
// smoothstep that also runs downhill (e0 > e1) as HLSL's does; WGSL / Metal leave that undefined.
fn ramp(e0: f32, e1: f32, x: f32) -> f32 {
    let t = saturate((x - e0) / (e1 - e0));
    return t * t * (3.0 - 2.0 * t);
}
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    let d = length((uv - 0.5) * vec2f(RESOLUTION.x / RESOLUTION.y, 1.0));
    let v = ramp(0.8, 0.8 - softness, d);
    return vec4f(c.rgb * mix(1.0, v, amount), c.a);
}
