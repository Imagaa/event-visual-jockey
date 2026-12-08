/*@evj { "name": "Pixelate", "kind": "transition", "params": [
    { "name": "size", "min": 2, "max": 200, "default": 60 }
] } */
fn effect(uv: vec2f) -> vec4f {
    let s = 1.0 + sin(PROGRESS * PI) * (size - 1.0);
    let cells = RESOLUTION / s;
    let p = select((floor(uv * cells) + 0.5) / cells, uv, s < 1.01);
    return select(DST(p), SRC(p), PROGRESS < 0.5);
}
