/*@evj
{ "name": "Colorize", "params": [
    { "name": "amount", "min": 0, "max": 1, "default": 0 },
    { "name": "red", "min": 0, "max": 1, "default": 1 },
    { "name": "green", "min": 0, "max": 1, "default": 0.6 },
    { "name": "blue", "min": 0, "max": 1, "default": 0.1 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    let l = dot(c.rgb, vec3f(0.2126, 0.7152, 0.0722));
    return vec4f(mix(c.rgb, l * vec3f(red, green, blue), amount), c.a);
}
