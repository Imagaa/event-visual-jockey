/*@evj { "name": "Dip to Black", "kind": "transition", "params": [] } */
// Out to black, then in from black (stays opaque, so layers below do not show through).
fn effect(uv: vec2f) -> vec4f {
    let a = SRC(uv);
    let b = DST(uv);
    let alpha = max(a.a, b.a);
    if (PROGRESS < 0.5) {
        return vec4f(a.rgb * (1.0 - 2.0 * PROGRESS), mix(a.a, alpha, 2.0 * PROGRESS));
    }
    return vec4f(b.rgb * (2.0 * PROGRESS - 1.0), mix(alpha, b.a, 2.0 * PROGRESS - 1.0));
}
