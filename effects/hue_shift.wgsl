/*@evj
{ "name": "Hue Shift", "params": [
    { "name": "hue", "min": -180, "max": 180, "default": 0 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    // Rotate chroma in YIQ space.
    let yiq = vec3f(dot(c.rgb, vec3f(0.299, 0.587, 0.114)),
                    dot(c.rgb, vec3f(0.596, -0.274, -0.322)),
                    dot(c.rgb, vec3f(0.211, -0.523, 0.312)));
    let a = radians(hue);
    let iq = vec2f(yiq.y * cos(a) - yiq.z * sin(a), yiq.y * sin(a) + yiq.z * cos(a));
    let rgb = vec3f(yiq.x + 0.956 * iq.x + 0.621 * iq.y,
                    yiq.x - 0.272 * iq.x - 0.647 * iq.y,
                    yiq.x - 1.106 * iq.x + 1.703 * iq.y);
    return vec4f(saturate(rgb), c.a);
}
