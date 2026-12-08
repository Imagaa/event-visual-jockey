/*@evj
{ "name": "Pixelate", "params": [
    { "name": "size", "min": 1, "max": 160, "default": 1 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let cells = RESOLUTION / max(size, 1.0);
    return SRC((floor(uv * cells) + 0.5) / cells);
}
