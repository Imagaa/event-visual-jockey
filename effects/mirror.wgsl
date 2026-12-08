/*@evj
{ "name": "Mirror", "params": [
    { "name": "mode", "min": 0, "max": 2, "default": 0 }
] }
*/
// mode 0: left half mirrored to the right, 1: top half mirrored down, 2: quad
fn effect(uv: vec2f) -> vec4f {
    let m = i32(round(mode));
    var p = uv;
    if (m == 0 || m == 2) {
        p.x = select(p.x, 1.0 - p.x, p.x > 0.5);
    }
    if (m == 1 || m == 2) {
        p.y = select(p.y, 1.0 - p.y, p.y > 0.5);
    }
    return SRC(p);
}
