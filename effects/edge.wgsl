/*@evj
{ "name": "Edge", "params": [
    { "name": "amount", "min": 0, "max": 1, "default": 0 },
    { "name": "gain", "min": 0.5, "max": 8, "default": 2 }
] }
*/
fn lum(uv: vec2f) -> f32 { return dot(SRC(uv).rgb, vec3f(0.2126, 0.7152, 0.0722)); }
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    if (amount <= 0.001) {
        return c;
    }
    let d = 1.0 / RESOLUTION;
    let gx = lum(uv + vec2f(d.x, 0.0)) - lum(uv - vec2f(d.x, 0.0));
    let gy = lum(uv + vec2f(0.0, d.y)) - lum(uv - vec2f(0.0, d.y));
    let e = saturate(length(vec2f(gx, gy)) * gain);
    return vec4f(mix(c.rgb, vec3f(e), amount), c.a);
}
