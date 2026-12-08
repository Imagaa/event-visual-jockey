/*@evj { "name": "Flash", "kind": "transition", "params": [] } */
// Through white.
fn effect(uv: vec2f) -> vec4f {
    let a = SRC(uv);
    let b = DST(uv);
    let alpha = max(a.a, b.a);
    if (PROGRESS < 0.5) {
        return vec4f(mix(a.rgb, vec3f(1.0), 2.0 * PROGRESS), mix(a.a, alpha, 2.0 * PROGRESS));
    }
    return vec4f(mix(vec3f(1.0), b.rgb, 2.0 * PROGRESS - 1.0), mix(alpha, b.a, 2.0 * PROGRESS - 1.0));
}
