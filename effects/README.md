# Custom effects and transitions

EVJ effects are small shader files in **WGSL** (the shader language of WebGPU; EVJ runs it on Metal on a Mac and on DirectX 12 on Windows). Put `.wgsl` files in this folder (next to the EVJ app) or in EVJ's user effects folder (`%APPDATA%\EVJ\effects` on Windows, `~/Library/Application Support/EVJ/effects` on a Mac). EVJ picks up new and edited files within a second. A file that does not compile shows its error, with the line number in your file, in *Composition → effects*, and the previous version keeps running.

> EVJ v0.2 and older (Windows only, Direct3D 11) loaded `.hlsl` files instead. Those are not loaded by the WGSL engine: port them with the table at the end. The built-in effects ship in both languages until the switch, with identical names and parameters.

## Effect

```wgsl
/*@evj
{ "name": "My Tint", "params": [
    { "name": "amount", "min": 0, "max": 1, "default": 0.5 }
] }
*/
fn effect(uv: vec2f) -> vec4f {
    let c = SRC(uv);
    return vec4f(mix(c.rgb, c.rgb * vec3f(1.0, 0.6, 0.3), amount), c.a);
}
```

The file starts with the `/*@evj … */` header (JSON). It must define `fn effect(uv: vec2f) -> vec4f`; `uv` runs from (0, 0) at the top left to (1, 1) at the bottom right. Return straight (not premultiplied) colour.

## Transition

Add `"kind": "transition"`. `SRC` is the outgoing picture, `DST` the incoming one, and `PROGRESS` runs from 0 to 1. Both pictures are premultiplied.

```wgsl
/*@evj { "name": "My Fade", "kind": "transition", "params": [] } */
fn effect(uv: vec2f) -> vec4f { return mix(SRC(uv), DST(uv), PROGRESS); }
```

## Available names

| Name | Meaning |
|---|---|
| `SRC(uv)` | input picture (for a transition: the outgoing clip) |
| `DST(uv)` | incoming clip (transitions only) |
| `PREV(uv)` | this effect's previous frame (effects with `"feedback": true`) |
| `TIME` | seconds since EVJ started |
| `BEAT` | beat counter from the BPM clock (1.0 = one beat) |
| `RESOLUTION` | picture size in pixels (`vec2f`) |
| `PROGRESS` | 0 → 1 during a transition |
| `PI` | 3.14159… |

`SRC`, `DST` and `PREV` may be used anywhere, also inside `if` branches and loops.

Parameters (at most 16) become sliders, and any of them can be driven by a BPM LFO; in the shader each is an `f32` with the parameter's name. Parameter names must be plain identifiers that are not WGSL keywords or reserved words (`loop`, `filter`, `target`, `type`…), not type names (`f32`, `vec4f`…), not one of the names above, not starting with `evj_`, and must not look like swizzles (`x`, `rgb`, `xy`…). Use e.g. `pos_x` or `amount`.

## Porting an `.hlsl` effect

Keep the header as it is, then:

| HLSL | WGSL |
|---|---|
| `float4 effect(float2 uv) { … }` | `fn effect(uv: vec2f) -> vec4f { … }` |
| `float`, `float2`, `float3`, `float4`, `int` | `f32`, `vec2f`, `vec3f`, `vec4f`, `i32` |
| `float4 c = SRC(uv);` | `let c = SRC(uv);` (or `var c = …` if it changes later) |
| `float4 sum = 0;` | `var sum = vec4f(0.0);` |
| `c = 0.45;` (scalar into a vector) | `c = vec3f(0.45);` |
| `x.xxx` | `vec3f(x)` |
| `lerp(a, b, t)` | `mix(a, b, t)` |
| `frac(x)` | `fract(x)` |
| `fmod(a, b)` | `a % b` |
| `atan2(y, x)` | `atan2(y, x)` |
| `x ? a : b` | `select(b, a, x)` (note the order), or `if`/`else` |
| `(int)round(x)` | `i32(round(x))` |
| `static const float k = 2;` | `const k = 2.0;` |
| `static const int t[3] = { 1, 2, 3 };` | `var t = array<i32, 3>(1, 2, 3);` (inside the function) |
| `if (m & 1)` | `if ((m & 1) != 0)` |
| `any(p < 0)` | `any(p < vec2f(0.0))` |
| `for (int i = 0; i < 16; i++)` | `for (var i = 0; i < 16; i++)` (and `f32(i)` where a float is needed) |
| `p.yz -= d;` | `p = vec3f(p.x, p.yz - d);` (WGSL assigns one component at a time: `p.y -= d.x;` is fine) |
| `return 0;` | `return vec4f(0.0);` |
| `float2(1, 0)` | `vec2f(1.0, 0.0)` |

Two things behave differently:

- `smoothstep(a, b, x)` with `a > b` (a falling edge) is undefined in WGSL. Write the curve out, as the built-in Vignette and Pointer do:
  `fn ramp(e0: f32, e1: f32, x: f32) -> f32 { let t = saturate((x - e0) / (e1 - e0)); return t * t * (3.0 - 2.0 * t); }`
- WGSL has no implicit conversions: `1 - x` works for a float `x`, but an `i32` must be converted with `f32(i)` before it meets a float.

The built-in `.wgsl` files in this folder are line-by-line ports of the `.hlsl` ones and make good examples.
