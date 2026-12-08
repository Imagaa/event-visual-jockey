/*@evj
{ "name": "RGB Shift", "params": [
    { "name": "amount", "min": 0, "max": 60, "default": 0 },
    { "name": "angle", "min": -180, "max": 180, "default": 0 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let a = radians(angle);
    let d = vec2f(cos(a), sin(a)) * amount / RESOLUTION;
    let c = SRC(uv);
    return vec4f(SRC(uv + d).r, c.g, SRC(uv - d).b, c.a);
}
