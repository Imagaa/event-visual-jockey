/*@evj
{ "name": "Test Pattern", "params": [
    { "name": "number", "min": 0, "max": 9, "default": 1 }
] }
*/
// Output setup card: border, grid, colour bars, centre circle and a big output number.
fn seg(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = saturate(dot(pa, ba) / dot(ba, ba));
    return length(pa - ba * h);
}
fn digit(p: vec2f, n: i32) -> f32 {
    // segments a..g as bits 0..6
    var masks = array<i32, 10>(0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F);
    let m = masks[clamp(n, 0, 9)];
    var d = 1e3;
    if ((m & 1) != 0)  { d = min(d, seg(p, vec2f(-0.5, 1.0), vec2f(0.5, 1.0))); }
    if ((m & 2) != 0)  { d = min(d, seg(p, vec2f(0.5, 1.0), vec2f(0.5, 0.0))); }
    if ((m & 4) != 0)  { d = min(d, seg(p, vec2f(0.5, 0.0), vec2f(0.5, -1.0))); }
    if ((m & 8) != 0)  { d = min(d, seg(p, vec2f(-0.5, -1.0), vec2f(0.5, -1.0))); }
    if ((m & 16) != 0) { d = min(d, seg(p, vec2f(-0.5, 0.0), vec2f(-0.5, -1.0))); }
    if ((m & 32) != 0) { d = min(d, seg(p, vec2f(-0.5, 1.0), vec2f(-0.5, 0.0))); }
    if ((m & 64) != 0) { d = min(d, seg(p, vec2f(-0.5, 0.0), vec2f(0.5, 0.0))); }
    return d;
}
fn effect(uv: vec2f) -> vec4f {
    let px = uv * RESOLUTION;
    var c = vec3f(0.12, 0.12, 0.14);
    // grid every 1/16 of the height
    let cell = RESOLUTION.y / 16.0;
    let g = abs(fract(px / cell + 0.5) - 0.5) * cell;
    if (min(g.x, g.y) < 1.0) {
        c = vec3f(0.45);
    }
    // colour bars across the top eighth
    if (uv.y < 0.125) {
        var bars = array<vec3f, 7>(vec3f(1.0, 1.0, 1.0), vec3f(1.0, 1.0, 0.0), vec3f(0.0, 1.0, 1.0), vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), vec3f(0.0, 0.0, 1.0));
        c = bars[min(i32(uv.x * 7.0), 6)] * 0.75;
    }
    // centre circle (aspect corrected) and cross
    let p = (uv - 0.5) * vec2f(RESOLUTION.x / RESOLUTION.y, 1.0);
    if (abs(length(p) - 0.4) < 0.004) {
        c = vec3f(1.0);
    }
    if (min(abs(p.x), abs(p.y)) < 0.0015) {
        c = vec3f(0.8);
    }
    // border
    if (px.x < 3.0 || px.y < 3.0 || px.x > RESOLUTION.x - 4.0 || px.y > RESOLUTION.y - 4.0) {
        c = vec3f(1.0, 0.2, 0.2);
    }
    // big number
    let d = digit(vec2f(p.x, -p.y) / 0.14, i32(round(number)));
    if (d < 0.12) {
        c = vec3f(1.0, 0.85, 0.2);
    }
    return vec4f(c, 1.0);
}
