/*@evj { "name": "Wipe", "kind": "transition", "params": [
    { "name": "direction", "min": 0, "max": 3, "default": 0 },
    { "name": "softness", "min": 0, "max": 0.3, "default": 0.03 }
] } */
// direction 0: left to right, 1: right to left, 2: top to bottom, 3: bottom to top
fn effect(uv: vec2f) -> vec4f {
    let d = i32(round(direction));
    var c = 1.0 - uv.y;
    if (d == 0) {
        c = uv.x;
    } else if (d == 1) {
        c = 1.0 - uv.x;
    } else if (d == 2) {
        c = uv.y;
    }
    let s = max(softness, 1e-4);
    let edge = mix(-s, 1.0 + s, PROGRESS);
    let m = 1.0 - smoothstep(edge - s, edge + s, c);
    return mix(SRC(uv), DST(uv), m);
}
