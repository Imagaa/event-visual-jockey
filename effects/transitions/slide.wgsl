/*@evj { "name": "Slide", "kind": "transition", "params": [
    { "name": "direction", "min": 0, "max": 3, "default": 0 }
] } */
// The new clip pushes the old one out. direction 0: to the left, 1: right, 2: up, 3: down
fn effect(uv: vec2f) -> vec4f {
    let d = i32(round(direction));
    var dir = vec2f(0.0, -1.0);
    if (d == 0) {
        dir = vec2f(1.0, 0.0);
    } else if (d == 1) {
        dir = vec2f(-1.0, 0.0);
    } else if (d == 2) {
        dir = vec2f(0.0, 1.0);
    }
    let a = uv + dir * PROGRESS;
    let b = uv + dir * (PROGRESS - 1.0);
    let in_a = all(a >= vec2f(0.0)) && all(a <= vec2f(1.0));
    return select(DST(b), SRC(a), in_a);
}
