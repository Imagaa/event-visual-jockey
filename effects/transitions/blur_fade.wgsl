/*@evj { "name": "Blur Fade", "kind": "transition", "params": [
    { "name": "radius", "min": 0, "max": 60, "default": 24 }
] } */
fn blurred(uv: vec2f, r: f32, dst: bool) -> vec4f {
    let px = r / RESOLUTION;
    var sum = vec4f(0.0);
    for (var i = 0; i < 12; i++) {
        let k = sqrt((f32(i) + 0.5) / 12.0);
        let a = f32(i) * 2.39996323;
        let o = uv + vec2f(cos(a), sin(a)) * k * px;
        if (dst) {
            sum += DST(o);
        } else {
            sum += SRC(o);
        }
    }
    return sum / 12.0;
}
fn effect(uv: vec2f) -> vec4f {
    let r = sin(PROGRESS * PI) * radius;
    if (r < 0.01) {
        return select(DST(uv), SRC(uv), PROGRESS < 0.5);
    }
    return mix(blurred(uv, r, false), blurred(uv, r, true), PROGRESS);
}
