/*@evj
{ "name": "Chroma Key", "params": [
    { "name": "key_r", "min": 0, "max": 1, "default": 0 },
    { "name": "key_g", "min": 0, "max": 1, "default": 0.69 },
    { "name": "key_b", "min": 0, "max": 1, "default": 0.25 },
    { "name": "tolerance", "min": 0, "max": 0.3, "default": 0.12 },
    { "name": "softness", "min": 0, "max": 0.3, "default": 0.08 },
    { "name": "spill", "min": 0, "max": 1, "default": 0.5 }
] }
*/
// Removes one colour. Distance in YCbCr (BT.709): a coloured key (green / blue screen) compares
// hue and saturation only, so shadows on the screen go too; a neutral key (white / black / grey
// backgrounds) also compares brightness, so grey text stays. Spill takes the key's colour out of
// what remains (green fringes on hair and edges).

fn to_ycc(c: vec3f) -> vec3f {
    let y = dot(c, vec3f(0.2126, 0.7152, 0.0722));
    return vec3f(y, (c.b - y) / 1.8556, (c.r - y) / 1.5748);
}

fn to_rgb(ycc: vec3f) -> vec3f {
    let r = ycc.x + 1.5748 * ycc.z;
    let b = ycc.x + 1.8556 * ycc.y;
    let g = (ycc.x - 0.2126 * r - 0.0722 * b) / 0.7152;
    return vec3f(r, g, b);
}

fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    let k = to_ycc(vec3f(key_r, key_g, key_b));
    var p = to_ycc(c.rgb);
    let chroma = length(k.yz);
    let coloured = saturate(chroma * 4.0);
    let d = length(p.yz - k.yz) + (1.0 - coloured) * abs(p.x - k.x);
    let alpha = smoothstep(tolerance, tolerance + softness + 1e-4, d);
    // Spill: remove the part of the pixel's colour that points towards the key's colour.
    var dir = vec2f(0.0, 0.0);
    if (chroma > 1e-4) {
        dir = k.yz / chroma;
    }
    let toward = max(dot(p.yz, dir), 0.0);
    p = vec3f(p.x, p.yz - dir * toward * spill * coloured);
    return vec4f(saturate(to_rgb(p)), c.a * alpha);
}
