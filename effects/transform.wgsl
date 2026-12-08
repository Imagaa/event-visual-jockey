/*@evj
{ "name": "Transform", "params": [
    { "name": "scale", "min": 0.05, "max": 8, "default": 1 },
    { "name": "rotate", "min": -180, "max": 180, "default": 0 },
    { "name": "pos_x", "min": -1, "max": 1, "default": 0 },
    { "name": "pos_y", "min": -1, "max": 1, "default": 0 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let aspect = RESOLUTION.x / RESOLUTION.y;
    var p = (uv - 0.5 - vec2f(pos_x, -pos_y) * 0.5) * vec2f(aspect, 1.0);
    let a = radians(rotate);
    p = vec2f(p.x * cos(a) - p.y * sin(a), p.x * sin(a) + p.y * cos(a)) / scale;
    p = p / vec2f(aspect, 1.0) + 0.5;
    if (any(p < vec2f(0.0)) || any(p > vec2f(1.0))) {
        return vec4f(0.0);
    }
    return SRC(p);
}
