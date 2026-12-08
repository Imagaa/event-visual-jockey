/*@evj
{ "name": "Invert", "params": [
    { "name": "amount", "min": 0, "max": 1, "default": 1 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    return vec4f(mix(c.rgb, 1.0 - c.rgb, amount), c.a);
}
