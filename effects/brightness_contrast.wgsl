/*@evj
{ "name": "Brightness/Contrast", "params": [
    { "name": "brightness", "min": -1, "max": 1, "default": 0 },
    { "name": "contrast", "min": 0, "max": 3, "default": 1 },
    { "name": "saturation", "min": 0, "max": 3, "default": 1 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    let rgb = (c.rgb - 0.5) * contrast + 0.5 + brightness;
    let l = dot(rgb, vec3f(0.2126, 0.7152, 0.0722));
    return vec4f(saturate(mix(vec3f(l), rgb, saturation)), c.a);
}
