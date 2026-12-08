/*@evj { "name": "Luma Fade", "kind": "transition", "params": [
    { "name": "softness", "min": 0.01, "max": 0.5, "default": 0.15 }
] } */
// Dark areas of the old clip give way first.
fn effect(uv: vec2f) -> vec4f {
    let a = SRC(uv);
    let l = dot(a.rgb, vec3f(0.2126, 0.7152, 0.0722));
    let t = mix(-softness, 1.0 + softness, PROGRESS);
    let m = smoothstep(l - softness, l + softness, t);
    return mix(a, DST(uv), m);
}
