/*@evj { "name": "Radial", "kind": "transition", "params": [
    { "name": "softness", "min": 0, "max": 0.2, "default": 0.02 }
] } */
// Clock wipe from 12 o'clock, clockwise.
fn effect(uv: vec2f) -> vec4f {
    let p = (uv - 0.5) * vec2f(RESOLUTION.x / RESOLUTION.y, 1.0);
    let a = fract(atan2(p.x, -p.y) / (2.0 * PI) + 1.0);
    let s = max(softness, 1e-4);
    let t = mix(-s, 1.0 + s, PROGRESS);
    let m = 1.0 - smoothstep(t - s, t + s, a);
    return mix(SRC(uv), DST(uv), m);
}
