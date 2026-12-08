/*@evj { "name": "Dissolve", "kind": "transition", "params": [
    { "name": "grain", "min": 1, "max": 32, "default": 2 }
] } */
fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(12.9898, 78.233))) * 43758.5453); }
fn effect(uv: vec2f) -> vec4f {
    let n = hash(floor(uv * RESOLUTION / grain));
    return select(SRC(uv), DST(uv), n < PROGRESS);
}
