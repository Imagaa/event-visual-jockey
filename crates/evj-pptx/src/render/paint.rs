//! DrawingML fills and lines → tiny-skia paints and strokes.
use crate::color::{self, ColorCtx, Rgba};
use crate::media::BlipEffects;
use crate::xml::{self, N};
use resvg::tiny_skia::{self as sk, GradientStop, LinearGradient, Paint, Point, RadialGradient, Shader, SpreadMode, Transform};

#[derive(Debug, Clone)]
pub struct Grad {
    pub stops: Vec<(f32, Rgba)>,
    /// Linear: angle (degrees, clockwise from +x) and whether it scales with the shape.
    pub lin: Option<(f64, bool)>,
    /// Path gradients: kind and the focus rectangle (l, t, r, b insets, fractions).
    pub path: Option<(String, (f64, f64, f64, f64))>,
    pub rot_with_shape: bool,
}

#[derive(Debug, Clone)]
pub struct Blip {
    pub part: Option<String>,
    pub svg: Option<String>,
    pub crop: (f64, f64, f64, f64),
    pub fill_rect: (f64, f64, f64, f64),
    /// tx, ty (EMU), sx, sy, flip, align.
    pub tile: Option<(f64, f64, f64, f64, String, String)>,
    pub fx: BlipEffects,
}

#[derive(Debug, Clone)]
pub enum Fill {
    None,
    Solid(Rgba),
    Grad(Grad),
    Blip(Box<Blip>),
    Pattern { prst: String, fg: Rgba, bg: Rgba },
    /// Use the group's fill.
    Group,
}

impl Fill {
    pub fn is_none(&self) -> bool {
        matches!(self, Fill::None)
    }
}

#[derive(Debug, Clone)]
pub struct Arrow {
    pub kind: String,
    /// Width / length multipliers of the line width.
    pub w: f64,
    pub len: f64,
}

#[derive(Debug, Clone)]
pub struct Line {
    /// EMU; 0 = hairline.
    pub width: f64,
    pub fill: Fill,
    /// Dash pattern in multiples of the width.
    pub dash: Option<Vec<f64>>,
    pub cap: sk::LineCap,
    pub join: sk::LineJoin,
    pub head: Option<Arrow>,
    pub tail: Option<Arrow>,
}

impl Line {
    pub fn none() -> Line {
        Line { width: 0.0, fill: Fill::None, dash: None, cap: sk::LineCap::Butt, join: sk::LineJoin::Round, head: None, tail: None }
    }
}

/// Resolves `r:embed` ids of the part being drawn.
pub type RelFn<'r> = &'r dyn Fn(&str) -> Option<String>;

fn blip_effects(blip: N, ctx: &ColorCtx) -> BlipEffects {
    let mut fx = BlipEffects::default();
    for c in xml::kids(blip) {
        match xml::name(c) {
            "alphaModFix" => fx.alpha = Some(xml::pcta(c, "amt").unwrap_or(1.0) as f32),
            "grayscl" => fx.grayscale = true,
            "lum" => fx.lum = Some((xml::pcta(c, "bright").unwrap_or(0.0) as f32, xml::pcta(c, "contrast").unwrap_or(0.0) as f32)),
            "biLevel" => fx.bilevel = Some(xml::pcta(c, "thresh").unwrap_or(0.5) as f32),
            "duotone" => {
                let cols: Vec<Rgba> = xml::kids(c).into_iter().filter_map(|k| color::parse_color(k, ctx)).collect();
                if cols.len() >= 2 {
                    fx.duotone = Some((cols[0], cols[1]));
                }
            }
            "clrChange" => {
                let from = xml::child(c, "clrFrom").and_then(|n| color::color_in(n, ctx));
                let to = xml::child(c, "clrTo").and_then(|n| color::color_in(n, ctx));
                if let (Some(f), Some(t)) = (from, to) {
                    fx.clr_change = Some((f, t));
                }
            }
            _ => {}
        }
    }
    fx
}

fn ltrb(n: Option<N>) -> (f64, f64, f64, f64) {
    let Some(n) = n else { return (0.0, 0.0, 0.0, 0.0) };
    let g = |k| xml::pcta(n, k).unwrap_or(0.0).clamp(-10.0, 10.0);
    (g("l"), g("t"), g("r"), g("b"))
}

/// Parses a fill element (`solidFill`, `gradFill`, `blipFill`, `pattFill`, `noFill`, `grpFill`).
pub fn parse_fill(n: N, ctx: &ColorCtx, rel: RelFn) -> Option<Fill> {
    Some(match xml::name(n) {
        "noFill" => Fill::None,
        "grpFill" => Fill::Group,
        "solidFill" => Fill::Solid(color::color_in(n, ctx).unwrap_or(Rgba::BLACK)),
        "gradFill" => {
            let mut stops: Vec<(f32, Rgba)> = xml::child(n, "gsLst")
                .map(|l| xml::children(l, "gs").filter_map(|g| Some((xml::pcta(g, "pos").unwrap_or(0.0).clamp(0.0, 1.0) as f32, color::color_in(g, ctx)?))).collect())
                .unwrap_or_default();
            stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            if stops.is_empty() {
                return Some(Fill::None);
            }
            let lin = xml::child(n, "lin").map(|l| (xml::f64a(l, "ang").unwrap_or(0.0) / 60000.0, xml::boola(l, "scaled").unwrap_or(false)));
            let path = xml::child(n, "path").map(|p| (xml::attr(p, "path").unwrap_or("circle").to_string(), ltrb(xml::child(p, "fillToRect"))));
            Fill::Grad(Grad { stops, lin: if path.is_none() { Some(lin.unwrap_or((90.0, true))) } else { None }, path, rot_with_shape: xml::boola(n, "rotWithShape").unwrap_or(true) })
        }
        "blipFill" => {
            let blip = xml::child(n, "blip");
            let part = blip.and_then(|b| xml::attr_ns(b, "embed")).and_then(rel);
            let svg = blip.and_then(|b| b.descendants().find(|d| d.is_element() && d.tag_name().name() == "svgBlip")).and_then(|s| xml::attr_ns(s, "embed")).and_then(rel);
            let tile = xml::child(n, "tile").map(|t| {
                (
                    xml::f64a(t, "tx").unwrap_or(0.0),
                    xml::f64a(t, "ty").unwrap_or(0.0),
                    xml::pcta(t, "sx").unwrap_or(1.0),
                    xml::pcta(t, "sy").unwrap_or(1.0),
                    xml::attr(t, "flip").unwrap_or("none").to_string(),
                    xml::attr(t, "algn").unwrap_or("tl").to_string(),
                )
            });
            let fill_rect = ltrb(xml::path(n, &["stretch", "fillRect"]));
            Fill::Blip(Box::new(Blip { part, svg, crop: ltrb(xml::child(n, "srcRect")), fill_rect, tile, fx: blip.map(|b| blip_effects(b, ctx)).unwrap_or_default() }))
        }
        "pattFill" => {
            let fg = xml::child(n, "fgClr").and_then(|c| color::color_in(c, ctx)).unwrap_or(Rgba::BLACK);
            let bg = xml::child(n, "bgClr").and_then(|c| color::color_in(c, ctx)).unwrap_or(Rgba::WHITE);
            Fill::Pattern { prst: xml::attr(n, "prst").unwrap_or("pct50").to_string(), fg, bg }
        }
        _ => return None,
    })
}

/// The fill child of a properties element (`spPr`, `bgPr`, `tcPr`, …).
pub fn fill_of(props: N, ctx: &ColorCtx, rel: RelFn) -> Option<Fill> {
    xml::kids(props).into_iter().find_map(|c| match xml::name(c) {
        "noFill" | "solidFill" | "gradFill" | "blipFill" | "pattFill" | "grpFill" => parse_fill(c, ctx, rel),
        _ => None,
    })
}

fn arrow(n: Option<N>) -> Option<Arrow> {
    let n = n?;
    let kind = xml::attr(n, "type").unwrap_or("none");
    if kind == "none" {
        return None;
    }
    let size = |k| match xml::attr(n, k) {
        Some("sm") => 2.0,
        Some("lg") => 5.0,
        _ => 3.0,
    };
    Some(Arrow { kind: kind.to_string(), w: size("w"), len: size("len") })
}

/// Parses `a:ln` over a base line (theme style) — attributes and children override.
pub fn parse_line(n: N, base: Option<Line>, ctx: &ColorCtx, rel: RelFn) -> Line {
    let mut l = base.unwrap_or(Line { width: 9525.0, fill: Fill::None, dash: None, cap: sk::LineCap::Butt, join: sk::LineJoin::Round, head: None, tail: None });
    if let Some(w) = xml::f64a(n, "w") {
        l.width = w.clamp(0.0, 20_116_800.0);
    }
    match xml::attr(n, "cap") {
        Some("rnd") => l.cap = sk::LineCap::Round,
        Some("sq") => l.cap = sk::LineCap::Square,
        Some("flat") => l.cap = sk::LineCap::Butt,
        _ => {}
    }
    for c in xml::kids(n) {
        match xml::name(c) {
            "noFill" | "solidFill" | "gradFill" | "pattFill" => {
                if let Some(f) = parse_fill(c, ctx, rel) {
                    l.fill = f;
                }
            }
            "prstDash" => {
                l.dash = match xml::attr(c, "val").unwrap_or("solid") {
                    "solid" => None,
                    "dot" => Some(vec![1.0, 3.0]),
                    "dash" => Some(vec![4.0, 3.0]),
                    "lgDash" => Some(vec![8.0, 3.0]),
                    "dashDot" => Some(vec![4.0, 3.0, 1.0, 3.0]),
                    "lgDashDot" => Some(vec![8.0, 3.0, 1.0, 3.0]),
                    "lgDashDotDot" => Some(vec![8.0, 3.0, 1.0, 3.0, 1.0, 3.0]),
                    "sysDash" => Some(vec![3.0, 1.0]),
                    "sysDot" => Some(vec![1.0, 1.0]),
                    "sysDashDot" => Some(vec![3.0, 1.0, 1.0, 1.0]),
                    "sysDashDotDot" => Some(vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
                    _ => None,
                }
            }
            "custDash" => {
                let v: Vec<f64> = xml::children(c, "ds").flat_map(|d| [xml::pcta(d, "d").unwrap_or(1.0), xml::pcta(d, "sp").unwrap_or(1.0)]).collect();
                l.dash = if v.is_empty() { None } else { Some(v) };
            }
            "round" => l.join = sk::LineJoin::Round,
            "bevel" => l.join = sk::LineJoin::Bevel,
            "miter" => l.join = sk::LineJoin::Miter,
            "headEnd" => l.head = arrow(Some(c)),
            "tailEnd" => l.tail = arrow(Some(c)),
            _ => {}
        }
    }
    l
}

fn stops(s: &[(f32, Rgba)], alpha: f32) -> Vec<GradientStop> {
    s.iter().map(|(p, c)| GradientStop::new(*p, c.with_alpha(c.a * alpha).skia())).collect()
}

/// A paint for solid / gradient / pattern fills over `bbox` (local units). Blip fills: None
/// (they are drawn as pictures).
pub fn paint_for(fill: &Fill, bbox: sk::Rect, alpha: f32, px_per_unit: f64) -> Option<Paint<'static>> {
    let mut p = Paint { anti_alias: true, ..Default::default() };
    match fill {
        Fill::Solid(c) => {
            if c.a * alpha <= 0.0 {
                return None;
            }
            p.set_color(c.with_alpha(c.a * alpha).skia());
        }
        Fill::Grad(g) => {
            p.shader = gradient_shader(g, bbox, alpha)?;
        }
        // Patterns borrow their tile: drawn by `fill_pattern`. Pictures: `media::draw_picture`.
        _ => return None,
    }
    let _ = px_per_unit;
    Some(p)
}

pub fn gradient_shader(g: &Grad, bbox: sk::Rect, alpha: f32) -> Option<Shader<'static>> {
    let st = stops(&g.stops, alpha);
    if st.len() == 1 {
        return Some(Shader::SolidColor(g.stops[0].1.with_alpha(g.stops[0].1.a * alpha).skia()));
    }
    let (x, y, w, h) = (bbox.x() as f64, bbox.y() as f64, bbox.width().max(1e-3) as f64, bbox.height().max(1e-3) as f64);
    if let Some((kind, (l, t, r, b))) = &g.path {
        // Focus point: centre of the fill-to rectangle; radius to the farthest corner.
        let fx = x + w * (l + (1.0 - r)) / 2.0;
        let fy = y + h * (t + (1.0 - b)) / 2.0;
        let far = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].iter().map(|(cx, cy)| ((cx - fx).powi(2) + (cy - fy).powi(2)).sqrt()).fold(0.0, f64::max);
        let _ = kind;
        return RadialGradient::new(Point::from_xy(fx as f32, fy as f32), 0.0, Point::from_xy(fx as f32, fy as f32), far.max(1.0) as f32, st, SpreadMode::Pad, Transform::identity());
    }
    let (ang, scaled) = g.lin.unwrap_or((90.0, true));
    let a = ang.to_radians();
    let (dx, dy) = (a.cos(), a.sin());
    if scaled {
        // In the unit square, stretched to the box.
        let half = (dx.abs() + dy.abs()) / 2.0;
        let (sx, sy) = (0.5 - dx * half, 0.5 - dy * half);
        let (ex, ey) = (0.5 + dx * half, 0.5 + dy * half);
        let ts = Transform::from_row(w as f32, 0.0, 0.0, h as f32, x as f32, y as f32);
        LinearGradient::new(Point::from_xy(sx as f32, sy as f32), Point::from_xy(ex as f32, ey as f32), st, SpreadMode::Pad, ts)
    } else {
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let half = ((w * dx).abs() + (h * dy).abs()) / 2.0;
        LinearGradient::new(Point::from_xy((cx - dx * half) as f32, (cy - dy * half) as f32), Point::from_xy((cx + dx * half) as f32, (cy + dy * half) as f32), st, SpreadMode::Pad, Transform::identity())
    }
}

/// 8×8 pattern tile (1 = foreground).
fn pattern_bits(prst: &str) -> [u8; 8] {
    let dots = |n: u32| -> [u8; 8] {
        // Ordered dither: `n` of 64 cells set.
        const BAYER: [[u8; 8]; 8] = [
            [0, 32, 8, 40, 2, 34, 10, 42],
            [48, 16, 56, 24, 50, 18, 58, 26],
            [12, 44, 4, 36, 14, 46, 6, 38],
            [60, 28, 52, 20, 62, 30, 54, 22],
            [3, 35, 11, 43, 1, 33, 9, 41],
            [51, 19, 59, 27, 49, 17, 57, 25],
            [15, 47, 7, 39, 13, 45, 5, 37],
            [63, 31, 55, 23, 61, 29, 53, 21],
        ];
        let mut r = [0u8; 8];
        for (y, row) in BAYER.iter().enumerate() {
            for (x, v) in row.iter().enumerate() {
                if (*v as u32) < n {
                    r[y] |= 0x80 >> x;
                }
            }
        }
        r
    };
    let diag = |up: bool, width: u8| -> [u8; 8] {
        let mut r = [0u8; 8];
        for (y, row) in r.iter_mut().enumerate() {
            for x in 0..8u8 {
                let d = if up { (x as usize + y) % 8 } else { (x as usize + 8 - y) % 8 };
                if d < width as usize {
                    *row |= 0x80 >> x;
                }
            }
        }
        r
    };
    match prst {
        p if p.starts_with("pct") => dots(p[3..].parse::<u32>().unwrap_or(50) * 64 / 100),
        "horz" | "ltHorz" | "narHorz" => [0xFF, 0, 0, 0, 0xFF, 0, 0, 0],
        "dkHorz" => [0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0],
        "vert" | "ltVert" | "narVert" => [0x88; 8],
        "dkVert" => [0xCC; 8],
        "upDiag" | "ltUpDiag" => diag(true, 1),
        "dnDiag" | "ltDnDiag" => diag(false, 1),
        "dkUpDiag" | "wdUpDiag" => diag(true, 3),
        "dkDnDiag" | "wdDnDiag" => diag(false, 3),
        "cross" | "smGrid" => [0xFF, 0x88, 0x88, 0x88, 0xFF, 0x88, 0x88, 0x88],
        "lgGrid" => [0xFF, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80],
        "diagCross" | "openDmnd" => {
            let (a, b) = (diag(true, 1), diag(false, 1));
            std::array::from_fn(|i| a[i] | b[i])
        }
        "smCheck" => [0xCC, 0xCC, 0x33, 0x33, 0xCC, 0xCC, 0x33, 0x33],
        "lgCheck" => [0xF0, 0xF0, 0xF0, 0xF0, 0x0F, 0x0F, 0x0F, 0x0F],
        "dotGrid" => [0xAA, 0, 0x80, 0, 0x80, 0, 0x80, 0],
        "dashHorz" => [0xF0, 0, 0, 0, 0x0F, 0, 0, 0],
        "dashVert" => [0x80, 0x80, 0x80, 0x80, 0x08, 0x08, 0x08, 0x08],
        "solidDmnd" | "sphere" | "weave" | "plaid" | "divot" | "shingle" | "wave" | "trellis" | "zigZag" => dots(32),
        _ => dots(32),
    }
}

pub fn pattern_tile(prst: &str, fg: Rgba, bg: Rgba, alpha: f32) -> Option<sk::Pixmap> {
    let bits = pattern_bits(prst);
    let mut pm = sk::Pixmap::new(8, 8)?;
    for (y, row) in bits.iter().enumerate() {
        for x in 0..8 {
            let c = if row & (0x80 >> x) != 0 { fg } else { bg };
            let a = c.a * alpha;
            let to8 = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0).round() as u8;
            let px = sk::PremultipliedColorU8::from_rgba(to8(c.r), to8(c.g), to8(c.b), (a.clamp(0.0, 1.0) * 255.0).round() as u8)?;
            pm.pixels_mut()[y * 8 + x] = px;
        }
    }
    Some(pm)
}

/// Fills `path` with a pattern fill (the shader borrows the tile, hence a function).
#[allow(clippy::too_many_arguments)]
pub fn fill_pattern(pm: &mut sk::Pixmap, path: &sk::Path, prst: &str, fg: Rgba, bg: Rgba, alpha: f32, ts: Transform, px_per_unit: f64, clip: Option<&sk::Mask>) {
    let Some(tile) = pattern_tile(prst, fg, bg, alpha) else { return };
    // 8 px per cell at 96 dpi; in local units that is 76 200 EMU per cell.
    let unit = 76_200.0 / 8.0;
    let _ = px_per_unit;
    let shader = sk::Pattern::new(tile.as_ref(), SpreadMode::Repeat, sk::FilterQuality::Nearest, 1.0, Transform::from_scale(unit as f32, unit as f32));
    let paint = Paint { shader, anti_alias: true, ..Default::default() };
    pm.fill_path(path, &paint, sk::FillRule::Winding, ts, clip);
}

/// Line → stroke and paint; `px_per_unit` keeps hairlines at one device pixel.
pub fn stroke_for(line: &Line, bbox: sk::Rect, alpha: f32) -> Option<(Paint<'static>, sk::Stroke)> {
    let paint = paint_for(&line.fill, bbox, alpha, 1.0)?;
    let mut st = sk::Stroke { width: line.width as f32, line_cap: line.cap, line_join: line.join, miter_limit: 8.0, dash: None };
    if let Some(d) = &line.dash {
        let w = (line.width.max(9525.0)) as f32;
        let mut v: Vec<f32> = d.iter().map(|x| (*x as f32 * w).max(1.0)).collect();
        if v.len() % 2 == 1 {
            v.extend(v.clone());
        }
        // Round/square caps extend each dash: shorten dashes, widen gaps, as Office does.
        if line.cap != sk::LineCap::Butt {
            for (i, x) in v.iter_mut().enumerate() {
                if i % 2 == 0 {
                    *x = (*x - w).max(0.01 * w);
                } else {
                    *x += w;
                }
            }
        }
        st.dash = sk::StrokeDash::new(v, 0.0);
    }
    Some((paint, st))
}

/// Office's "lighten" / "darken" path fills.
pub fn shade_fill(fill: &Fill, mode: crate::geom::FillMode) -> Fill {
    use crate::geom::FillMode as M;
    let f = |c: Rgba| -> Rgba {
        let (h, s, l) = color::rgb_to_hsl(c);
        let l2 = match mode {
            M::Lighten => l + (1.0 - l) * 0.4,
            M::LightenLess => l + (1.0 - l) * 0.2,
            M::Darken => l * 0.6,
            M::DarkenLess => l * 0.8,
            _ => l,
        };
        color::hsl_to_rgb(h, s, l2, c.a)
    };
    match fill {
        Fill::Solid(c) => Fill::Solid(f(*c)),
        Fill::Grad(g) => Fill::Grad(Grad { stops: g.stops.iter().map(|(p, c)| (*p, f(*c))).collect(), ..g.clone() }),
        other => other.clone(),
    }
}
