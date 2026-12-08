/*@evj
{ "name": "Strobe", "params": [
    { "name": "amount", "min": 0, "max": 1, "default": 0 },
    { "name": "rate", "min": 0.25, "max": 8, "default": 1 },
    { "name": "white", "min": 0, "max": 1, "default": 0 }
] }
*/
// Flashes on the beat: `rate` flashes per beat, to black (white = 0) or white (white = 1).
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    let on = select(1.0, 0.0, fract(BEAT * rate) < 0.5);
    return vec4f(mix(c.rgb, vec3f(white), on * amount), c.a);
}
