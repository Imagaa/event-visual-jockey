/*@evj
{ "name": "Posterize", "params": [
    { "name": "levels", "min": 2, "max": 256, "default": 256 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    let n = max(floor(levels) - 1.0, 1.0);
    return vec4f(round(c.rgb * n) / n, c.a);
}
