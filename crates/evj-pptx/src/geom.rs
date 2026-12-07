//! Shape geometry: the 187 OOXML preset shapes (`presetShapeDefinitions.xml`, evaluated with
//! their guide formulas) and custom geometry (`a:custGeom`), as paths in shape-local units.
use crate::xml::{self, N};
use resvg::tiny_skia::{Path, PathBuilder};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::OnceLock;

const PRESETS_XML: &str = include_str!("../data/presetShapeDefinitions.xml");

#[derive(Debug, Clone)]
enum Arg {
    Lit(f64),
    Var(String),
}

#[derive(Debug, Clone)]
struct Formula {
    op: String,
    args: Vec<Arg>,
}

#[derive(Debug, Clone)]
enum Cmd {
    Move(Arg, Arg),
    Line(Arg, Arg),
    Arc(Arg, Arg, Arg, Arg),
    Quad(Arg, Arg, Arg, Arg),
    Cubic(Arg, Arg, Arg, Arg, Arg, Arg),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillMode {
    None,
    Norm,
    Lighten,
    LightenLess,
    Darken,
    DarkenLess,
}

#[derive(Debug, Clone)]
struct PathDef {
    w: Option<f64>,
    h: Option<f64>,
    fill: FillMode,
    stroke: bool,
    cmds: Vec<Cmd>,
}

#[derive(Debug, Clone, Default)]
pub struct GeomDef {
    av: Vec<(String, Formula)>,
    gd: Vec<(String, Formula)>,
    rect: Option<[Arg; 4]>,
    paths: Vec<PathDef>,
}

/// One evaluated sub-path of a shape.
#[derive(Debug, Clone)]
pub struct GeomPath {
    pub path: Path,
    pub fill: FillMode,
    pub stroke: bool,
}

/// Evaluated geometry in shape-local coordinates (0..w, 0..h).
#[derive(Debug, Clone)]
pub struct Geometry {
    pub paths: Vec<GeomPath>,
    /// Text rectangle (l, t, r, b).
    pub text_rect: (f64, f64, f64, f64),
}

fn parse_arg(s: &str) -> Arg {
    match s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => Arg::Lit(v),
        _ => Arg::Var(s.trim().to_string()),
    }
}

fn parse_formula(f: &str) -> Formula {
    let mut it = f.split_whitespace();
    let op = it.next().unwrap_or("val").to_string();
    Formula { op, args: it.take(3).map(parse_arg).collect() }
}

fn guides(n: Option<N>) -> Vec<(String, Formula)> {
    n.map(|n| xml::children(n, "gd").filter_map(|g| Some((xml::attr(g, "name")?.to_string(), parse_formula(xml::attr(g, "fmla")?)))).collect()).unwrap_or_default()
}

fn pt_args(n: N) -> Option<(Arg, Arg)> {
    let p = xml::child(n, "pt")?;
    Some((parse_arg(xml::attr(p, "x")?), parse_arg(xml::attr(p, "y")?)))
}

impl GeomDef {
    /// From a `prstGeom`-style definition node or an `a:custGeom`.
    pub fn parse(n: N) -> GeomDef {
        let mut d = GeomDef { av: guides(xml::child(n, "avLst")), gd: guides(xml::child(n, "gdLst")), ..Default::default() };
        if let Some(r) = xml::child(n, "rect") {
            let a = |k| parse_arg(xml::attr(r, k).unwrap_or("0"));
            d.rect = Some([a("l"), a("t"), a("r"), a("b")]);
        }
        if let Some(pl) = xml::child(n, "pathLst") {
            for p in xml::children(pl, "path") {
                let fill = match xml::attr(p, "fill") {
                    Some("none") => FillMode::None,
                    Some("lighten") => FillMode::Lighten,
                    Some("lightenLess") => FillMode::LightenLess,
                    Some("darken") => FillMode::Darken,
                    Some("darkenLess") => FillMode::DarkenLess,
                    _ => FillMode::Norm,
                };
                let mut cmds = Vec::new();
                for c in xml::kids(p) {
                    let cmd = match xml::name(c) {
                        "moveTo" => pt_args(c).map(|(x, y)| Cmd::Move(x, y)),
                        "lnTo" => pt_args(c).map(|(x, y)| Cmd::Line(x, y)),
                        "arcTo" => {
                            let a = |k| parse_arg(xml::attr(c, k).unwrap_or("0"));
                            Some(Cmd::Arc(a("wR"), a("hR"), a("stAng"), a("swAng")))
                        }
                        "quadBezTo" | "cubicBezTo" => {
                            let pts: Vec<(Arg, Arg)> = xml::children(c, "pt").filter_map(|p| Some((parse_arg(xml::attr(p, "x")?), parse_arg(xml::attr(p, "y")?)))).collect();
                            match (xml::name(c), pts.as_slice()) {
                                ("quadBezTo", [a, b, ..]) => Some(Cmd::Quad(a.0.clone(), a.1.clone(), b.0.clone(), b.1.clone())),
                                ("cubicBezTo", [a, b, e, ..]) => Some(Cmd::Cubic(a.0.clone(), a.1.clone(), b.0.clone(), b.1.clone(), e.0.clone(), e.1.clone())),
                                _ => None,
                            }
                        }
                        "close" => Some(Cmd::Close),
                        _ => None,
                    };
                    cmds.extend(cmd);
                }
                d.paths.push(PathDef { w: xml::f64a(p, "w").filter(|v| *v > 0.0), h: xml::f64a(p, "h").filter(|v| *v > 0.0), fill, stroke: xml::boola(p, "stroke").unwrap_or(true), cmds });
            }
        }
        d
    }
}

fn presets() -> &'static HashMap<String, GeomDef> {
    static P: OnceLock<HashMap<String, GeomDef>> = OnceLock::new();
    P.get_or_init(|| {
        let mut m = HashMap::new();
        if let Ok(doc) = roxmltree::Document::parse_with_options(PRESETS_XML, xml::parse_options()) {
            for n in doc.root_element().children().filter(|c| c.is_element()) {
                m.insert(n.tag_name().name().to_string(), GeomDef::parse(n));
            }
        }
        m
    })
}

pub fn is_preset(name: &str) -> bool {
    presets().contains_key(name)
}

pub fn preset_names() -> Vec<&'static str> {
    let mut v: Vec<&str> = presets().keys().map(String::as_str).collect();
    v.sort_unstable();
    v
}

struct Env {
    vars: HashMap<String, f64>,
    w: f64,
    h: f64,
}

impl Env {
    fn new(w: f64, h: f64) -> Env {
        let mut vars = HashMap::new();
        let ss = w.min(h);
        let ls = w.max(h);
        for (k, v) in [
            ("w", w),
            ("h", h),
            ("l", 0.0),
            ("t", 0.0),
            ("r", w),
            ("b", h),
            ("hc", w / 2.0),
            ("vc", h / 2.0),
            ("ss", ss),
            ("ls", ls),
            ("cd2", 10_800_000.0),
            ("cd4", 5_400_000.0),
            ("cd8", 2_700_000.0),
            ("3cd4", 16_200_000.0),
            ("3cd8", 8_100_000.0),
            ("5cd8", 13_500_000.0),
            ("7cd8", 18_900_000.0),
        ] {
            vars.insert(k.to_string(), v);
        }
        Env { vars, w, h }
    }

    fn get(&self, name: &str) -> f64 {
        if let Some(v) = self.vars.get(name) {
            return *v;
        }
        // wd2, hd6, ssd8, …
        for (prefix, base) in [("ssd", self.w.min(self.h)), ("wd", self.w), ("hd", self.h)] {
            if let Some(n) = name.strip_prefix(prefix).and_then(|n| n.parse::<f64>().ok()).filter(|n| *n > 0.0) {
                return base / n;
            }
        }
        0.0
    }

    fn arg(&self, a: &Arg) -> f64 {
        match a {
            Arg::Lit(v) => *v,
            Arg::Var(n) => self.get(n),
        }
    }

    fn eval(&self, f: &Formula) -> f64 {
        let a = |i: usize| f.args.get(i).map_or(0.0, |x| self.arg(x));
        let deg = |v: f64| v / 60000.0 * PI / 180.0;
        let r = match f.op.as_str() {
            "*/" => {
                let z = a(2);
                if z == 0.0 { 0.0 } else { a(0) * a(1) / z }
            }
            "+-" => a(0) + a(1) - a(2),
            "+/" => {
                let z = a(2);
                if z == 0.0 { 0.0 } else { (a(0) + a(1)) / z }
            }
            "?:" => {
                if a(0) > 0.0 {
                    a(1)
                } else {
                    a(2)
                }
            }
            "abs" => a(0).abs(),
            "at2" => a(1).atan2(a(0)) * 180.0 / PI * 60000.0,
            "cat2" => a(0) * a(2).atan2(a(1)).cos(),
            "sat2" => a(0) * a(2).atan2(a(1)).sin(),
            "cos" => a(0) * deg(a(1)).cos(),
            "sin" => a(0) * deg(a(1)).sin(),
            "tan" => a(0) * deg(a(1)).tan(),
            "max" => a(0).max(a(1)),
            "min" => a(0).min(a(1)),
            "mod" => (a(0) * a(0) + a(1) * a(1) + a(2) * a(2)).sqrt(),
            "pin" => {
                let (lo, v, hi) = (a(0), a(1), a(2));
                if v < lo {
                    lo
                } else if v > hi {
                    hi
                } else {
                    v
                }
            }
            "sqrt" => a(0).max(0.0).sqrt(),
            _ => a(0),
        };
        if r.is_finite() { r } else { 0.0 }
    }
}

/// Elliptical arc as cubic béziers; angles in radians (parametric).
fn arc_to(pb: &mut PathBuilder, cx: f64, cy: f64, rx: f64, ry: f64, t0: f64, t1: f64) {
    let sweep = t1 - t0;
    let n = ((sweep.abs() / (PI / 2.0)).ceil() as usize).clamp(1, 16);
    let step = sweep / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let mut t = t0;
    for _ in 0..n {
        let (s0, c0) = t.sin_cos();
        let (s1, c1) = (t + step).sin_cos();
        let p1 = (cx + rx * (c0 - k * s0), cy + ry * (s0 + k * c0));
        let p2 = (cx + rx * (c1 + k * s1), cy + ry * (s1 - k * c1));
        let p3 = (cx + rx * c1, cy + ry * s1);
        pb.cubic_to(p1.0 as f32, p1.1 as f32, p2.0 as f32, p2.1 as f32, p3.0 as f32, p3.1 as f32);
        t += step;
    }
}

/// OOXML arc angles are visual angles on the ellipse; convert to the parametric angle.
fn param_angle(rx: f64, ry: f64, visual: f64) -> f64 {
    if rx <= 0.0 || ry <= 0.0 {
        return visual;
    }
    let p = (rx * visual.sin()).atan2(ry * visual.cos());
    // Keep the same turn as the visual angle (atan2 folds into −π..π).
    let turns = ((visual - p) / (2.0 * PI)).round();
    p + turns * 2.0 * PI
}

/// Evaluates a geometry for a `w`×`h` shape. `adjust` = the shape's own `avLst` values.
pub fn evaluate(def: &GeomDef, w: f64, h: f64, adjust: &[(String, f64)]) -> Geometry {
    let mut env = Env::new(w, h);
    for (name, f) in &def.av {
        let v = adjust.iter().find(|(n, _)| n == name).map_or_else(|| env.eval(f), |(_, v)| *v);
        env.vars.insert(name.clone(), v);
    }
    // Adjust values for names without a default (custom geometry, odd files).
    for (n, v) in adjust {
        env.vars.entry(n.clone()).or_insert(*v);
    }
    for (name, f) in &def.gd {
        let v = env.eval(f);
        env.vars.insert(name.clone(), v);
    }
    let text_rect = match &def.rect {
        Some([l, t, r, b]) => (env.arg(l), env.arg(t), env.arg(r), env.arg(b)),
        None => (0.0, 0.0, w, h),
    };
    let mut paths = Vec::new();
    for p in &def.paths {
        let sx = p.w.map_or(1.0, |pw| w / pw);
        let sy = p.h.map_or(1.0, |ph| h / ph);
        let mut pb = PathBuilder::new();
        let mut cur = (0.0f64, 0.0f64);
        let mut start = (0.0f64, 0.0f64);
        let mut open = false;
        // Built in the path's own coordinate space (arcs are defined there), scaled at the end.
        let pt = |env: &Env, x: &Arg, y: &Arg| (env.arg(x), env.arg(y));
        for c in &p.cmds {
            match c {
                Cmd::Move(x, y) => {
                    cur = pt(&env, x, y);
                    start = cur;
                    pb.move_to(cur.0 as f32, cur.1 as f32);
                    open = true;
                }
                Cmd::Line(x, y) => {
                    if !open {
                        pb.move_to(cur.0 as f32, cur.1 as f32);
                        open = true;
                    }
                    cur = pt(&env, x, y);
                    pb.line_to(cur.0 as f32, cur.1 as f32);
                }
                Cmd::Arc(wr, hr, st, sw) => {
                    if !open {
                        pb.move_to(cur.0 as f32, cur.1 as f32);
                        open = true;
                    }
                    let (rx, ry) = (env.arg(wr), env.arg(hr));
                    let st = env.arg(st) / 60000.0 * PI / 180.0;
                    let sw = env.arg(sw) / 60000.0 * PI / 180.0;
                    let t0 = param_angle(rx, ry, st);
                    let mut t1 = param_angle(rx, ry, st + sw);
                    // Same direction and size class as the requested sweep.
                    if sw > 0.0 && t1 < t0 {
                        t1 += 2.0 * PI;
                    } else if sw < 0.0 && t1 > t0 {
                        t1 -= 2.0 * PI;
                    }
                    if sw.abs() >= 2.0 * PI - 1e-9 {
                        t1 = t0 + sw.signum() * 2.0 * PI;
                    }
                    let (cx, cy) = (cur.0 - rx * t0.cos(), cur.1 - ry * t0.sin());
                    if rx.abs() > 1e-9 && ry.abs() > 1e-9 && (t1 - t0).abs() > 1e-12 {
                        arc_to(&mut pb, cx, cy, rx, ry, t0, t1);
                    }
                    cur = (cx + rx * t1.cos(), cy + ry * t1.sin());
                }
                Cmd::Quad(x1, y1, x2, y2) => {
                    if !open {
                        pb.move_to(cur.0 as f32, cur.1 as f32);
                        open = true;
                    }
                    let a = pt(&env, x1, y1);
                    cur = pt(&env, x2, y2);
                    pb.quad_to(a.0 as f32, a.1 as f32, cur.0 as f32, cur.1 as f32);
                }
                Cmd::Cubic(x1, y1, x2, y2, x3, y3) => {
                    if !open {
                        pb.move_to(cur.0 as f32, cur.1 as f32);
                        open = true;
                    }
                    let a = pt(&env, x1, y1);
                    let b = pt(&env, x2, y2);
                    cur = pt(&env, x3, y3);
                    pb.cubic_to(a.0 as f32, a.1 as f32, b.0 as f32, b.1 as f32, cur.0 as f32, cur.1 as f32);
                }
                Cmd::Close => {
                    if open {
                        pb.close();
                    }
                    cur = start;
                    open = false;
                }
            }
        }
        let path = pb.finish().and_then(|p| if sx == 1.0 && sy == 1.0 { Some(p) } else { p.transform(resvg::tiny_skia::Transform::from_scale(sx as f32, sy as f32)) });
        if let Some(path) = path {
            paths.push(GeomPath { path, fill: p.fill, stroke: p.stroke });
        }
    }
    Geometry { paths, text_rect }
}

/// Reads `a:avLst` adjust values of a shape (`<a:gd name="adj" fmla="val 25000"/>`).
pub fn adjust_values(av: Option<N>) -> Vec<(String, f64)> {
    let Some(av) = av else { return Vec::new() };
    xml::children(av, "gd")
        .filter_map(|g| {
            let f = parse_formula(xml::attr(g, "fmla")?);
            let v = match f.args.first() {
                Some(Arg::Lit(v)) if f.op == "val" => *v,
                _ => return None,
            };
            Some((xml::attr(g, "name")?.to_string(), v))
        })
        .collect()
}

/// Geometry of a shape's `spPr`: preset (by name), custom, or a plain rectangle.
pub fn shape_geometry(sp_pr: Option<N>, w: f64, h: f64) -> Geometry {
    if let Some(sp_pr) = sp_pr {
        if let Some(pg) = xml::child(sp_pr, "prstGeom") {
            let name = xml::attr(pg, "prst").unwrap_or("rect");
            if let Some(def) = presets().get(name) {
                return evaluate(def, w, h, &adjust_values(xml::child(pg, "avLst")));
            }
        }
        if let Some(cg) = xml::child(sp_pr, "custGeom") {
            let def = GeomDef::parse(cg);
            if !def.paths.is_empty() {
                return evaluate(&def, w, h, &[]);
            }
        }
    }
    rect_geometry(w, h)
}

pub fn rect_geometry(w: f64, h: f64) -> Geometry {
    let def = presets().get("rect").cloned().unwrap_or_default();
    let g = evaluate(&def, w, h, &[]);
    if g.paths.is_empty() {
        let mut pb = PathBuilder::new();
        if let Some(r) = resvg::tiny_skia::Rect::from_xywh(0.0, 0.0, w.max(1e-3) as f32, h.max(1e-3) as f32) {
            pb.push_rect(r);
        }
        return Geometry { paths: pb.finish().map(|path| vec![GeomPath { path, fill: FillMode::Norm, stroke: true }]).unwrap_or_default(), text_rect: (0.0, 0.0, w, h) };
    }
    g
}

pub fn preset(name: &str, w: f64, h: f64, adjust: &[(String, f64)]) -> Option<Geometry> {
    presets().get(name).map(|d| evaluate(d, w, h, adjust))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_load_and_evaluate() {
        let names = preset_names();
        assert_eq!(names.len(), 187);
        for n in names {
            let g = preset(n, 1000.0, 600.0, &[]).unwrap();
            for p in &g.paths {
                let b = p.path.bounds();
                assert!(b.left().is_finite() && b.right().is_finite(), "{n}");
            }
            // Degenerate sizes must not panic either.
            let _ = preset(n, 0.0, 0.0, &[]);
            let _ = preset(n, 1.0, 1e7, &[("adj".into(), 1e9)]);
        }
    }

    #[test]
    fn rect_and_ellipse() {
        let r = preset("rect", 100.0, 50.0, &[]).unwrap();
        let b = r.paths[0].path.bounds();
        assert_eq!((b.left(), b.top(), b.right(), b.bottom()), (0.0, 0.0, 100.0, 50.0));
        let e = preset("ellipse", 100.0, 50.0, &[]).unwrap();
        let b = e.paths[0].path.bounds();
        assert!((b.left() - 0.0).abs() < 0.5 && (b.right() - 100.0).abs() < 0.5 && (b.bottom() - 50.0).abs() < 0.5, "{b:?}");
        // Ellipse text rect: inscribed rectangle (cos 45°).
        let (l, t, rr, bb) = e.text_rect;
        assert!((l - 14.64).abs() < 0.1 && (t - 7.32).abs() < 0.1 && (rr - 85.36).abs() < 0.1 && (bb - 42.68).abs() < 0.1, "{:?}", e.text_rect);
    }

    #[test]
    fn round_rect_adjust() {
        // adj 50000 on a 100×40 box: corner radius = 20 (half the short side) → text inset.
        let g = preset("roundRect", 100.0, 40.0, &[("adj".into(), 50000.0)]).unwrap();
        let (l, ..) = g.text_rect;
        assert!((l - 20.0 * (1.0 - std::f64::consts::FRAC_1_SQRT_2)).abs() < 0.01, "{l}");
    }

    #[test]
    fn arc_quarter_circle() {
        // pie / arc shapes: the arc preset with default adjusts ends where expected.
        let g = preset("arc", 200.0, 200.0, &[]).unwrap();
        let b = g.paths.iter().find(|p| p.fill == FillMode::None).unwrap().path.bounds();
        // Default arc: from 270° to 0° — the top-right quarter.
        assert!((b.left() - 100.0).abs() < 1.0 && (b.top() - 0.0).abs() < 1.0 && (b.right() - 200.0).abs() < 1.0 && (b.bottom() - 100.0).abs() < 1.0, "{b:?}");
    }

    #[test]
    fn custom_geometry() {
        let x = r#"<custGeom><avLst/><gdLst/><rect l="0" t="0" r="r" b="b"/><pathLst><path w="10" h="10"><moveTo><pt x="0" y="0"/></moveTo><lnTo><pt x="10" y="0"/></lnTo><lnTo><pt x="5" y="10"/></lnTo><close/></path></pathLst></custGeom>"#;
        let d = roxmltree::Document::parse(x).unwrap();
        let g = evaluate(&GeomDef::parse(d.root_element()), 300.0, 100.0, &[]);
        let b = g.paths[0].path.bounds();
        assert_eq!((b.right(), b.bottom()), (300.0, 100.0));
    }
}
