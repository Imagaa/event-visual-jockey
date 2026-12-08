/*@evj { "name": "Additive", "kind": "transition", "params": [] } */
// Both clips add up in the middle (bright, energetic).
fn effect(uv: vec2f) -> vec4f {
    let a = SRC(uv) * saturate(2.0 - 2.0 * PROGRESS);
    let b = DST(uv) * saturate(2.0 * PROGRESS);
    return vec4f(saturate(a.rgb + b.rgb), max(a.a, b.a));
}
