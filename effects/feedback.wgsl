/*@evj
{ "name": "Feedback", "feedback": true, "params": [
    { "name": "amount", "min": 0, "max": 0.98, "default": 0 },
    { "name": "zoom", "min": 0.9, "max": 1.1, "default": 1 },
    { "name": "rotate", "min": -5, "max": 5, "default": 0 }
] }
*/
// Trails: the previous output, slightly zoomed/rotated and faded, stays under the new image.
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    var p = (uv - 0.5) / zoom;
    let a = radians(rotate);
    p = vec2f(p.x * cos(a) - p.y * sin(a), p.x * sin(a) + p.y * cos(a)) + 0.5;
    let prev = PREV(p) * amount;
    return vec4f(max(c.rgb, prev.rgb), max(c.a, prev.a));
}
