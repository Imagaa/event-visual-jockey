// Full-screen triangle for effect / transition passes: uv 0..1 over the viewport, y down.
struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs(@builtin(vertex_index) id: u32) -> V {
    let t = vec2f(f32((id << 1u) & 2u), f32(id & 2u));
    var o: V;
    o.pos = vec4f(t * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    o.uv = t;
    return o;
}
