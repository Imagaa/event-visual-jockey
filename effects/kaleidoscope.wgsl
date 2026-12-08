/*@evj
{ "name": "Kaleidoscope", "params": [
    { "name": "segments", "min": 2, "max": 16, "default": 6 },
    { "name": "rotation", "min": -180, "max": 180, "default": 0 },
    { "name": "zoom", "min": 0.25, "max": 4, "default": 1 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let aspect = RESOLUTION.x / RESOLUTION.y;
    var p = (uv - 0.5) * vec2f(aspect, 1.0) / zoom;
    let r = length(p);
    var a = atan2(p.y, p.x) + radians(rotation);
    let seg = 2.0 * PI / floor(segments);
    // % on floats truncates like HLSL fmod
    a = abs(abs(a) % seg - seg * 0.5);
    p = vec2f(cos(a), sin(a)) * r;
    return SRC(p / vec2f(aspect, 1.0) + 0.5);
}
