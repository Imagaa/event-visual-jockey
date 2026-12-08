/*@evj
{ "name": "Blur", "params": [
    { "name": "radius", "min": 0, "max": 40, "default": 0 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    if (radius <= 0.001) {
        return SRC(uv);
    }
    // 16-tap Vogel disk: cheap, smooth enough for VJ use.
    let px = radius / RESOLUTION;
    var sum = vec4f(0.0);
    for (var i = 0; i < 16; i++) {
        let r = sqrt((f32(i) + 0.5) / 16.0);
        let a = f32(i) * 2.39996323;
        sum += SRC(uv + vec2f(cos(a), sin(a)) * r * px);
    }
    return sum / 16.0;
}
