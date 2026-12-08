/*@evj { "name": "Zoom", "kind": "transition", "params": [
    { "name": "strength", "min": 0.2, "max": 4, "default": 1.5 }
] } */
// The old clip flies towards the viewer while the new one fades in.
fn effect(uv: vec2f) -> vec4f {
    let p = (uv - 0.5) / (1.0 + PROGRESS * strength) + 0.5;
    return mix(SRC(p), DST(uv), PROGRESS);
}
