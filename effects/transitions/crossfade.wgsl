/*@evj { "name": "Crossfade", "kind": "transition", "params": [] } */
fn effect(uv: vec2f) -> vec4f {
    return mix(SRC(uv), DST(uv), PROGRESS);
}
