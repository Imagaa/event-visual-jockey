//! EMF and WMF pictures: the common GDI record subset (objects, shapes, polygons, paths,
//! text, DIB bitmaps, window / viewport mapping, world transforms, clip rectangles).
//! EMF+ records in GDI comments are skipped: "dual" files carry the same drawing as EMF.
//! Records are executed once at parse time into device-space draw operations.
use resvg::tiny_skia::{self as sk, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

const MAX_RECORDS: usize = 500_000;
const MAX_POINTS: usize = 2_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Col(pub u8, pub u8, pub u8);

#[derive(Clone, Debug)]
pub struct Font {
    pub face: String,
    /// Logical height: negative = em height, positive = cell height.
    pub height: f64,
    pub weight: i32,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Tenths of a degree, counter-clockwise.
    pub escapement: f64,
}

impl Default for Font {
    fn default() -> Self {
        Font { face: "Arial".into(), height: -12.0, weight: 400, italic: false, underline: false, strike: false, escapement: 0.0 }
    }
}

pub enum Op {
    Fill { path: sk::Path, color: Col, even_odd: bool, clip: Option<sk::Rect> },
    Stroke { path: sk::Path, color: Col, width: f32, dash: Option<Vec<f32>>, clip: Option<sk::Rect> },
    Image { rgba: image::RgbaImage, ts: Transform, clip: Option<sk::Rect> },
    /// Text at a device-space baseline origin; size in device units.
    Text { text: String, font: Font, size: f32, color: Col, x: f32, y: f32, angle: f32, align: u32, clip: Option<sk::Rect> },
}

/// Draws metafile text (implemented by the text engine).
pub trait TextPainter {
    #[allow(clippy::too_many_arguments)]
    fn paint(&self, pm: &mut Pixmap, text: &str, font: &Font, size: f32, color: Col, x: f32, y: f32, angle: f32, align: u32, ts: Transform, clip: Option<&sk::Mask>);
}

pub struct Picture {
    /// Device-space rectangle the picture covers.
    pub frame: sk::Rect,
    pub ops: Vec<Op>,
}

impl Picture {
    pub fn parse(b: &[u8]) -> Option<Picture> {
        if b.len() > 44 && b[0..4] == [1, 0, 0, 0] && &b[40..44] == b" EMF" {
            return parse_emf(b);
        }
        parse_wmf(b)
    }

    pub fn size(&self) -> (f64, f64) {
        (self.frame.width() as f64, self.frame.height() as f64)
    }

    /// Renders into a `w`×`h` pixmap (frame stretched to fill it).
    pub fn render(&self, w: u32, h: u32) -> Option<Pixmap> {
        self.render_with(w, h, None)
    }

    pub fn render_with(&self, w: u32, h: u32, text: Option<&dyn TextPainter>) -> Option<Pixmap> {
        let mut pm = Pixmap::new(w.max(1), h.max(1))?;
        let f = self.frame;
        let ts = Transform::from_scale(w as f32 / f.width().max(1e-3), h as f32 / f.height().max(1e-3)).pre_translate(-f.x(), -f.y());
        let mask_for = |clip: &Option<sk::Rect>| clip.and_then(|r| crate::media::rect_mask(w, h, r, ts));
        for op in &self.ops {
            match op {
                Op::Fill { path, color, even_odd, clip } => {
                    let mut paint = Paint::default();
                    paint.set_color_rgba8(color.0, color.1, color.2, 255);
                    paint.anti_alias = true;
                    pm.fill_path(path, &paint, if *even_odd { FillRule::EvenOdd } else { FillRule::Winding }, ts, mask_for(clip).as_ref());
                }
                Op::Stroke { path, color, width, dash, clip } => {
                    let mut paint = Paint::default();
                    paint.set_color_rgba8(color.0, color.1, color.2, 255);
                    paint.anti_alias = true;
                    let mut st = Stroke { width: *width, ..Default::default() };
                    // Cosmetic pens (width 0/1) stay one device pixel wide.
                    let k = crate::media::scale_of(ts).0 as f32;
                    if *width * k < 1.0 {
                        st.width = 1.0 / k.max(1e-6);
                    }
                    if let Some(d) = dash {
                        st.dash = sk::StrokeDash::new(d.iter().map(|v| v * st.width.max(1e-3)).collect(), 0.0);
                    }
                    pm.stroke_path(path, &paint, &st, ts, mask_for(clip).as_ref());
                }
                Op::Image { rgba, ts: its, clip } => {
                    let mut data = rgba.as_raw().clone();
                    for px in data.chunks_exact_mut(4) {
                        let a = px[3] as u32;
                        for c in &mut px[..3] {
                            *c = ((*c as u32 * a + 127) / 255) as u8;
                        }
                    }
                    if let Some(img) = sk::IntSize::from_wh(rgba.width(), rgba.height()).and_then(|s| Pixmap::from_vec(data, s)) {
                        let paint = sk::PixmapPaint { quality: sk::FilterQuality::Bilinear, ..Default::default() };
                        pm.draw_pixmap(0, 0, img.as_ref(), &paint, ts.pre_concat(*its), mask_for(clip).as_ref());
                    }
                }
                Op::Text { text: s, font, size, color, x, y, angle, align, clip } => {
                    if let Some(tp) = text {
                        tp.paint(&mut pm, s, font, *size, *color, *x, *y, *angle, *align, ts, mask_for(clip).as_ref());
                    }
                }
            }
        }
        Some(pm)
    }
}

// ------------------------------------------------------------------ shared GDI state
#[derive(Clone, Debug)]
enum Obj {
    Pen { style: u32, width: f64, color: Col },
    Brush { style: u32, color: Col },
    Font(Font),
    Other,
}

#[derive(Clone)]
struct Dc {
    pen: (u32, f64, Col),
    brush: Option<Col>,
    font: Font,
    text_color: Col,
    text_align: u32,
    even_odd: bool,
    map_mode: u32,
    win_org: (f64, f64),
    win_ext: (f64, f64),
    vp_org: (f64, f64),
    vp_ext: (f64, f64),
    world: Transform,
    cur: (f64, f64),
    clip: Option<sk::Rect>,
}

impl Default for Dc {
    fn default() -> Self {
        Dc {
            pen: (0, 0.0, Col(0, 0, 0)),
            brush: Some(Col(255, 255, 255)),
            font: Font::default(),
            text_color: Col(0, 0, 0),
            text_align: 0,
            even_odd: true,
            map_mode: 1,
            win_org: (0.0, 0.0),
            win_ext: (1.0, 1.0),
            vp_org: (0.0, 0.0),
            vp_ext: (1.0, 1.0),
            world: Transform::identity(),
            cur: (0.0, 0.0),
            clip: None,
        }
    }
}

struct Gdi {
    dc: Dc,
    saved: Vec<Dc>,
    objects: Vec<Option<Obj>>,
    ops: Vec<Op>,
    path: Option<PathBuilder>,
    points: usize,
    /// Device units per millimetre (fixed map modes).
    dev_per_mm: (f64, f64),
}

impl Gdi {
    fn new(dev_per_mm: (f64, f64)) -> Gdi {
        Gdi { dc: Dc::default(), saved: Vec::new(), objects: Vec::new(), ops: Vec::new(), path: None, points: 0, dev_per_mm }
    }

    /// Page (after world transform) → device scale and offset.
    fn page_to_dev(&self) -> (f64, f64, f64, f64) {
        let d = &self.dc;
        let fixed = |mm_per_unit: f64| (mm_per_unit * self.dev_per_mm.0, -mm_per_unit * self.dev_per_mm.1);
        let (sx, sy) = match d.map_mode {
            2 => fixed(0.1),
            3 => fixed(0.01),
            4 => fixed(0.254),
            5 => fixed(0.0254),
            6 => fixed(25.4 / 1440.0),
            7 | 8 => {
                let sx = if d.win_ext.0 != 0.0 { d.vp_ext.0 / d.win_ext.0 } else { 1.0 };
                let sy = if d.win_ext.1 != 0.0 { d.vp_ext.1 / d.win_ext.1 } else { 1.0 };
                if d.map_mode == 7 {
                    // Isotropic: same magnitude both ways.
                    let m = sx.abs().min(sy.abs());
                    (m * sx.signum(), m * sy.signum())
                } else {
                    (sx, sy)
                }
            }
            _ => (1.0, 1.0),
        };
        (sx, sy, d.vp_org.0 - d.win_org.0 * sx, d.vp_org.1 - d.win_org.1 * sy)
    }

    fn transform(&self) -> Transform {
        let (sx, sy, tx, ty) = self.page_to_dev();
        Transform::from_row(sx as f32, 0.0, 0.0, sy as f32, tx as f32, ty as f32).pre_concat(self.dc.world)
    }

    fn pt(&self, x: f64, y: f64) -> (f32, f32) {
        let mut p = [sk::Point::from_xy(x as f32, y as f32)];
        self.transform().map_points(&mut p);
        (p[0].x, p[0].y)
    }

    fn scale(&self) -> f64 {
        let t = self.transform();
        crate::media::scale_of(t).0
    }

    fn pen_width_dev(&self) -> f32 {
        (self.dc.pen.1 * self.scale()) as f32
    }

    fn add_object(&mut self, slot: Option<usize>, o: Obj) {
        let i = match slot {
            Some(i) => i,
            None => self.objects.iter().position(Option::is_none).unwrap_or(self.objects.len()),
        };
        if i > 65_535 {
            return;
        }
        if self.objects.len() <= i {
            self.objects.resize(i + 1, None);
        }
        self.objects[i] = Some(o);
    }

    fn select(&mut self, idx: u32) {
        if idx & 0x8000_0000 != 0 {
            match idx & 0x7FFF_FFFF {
                0 => self.dc.brush = Some(Col(255, 255, 255)),
                1 => self.dc.brush = Some(Col(192, 192, 192)),
                2 => self.dc.brush = Some(Col(128, 128, 128)),
                3 => self.dc.brush = Some(Col(64, 64, 64)),
                4 => self.dc.brush = Some(Col(0, 0, 0)),
                5 => self.dc.brush = None,
                6 => self.dc.pen = (0, 0.0, Col(255, 255, 255)),
                7 => self.dc.pen = (0, 0.0, Col(0, 0, 0)),
                8 => self.dc.pen = (5, 0.0, Col(0, 0, 0)),
                _ => {}
            }
            return;
        }
        match self.objects.get(idx as usize).cloned().flatten() {
            Some(Obj::Pen { style, width, color }) => self.dc.pen = (style, width, color),
            Some(Obj::Brush { style, color }) => self.dc.brush = if style == 1 { None } else { Some(color) },
            Some(Obj::Font(f)) => self.dc.font = f,
            _ => {}
        }
    }

    fn delete(&mut self, idx: u32) {
        if let Some(s) = self.objects.get_mut(idx as usize) {
            *s = None;
        }
    }

    fn save(&mut self) {
        if self.saved.len() < 1024 {
            self.saved.push(self.dc.clone());
        }
    }

    fn restore(&mut self, rel: i32) {
        let n = if rel < 0 { (-rel) as usize } else { 1 };
        for _ in 0..n {
            if let Some(d) = self.saved.pop() {
                self.dc = d;
            }
        }
    }

    fn dash(&self) -> Option<Vec<f32>> {
        match self.dc.pen.0 & 0xF {
            1 => Some(vec![3.0, 1.0]),
            2 => Some(vec![1.0, 1.0]),
            3 => Some(vec![3.0, 1.0, 1.0, 1.0]),
            4 => Some(vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
            _ => None,
        }
    }

    fn emit(&mut self, path: sk::Path, fill: bool, stroke: bool) {
        let clip = self.dc.clip;
        if fill {
            if let Some(c) = self.dc.brush {
                self.ops.push(Op::Fill { path: path.clone(), color: c, even_odd: self.dc.even_odd, clip });
            }
        }
        if stroke && self.dc.pen.0 & 0xF != 5 {
            let width = self.pen_width_dev();
            self.ops.push(Op::Stroke { path, color: self.dc.pen.2, width, dash: self.dash(), clip });
        }
    }

    /// A finished shape: into the open path bracket, or drawn now.
    fn shape(&mut self, pb: PathBuilder, fill: bool, stroke: bool) {
        if let Some(open) = self.path.as_mut() {
            if let Some(p) = pb.finish() {
                open.push_path(&p);
            }
            return;
        }
        if let Some(p) = pb.finish() {
            self.emit(p, fill, stroke);
        }
    }

    fn poly(&mut self, pts: &[(f64, f64)], close: bool) {
        self.points += pts.len();
        if pts.len() < 2 || self.points > MAX_POINTS {
            return;
        }
        let mut pb = PathBuilder::new();
        let p0 = self.pt(pts[0].0, pts[0].1);
        pb.move_to(p0.0, p0.1);
        for p in &pts[1..] {
            let q = self.pt(p.0, p.1);
            pb.line_to(q.0, q.1);
        }
        if close {
            pb.close();
        }
        self.shape(pb, close, true);
    }

    fn polypoly(&mut self, polys: &[Vec<(f64, f64)>], close: bool) {
        let mut pb = PathBuilder::new();
        for pts in polys {
            self.points += pts.len();
            if pts.len() < 2 || self.points > MAX_POINTS {
                continue;
            }
            let p0 = self.pt(pts[0].0, pts[0].1);
            pb.move_to(p0.0, p0.1);
            for p in &pts[1..] {
                let q = self.pt(p.0, p.1);
                pb.line_to(q.0, q.1);
            }
            if close {
                pb.close();
            }
        }
        self.shape(pb, close, true);
    }

    fn bezier(&mut self, pts: &[(f64, f64)], from_cur: bool) {
        let mut pb = PathBuilder::new();
        let mut it = pts.iter();
        let start = if from_cur {
            self.dc.cur
        } else {
            match it.next() {
                Some(p) => *p,
                None => return,
            }
        };
        let s = self.pt(start.0, start.1);
        pb.move_to(s.0, s.1);
        let rest: Vec<_> = it.collect();
        for c in rest.chunks_exact(3) {
            let a = self.pt(c[0].0, c[0].1);
            let b = self.pt(c[1].0, c[1].1);
            let e = self.pt(c[2].0, c[2].1);
            pb.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
            self.dc.cur = *c[2];
        }
        if let Some(open) = self.path.as_mut() {
            if let Some(p) = pb.finish() {
                append_continuing(open, &p);
            }
            return;
        }
        if let Some(p) = pb.finish() {
            self.emit(p, false, true);
        }
    }

    fn line_to(&mut self, x: f64, y: f64) {
        let a = self.pt(self.dc.cur.0, self.dc.cur.1);
        let b = self.pt(x, y);
        self.dc.cur = (x, y);
        if let Some(open) = self.path.as_mut() {
            if open.is_empty() {
                open.move_to(a.0, a.1);
            }
            open.line_to(b.0, b.1);
            return;
        }
        let mut pb = PathBuilder::new();
        pb.move_to(a.0, a.1);
        pb.line_to(b.0, b.1);
        self.shape(pb, false, true);
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.dc.cur = (x, y);
        let p = self.pt(x, y);
        if let Some(open) = self.path.as_mut() {
            open.move_to(p.0, p.1);
        }
    }

    fn ellipse_path(&self, l: f64, t: f64, r: f64, b: f64) -> PathBuilder {
        let mut pb = PathBuilder::new();
        if let Some(rect) = sk::Rect::from_ltrb(l.min(r) as f32, t.min(b) as f32, l.max(r) as f32, t.max(b) as f32) {
            if let Some(p) = PathBuilder::from_oval(rect) {
                if let Some(p) = p.transform(self.transform()) {
                    pb.push_path(&p);
                }
            }
        }
        pb
    }

    fn rect_path(&self, l: f64, t: f64, r: f64, b: f64) -> PathBuilder {
        let mut pb = PathBuilder::new();
        let pts = [(l, t), (r, t), (r, b), (l, b)];
        let p0 = self.pt(pts[0].0, pts[0].1);
        pb.move_to(p0.0, p0.1);
        for p in &pts[1..] {
            let q = self.pt(p.0, p.1);
            pb.line_to(q.0, q.1);
        }
        pb.close();
        pb
    }

    fn round_rect_path(&self, l: f64, t: f64, r: f64, b: f64, w: f64, h: f64) -> PathBuilder {
        let (l, r) = (l.min(r), l.max(r));
        let (t, b) = (t.min(b), t.max(b));
        let rx = (w / 2.0).min((r - l) / 2.0).max(0.0);
        let ry = (h / 2.0).min((b - t) / 2.0).max(0.0);
        let k = 0.552_284_8;
        let mut pb = PathBuilder::new();
        let ts = self.transform();
        let mut local = PathBuilder::new();
        local.move_to((l + rx) as f32, t as f32);
        local.line_to((r - rx) as f32, t as f32);
        local.cubic_to((r - rx + rx * k) as f32, t as f32, r as f32, (t + ry - ry * k) as f32, r as f32, (t + ry) as f32);
        local.line_to(r as f32, (b - ry) as f32);
        local.cubic_to(r as f32, (b - ry + ry * k) as f32, (r - rx + rx * k) as f32, b as f32, (r - rx) as f32, b as f32);
        local.line_to((l + rx) as f32, b as f32);
        local.cubic_to((l + rx - rx * k) as f32, b as f32, l as f32, (b - ry + ry * k) as f32, l as f32, (b - ry) as f32);
        local.line_to(l as f32, (t + ry) as f32);
        local.cubic_to(l as f32, (t + ry - ry * k) as f32, (l + rx - rx * k) as f32, t as f32, (l + rx) as f32, t as f32);
        local.close();
        if let Some(p) = local.finish().and_then(|p| p.transform(ts)) {
            pb.push_path(&p);
        }
        pb
    }

    /// ARC / CHORD / PIE: ellipse in the box, from the radial through (x1,y1) to (x2,y2), counter-clockwise.
    fn arc_path(&self, bx: (f64, f64, f64, f64), p1: (f64, f64), p2: (f64, f64), kind: u8) -> PathBuilder {
        let (l, t, r, b) = bx;
        let (cx, cy) = ((l + r) / 2.0, (t + b) / 2.0);
        let (rx, ry) = (((r - l) / 2.0).abs(), ((b - t) / 2.0).abs());
        let a1 = (-(p1.1 - cy) / ry.max(1e-9)).atan2((p1.0 - cx) / rx.max(1e-9));
        let mut a2 = (-(p2.1 - cy) / ry.max(1e-9)).atan2((p2.0 - cx) / rx.max(1e-9));
        if a2 <= a1 {
            a2 += 2.0 * std::f64::consts::PI;
        }
        let n = 32;
        let mut local = PathBuilder::new();
        for i in 0..=n {
            let a = a1 + (a2 - a1) * i as f64 / n as f64;
            let (x, y) = (cx + rx * a.cos(), cy - ry * a.sin());
            if i == 0 {
                if kind == 2 {
                    local.move_to(cx as f32, cy as f32);
                    local.line_to(x as f32, y as f32);
                } else {
                    local.move_to(x as f32, y as f32);
                }
            } else {
                local.line_to(x as f32, y as f32);
            }
        }
        if kind > 0 {
            local.close();
        }
        let mut pb = PathBuilder::new();
        if let Some(p) = local.finish().and_then(|p| p.transform(self.transform())) {
            pb.push_path(&p);
        }
        pb
    }

    fn text(&mut self, x: f64, y: f64, s: String) {
        if s.is_empty() {
            return;
        }
        let (px, py) = if self.dc.text_align & 1 != 0 { self.dc.cur } else { (x, y) };
        let p = self.pt(px, py);
        let h = self.dc.font.height;
        let k = crate::media::scale_of(self.transform()).1 as f32;
        // Positive height = cell height ≈ 1.2 × em for typical fonts.
        let em = if h < 0.0 { -h as f32 } else { h as f32 / 1.2 };
        let size = (em * k).max(0.1);
        let t = self.transform();
        let flip = t.sy < 0.0;
        let angle = (self.dc.font.escapement / 10.0) as f32 * if flip { 1.0 } else { -1.0 };
        let clip = self.dc.clip;
        self.ops.push(Op::Text { text: s, font: self.dc.font.clone(), size, color: self.dc.text_color, x: p.0, y: p.1, angle, align: self.dc.text_align, clip });
    }

    fn intersect_clip(&mut self, l: f64, t: f64, r: f64, b: f64) {
        let a = self.pt(l, t);
        let c = self.pt(r, b);
        let Some(new) = sk::Rect::from_ltrb(a.0.min(c.0), a.1.min(c.1), a.0.max(c.0), a.1.max(c.1)) else { return };
        self.dc.clip = Some(match self.dc.clip {
            Some(old) => old.intersect(&new).unwrap_or_else(|| sk::Rect::from_xywh(new.x(), new.y(), 0.001, 0.001).unwrap_or(new)),
            None => new,
        });
    }

    fn dib(&mut self, data: &[u8], dest: (f64, f64, f64, f64), src: (f64, f64, f64, f64)) {
        let Some(img) = decode_dib(data) else { return };
        let (dx, dy, dw, dh) = dest;
        let (sx, sy, sw, sh) = src;
        let (sw, sh) = (if sw == 0.0 { img.width() as f64 } else { sw }, if sh == 0.0 { img.height() as f64 } else { sh });
        let a = self.transform();
        let ts = a.pre_translate(dx as f32, dy as f32).pre_scale((dw / sw) as f32, (dh / sh) as f32).pre_translate(-sx as f32, -sy as f32);
        let clip = self.dc.clip;
        self.ops.push(Op::Image { rgba: img, ts, clip });
    }
}

fn append_continuing(open: &mut PathBuilder, p: &sk::Path) {
    for seg in p.segments() {
        match seg {
            sk::PathSegment::MoveTo(q) => {
                if open.is_empty() {
                    open.move_to(q.x, q.y);
                } else {
                    open.line_to(q.x, q.y);
                }
            }
            sk::PathSegment::LineTo(q) => open.line_to(q.x, q.y),
            sk::PathSegment::QuadTo(a, q) => open.quad_to(a.x, a.y, q.x, q.y),
            sk::PathSegment::CubicTo(a, b, q) => open.cubic_to(a.x, a.y, b.x, b.y, q.x, q.y),
            sk::PathSegment::Close => open.close(),
        }
    }
}

/// BITMAPINFOHEADER + pixels → RGBA (bottom-up handled; 1/4/8/16/24/32 bpp, PNG/JPEG payloads).
pub fn decode_dib(d: &[u8]) -> Option<image::RgbaImage> {
    let r = Rd(d);
    let hsize = r.u32(0)? as usize;
    if hsize == 12 {
        return None;
    }
    let w = r.i32(4)?;
    let h = r.i32(8)?;
    let bpp = r.u16(14)? as u32;
    let comp = r.u32(16)?;
    let clr_used = r.u32(32).unwrap_or(0) as usize;
    if w <= 0 || h == 0 || w > 16384 || h.unsigned_abs() > 16384 {
        return None;
    }
    let (w, top_down, h) = (w as u32, h < 0, h.unsigned_abs());
    let pixels_at = |off: usize| d.get(off..);
    if comp == 4 || comp == 5 {
        let data = pixels_at(hsize)?;
        return image::load_from_memory(data).ok().map(|i| i.to_rgba8());
    }
    let ncolors = if bpp <= 8 { if clr_used > 0 { clr_used.min(256) } else { 1 << bpp } } else { 0 };
    let masks = if comp == 3 && hsize == 40 { 12 } else { 0 };
    let pal_off = hsize + masks;
    let palette: Vec<[u8; 3]> = (0..ncolors).filter_map(|i| d.get(pal_off + i * 4..pal_off + i * 4 + 3).map(|c| [c[2], c[1], c[0]])).collect();
    let bits_off = pal_off + ncolors * 4;
    let stride = ((w as usize * bpp as usize).div_ceil(32)) * 4;
    let bits = pixels_at(bits_off)?;
    if bits.len() < stride * (h as usize).saturating_sub(1) + (w as usize * bpp as usize).div_ceil(8) {
        return None;
    }
    let mut img = image::RgbaImage::new(w, h);
    let mut any_alpha = false;
    for y in 0..h {
        let row = if top_down { y } else { h - 1 - y } as usize;
        let line = &bits[row * stride..];
        for x in 0..w as usize {
            let px = match bpp {
                1 | 4 | 8 => {
                    let bit = x * bpp as usize;
                    let byte = *line.get(bit / 8)?;
                    let idx = (byte >> (8 - bpp as usize - bit % 8)) & ((1u16 << bpp) - 1) as u8;
                    let c = palette.get(idx as usize).copied().unwrap_or([0, 0, 0]);
                    [c[0], c[1], c[2], 255]
                }
                16 => {
                    let v = u16::from_le_bytes([*line.get(x * 2)?, *line.get(x * 2 + 1)?]);
                    let f = |v: u16| ((v as u32 * 255) / 31) as u8;
                    [f((v >> 10) & 31), f((v >> 5) & 31), f(v & 31), 255]
                }
                24 => [*line.get(x * 3 + 2)?, *line.get(x * 3 + 1)?, *line.get(x * 3)?, 255],
                32 => {
                    let a = *line.get(x * 4 + 3)?;
                    any_alpha |= a != 0;
                    [*line.get(x * 4 + 2)?, *line.get(x * 4 + 1)?, *line.get(x * 4)?, a]
                }
                _ => return None,
            };
            img.put_pixel(x as u32, y, image::Rgba(px));
        }
    }
    if bpp == 32 && !any_alpha {
        for p in img.pixels_mut() {
            p.0[3] = 255;
        }
    }
    Some(img)
}

struct Rd<'a>(&'a [u8]);

impl Rd<'_> {
    fn u16(&self, o: usize) -> Option<u16> {
        Some(u16::from_le_bytes(self.0.get(o..o + 2)?.try_into().ok()?))
    }
    fn i16(&self, o: usize) -> Option<i16> {
        Some(i16::from_le_bytes(self.0.get(o..o + 2)?.try_into().ok()?))
    }
    fn u32(&self, o: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.0.get(o..o + 4)?.try_into().ok()?))
    }
    fn i32(&self, o: usize) -> Option<i32> {
        Some(i32::from_le_bytes(self.0.get(o..o + 4)?.try_into().ok()?))
    }
    fn f32(&self, o: usize) -> Option<f32> {
        Some(f32::from_le_bytes(self.0.get(o..o + 4)?.try_into().ok()?)).filter(|v| v.is_finite())
    }
}

fn colorref(v: u32) -> Col {
    Col(v as u8, (v >> 8) as u8, (v >> 16) as u8)
}

fn utf16(d: &[u8], off: usize, n: usize) -> String {
    let n = n.min(32_768);
    let units: Vec<u16> = (0..n).filter_map(|i| d.get(off + i * 2..off + i * 2 + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))).collect();
    String::from_utf16_lossy(&units).trim_end_matches('\0').to_string()
}

fn logfont_w(r: &Rd, o: usize) -> Font {
    Font {
        height: r.i32(o).unwrap_or(-12) as f64,
        escapement: r.i32(o + 8).unwrap_or(0) as f64,
        weight: r.i32(o + 16).unwrap_or(400),
        italic: r.0.get(o + 20).copied().unwrap_or(0) != 0,
        underline: r.0.get(o + 21).copied().unwrap_or(0) != 0,
        strike: r.0.get(o + 22).copied().unwrap_or(0) != 0,
        face: utf16(r.0, o + 28, 32),
    }
}

// ------------------------------------------------------------------ EMF
fn parse_emf(b: &[u8]) -> Option<Picture> {
    let r = Rd(b);
    let bounds = (r.i32(8)?, r.i32(12)?, r.i32(16)?, r.i32(20)?);
    let frame = (r.i32(24)? as f64, r.i32(28)? as f64, r.i32(32)? as f64, r.i32(36)? as f64);
    let dev = (r.i32(72).unwrap_or(1920) as f64, r.i32(76).unwrap_or(1080) as f64);
    let mm = (r.i32(80).unwrap_or(508) as f64, r.i32(84).unwrap_or(286) as f64);
    let dev_per_mm = (if mm.0 > 0.0 { dev.0 / mm.0 } else { 3.78 }, if mm.1 > 0.0 { dev.1 / mm.1 } else { 3.78 });
    // The frame (0.01 mm) in device units; the bounds as fallback.
    let fr = sk::Rect::from_ltrb((frame.0 / 100.0 * dev_per_mm.0) as f32, (frame.1 / 100.0 * dev_per_mm.1) as f32, (frame.2 / 100.0 * dev_per_mm.0) as f32, (frame.3 / 100.0 * dev_per_mm.1) as f32)
        .filter(|f| f.width() > 0.5 && f.height() > 0.5)
        .or_else(|| sk::Rect::from_ltrb(bounds.0 as f32, bounds.1 as f32, bounds.2 as f32 + 1.0, bounds.3 as f32 + 1.0))?;
    let mut g = Gdi::new(dev_per_mm);
    let mut off = 0usize;
    for _ in 0..MAX_RECORDS {
        let (Some(ty), Some(size)) = (r.u32(off), r.u32(off + 4)) else { break };
        let size = size as usize;
        if size < 8 || off + size > b.len() {
            break;
        }
        let rec = &b[off..off + size];
        emf_record(&mut g, ty, rec);
        if ty == 14 {
            break;
        }
        off += size;
    }
    Some(Picture { frame: fr, ops: g.ops })
}

fn emf_record(g: &mut Gdi, ty: u32, rec: &[u8]) {
    let r = Rd(rec);
    let pts32 = |off: usize, n: usize| -> Vec<(f64, f64)> { (0..n.min((rec.len().saturating_sub(off)) / 8)).filter_map(|i| Some((r.i32(off + i * 8)? as f64, r.i32(off + i * 8 + 4)? as f64))).collect() };
    let pts16 = |off: usize, n: usize| -> Vec<(f64, f64)> { (0..n.min((rec.len().saturating_sub(off)) / 4)).filter_map(|i| Some((r.i16(off + i * 4)? as f64, r.i16(off + i * 4 + 2)? as f64))).collect() };
    let rectl = |o: usize| -> Option<(f64, f64, f64, f64)> { Some((r.i32(o)? as f64, r.i32(o + 4)? as f64, r.i32(o + 8)? as f64, r.i32(o + 12)? as f64)) };
    match ty {
        // Polygons / polylines (32-bit and 16-bit points).
        2 | 3 | 4 | 5 | 6 | 85 | 86 | 87 | 88 | 89 => {
            let n = r.u32(24).unwrap_or(0) as usize;
            let small = ty >= 85;
            let pts = if small { pts16(28, n) } else { pts32(28, n) };
            match ty {
                3 | 86 => g.poly(&pts, true),
                4 | 87 => g.poly(&pts, false),
                2 | 85 => g.bezier(&pts, false),
                5 | 88 => g.bezier(&pts, true),
                _ => {
                    for p in pts {
                        g.line_to(p.0, p.1);
                    }
                }
            }
        }
        7 | 8 | 90 | 91 => {
            let npolys = r.u32(24).unwrap_or(0) as usize;
            let total = r.u32(28).unwrap_or(0) as usize;
            if npolys > 100_000 {
                return;
            }
            let counts: Vec<usize> = (0..npolys).filter_map(|i| r.u32(32 + i * 4).map(|v| v as usize)).collect();
            let start = 32 + npolys * 4;
            let small = ty >= 90;
            let all = if small { pts16(start, total) } else { pts32(start, total) };
            let mut polys = Vec::new();
            let mut i = 0;
            for c in counts {
                let end = (i + c).min(all.len());
                polys.push(all[i..end].to_vec());
                i = end;
            }
            g.polypoly(&polys, ty == 8 || ty == 91);
        }
        9 => g.dc.win_ext = (r.i32(8).unwrap_or(1) as f64, r.i32(12).unwrap_or(1) as f64),
        10 => g.dc.win_org = (r.i32(8).unwrap_or(0) as f64, r.i32(12).unwrap_or(0) as f64),
        11 => g.dc.vp_ext = (r.i32(8).unwrap_or(1) as f64, r.i32(12).unwrap_or(1) as f64),
        12 => g.dc.vp_org = (r.i32(8).unwrap_or(0) as f64, r.i32(12).unwrap_or(0) as f64),
        17 => g.dc.map_mode = r.u32(8).unwrap_or(1),
        19 => g.dc.even_odd = r.u32(8).unwrap_or(1) == 1,
        22 => g.dc.text_align = r.u32(8).unwrap_or(0),
        24 => g.dc.text_color = colorref(r.u32(8).unwrap_or(0)),
        27 => g.move_to(r.i32(8).unwrap_or(0) as f64, r.i32(12).unwrap_or(0) as f64),
        54 => g.line_to(r.i32(8).unwrap_or(0) as f64, r.i32(12).unwrap_or(0) as f64),
        30 => {
            if let Some((l, t, rr, bb)) = rectl(8) {
                g.intersect_clip(l, t, rr, bb);
            }
        }
        33 => g.save(),
        34 => g.restore(r.i32(8).unwrap_or(-1)),
        35 | 36 => {
            let m = (r.f32(8), r.f32(12), r.f32(16), r.f32(20), r.f32(24), r.f32(28));
            let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = m else { return };
            let x = Transform::from_row(a, b, c, d, e, f);
            if ty == 35 {
                g.dc.world = x;
            } else {
                match r.u32(32).unwrap_or(1) {
                    1 => g.dc.world = Transform::identity(),
                    2 => g.dc.world = g.dc.world.pre_concat(x),
                    3 => g.dc.world = g.dc.world.post_concat(x),
                    4 => g.dc.world = x,
                    _ => {}
                }
            }
        }
        37 => g.select(r.u32(8).unwrap_or(0)),
        38 => {
            let ih = r.u32(8).unwrap_or(0) as usize;
            g.add_object(Some(ih), Obj::Pen { style: r.u32(12).unwrap_or(0), width: r.i32(16).unwrap_or(0) as f64, color: colorref(r.u32(24).unwrap_or(0)) });
        }
        95 => {
            // EXTCREATEPEN: ihPen, offBmi, cbBmi, offBits, cbBits, LOGPEN_EX(style, width, brushStyle, color, …)
            let ih = r.u32(8).unwrap_or(0) as usize;
            let style = r.u32(28).unwrap_or(0);
            let width = r.u32(32).unwrap_or(0) as f64;
            let color = colorref(r.u32(40).unwrap_or(0));
            g.add_object(Some(ih), Obj::Pen { style, width, color });
        }
        39 => {
            let ih = r.u32(8).unwrap_or(0) as usize;
            g.add_object(Some(ih), Obj::Brush { style: r.u32(12).unwrap_or(0), color: colorref(r.u32(16).unwrap_or(0)) });
        }
        93 | 94 => {
            // CREATEMONOBRUSH / CREATEDIBPATTERNBRUSHPT: approximate with a mid grey.
            let ih = r.u32(8).unwrap_or(0) as usize;
            g.add_object(Some(ih), Obj::Brush { style: 0, color: Col(128, 128, 128) });
        }
        40 => g.delete(r.u32(8).unwrap_or(u32::MAX)),
        82 => {
            let ih = r.u32(8).unwrap_or(0) as usize;
            g.add_object(Some(ih), Obj::Font(logfont_w(&r, 12)));
        }
        42 => {
            if let Some((l, t, rr, bb)) = rectl(8) {
                let pb = g.ellipse_path(l, t, rr, bb);
                g.shape(pb, true, true);
            }
        }
        43 => {
            if let Some((l, t, rr, bb)) = rectl(8) {
                let pb = g.rect_path(l, t, rr, bb);
                g.shape(pb, true, true);
            }
        }
        44 => {
            if let Some((l, t, rr, bb)) = rectl(8) {
                let pb = g.round_rect_path(l, t, rr, bb, r.i32(24).unwrap_or(0) as f64, r.i32(28).unwrap_or(0) as f64);
                g.shape(pb, true, true);
            }
        }
        45..=47 | 55 => {
            if let Some(bx) = rectl(8) {
                let p1 = (r.i32(24).unwrap_or(0) as f64, r.i32(28).unwrap_or(0) as f64);
                let p2 = (r.i32(32).unwrap_or(0) as f64, r.i32(36).unwrap_or(0) as f64);
                let kind = match ty {
                    46 => 1,
                    47 => 2,
                    _ => 0,
                };
                let pb = g.arc_path(bx, p1, p2, kind);
                g.shape(pb, kind > 0, true);
            }
        }
        59 => g.path = Some(PathBuilder::new()),
        60 => {}
        61 => {
            if let Some(p) = g.path.as_mut() {
                p.close();
            }
        }
        68 => g.path = None,
        62..=64 => {
            if let Some(p) = g.path.take().and_then(PathBuilder::finish) {
                g.emit(p, ty != 64, ty != 62);
            }
        }
        // Bitmaps: BITBLT / STRETCHBLT / STRETCHDIBITS / SETDIBITSTODEVICE.
        76 | 77 => {
            let (Some(dx), Some(dy), Some(cx), Some(cy)) = (r.i32(24), r.i32(28), r.i32(32), r.i32(36)) else { return };
            let sx = r.i32(44).unwrap_or(0) as f64;
            let sy = r.i32(48).unwrap_or(0) as f64;
            let off_bmi = r.u32(84).unwrap_or(0) as usize;
            let (sw, sh) = if ty == 77 { (r.i32(100).unwrap_or(0) as f64, r.i32(104).unwrap_or(0) as f64) } else { (cx as f64, cy as f64) };
            if off_bmi >= 8 && off_bmi < rec.len() {
                g.dib(&rec[off_bmi..], (dx as f64, dy as f64, cx as f64, cy as f64), (sx, sy, sw, sh));
            } else if ty == 76 && off_bmi == 0 {
                // PATCOPY-style fill with the current brush.
                let pb = g.rect_path(dx as f64, dy as f64, (dx + cx) as f64, (dy + cy) as f64);
                g.shape(pb, true, false);
            }
        }
        81 => {
            let (Some(dx), Some(dy)) = (r.i32(24), r.i32(28)) else { return };
            let (sx, sy, sw, sh) = (r.i32(32).unwrap_or(0) as f64, r.i32(36).unwrap_or(0) as f64, r.i32(40).unwrap_or(0) as f64, r.i32(44).unwrap_or(0) as f64);
            let off_bmi = r.u32(48).unwrap_or(0) as usize;
            let (cx, cy) = (r.i32(72).unwrap_or(0) as f64, r.i32(76).unwrap_or(0) as f64);
            if off_bmi >= 8 && off_bmi < rec.len() {
                // offBits is relative to the record; rebuild a packed DIB when not contiguous.
                let cb_bmi = r.u32(52).unwrap_or(0) as usize;
                let off_bits = r.u32(56).unwrap_or(0) as usize;
                let cb_bits = r.u32(60).unwrap_or(0) as usize;
                let packed: Vec<u8> = match (rec.get(off_bmi..off_bmi + cb_bmi), rec.get(off_bits..off_bits.saturating_add(cb_bits))) {
                    (Some(a), Some(bits)) => [a, bits].concat(),
                    _ => return,
                };
                // SRC height may be negative relative to a bottom-up DIB.
                let sy = if sh < 0.0 { sy + sh } else { sy };
                g.dib(&packed, (dx as f64, dy as f64, cx, cy), (sx, sy, sw.abs(), sh.abs()));
            }
        }
        83 | 84 => {
            // EXTTEXTOUT: bounds(16) iGraphicsMode exScale eyScale, EMRTEXT{ref x,y; nChars; offString; options; rect; offDx}
            let (Some(x), Some(y), Some(n), Some(off)) = (r.i32(36), r.i32(40), r.u32(44), r.u32(48)) else { return };
            let s = if ty == 84 { utf16(rec, off as usize, n as usize) } else { rec.get(off as usize..(off as usize).saturating_add(n as usize)).map(|b| b.iter().map(|&c| c as char).collect()).unwrap_or_default() };
            g.text(x as f64, y as f64, s);
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ WMF
fn parse_wmf(b: &[u8]) -> Option<Picture> {
    let r = Rd(b);
    let mut off = 0;
    let mut frame = None;
    let mut g = Gdi::new((3.78, 3.78));
    if r.u32(0)? == 0x9AC6_CDD7 {
        let (l, t, rr, bb) = (r.i16(6)? as f64, r.i16(8)? as f64, r.i16(10)? as f64, r.i16(12)? as f64);
        let inch = r.u16(14)?.max(1) as f64;
        // Device units = 1/96 inch.
        let k = 96.0 / inch;
        frame = sk::Rect::from_ltrb((l.min(rr) * k) as f32, (t.min(bb) * k) as f32, (l.max(rr) * k) as f32, (t.max(bb) * k) as f32);
        g.dc.map_mode = 8;
        g.dc.win_org = (l, t);
        g.dc.win_ext = (rr - l, bb - t);
        g.dc.vp_org = ((l.min(rr)) * k, (t.min(bb)) * k);
        g.dc.vp_ext = ((rr - l).abs() * k, (bb - t).abs() * k);
        off = 22;
    }
    let hsize = r.u16(off + 2)? as usize * 2;
    if hsize != 18 {
        return None;
    }
    off += hsize;
    let mut placeable_window_set = false;
    for _ in 0..MAX_RECORDS {
        let (Some(size), Some(func)) = (r.u32(off), r.u16(off + 4)) else { break };
        let size = size as usize * 2;
        if size < 6 || off + size > b.len() {
            break;
        }
        let rec = &b[off..off + size];
        if func == 0 {
            break;
        }
        if func == 0x020C && frame.is_some() && !placeable_window_set {
            // The file's own window extent: keep the placeable bbox → device mapping.
            placeable_window_set = true;
        }
        wmf_record(&mut g, func, rec, frame.is_some());
        off += size;
    }
    let frame = frame.or_else(|| {
        // No placeable header: the window extent is the picture.
        let (ox, oy) = g.dc.win_org;
        let (ex, ey) = g.dc.win_ext;
        sk::Rect::from_ltrb(ox.min(ox + ex) as f32, oy.min(oy + ey) as f32, ox.max(ox + ex) as f32, oy.max(oy + ey) as f32)
    })?;
    Some(Picture { frame, ops: g.ops })
}

fn wmf_record(g: &mut Gdi, func: u16, rec: &[u8], placeable: bool) {
    let r = Rd(rec);
    let w = |i: usize| r.i16(6 + i * 2).unwrap_or(0) as f64;
    let pts = |off: usize, n: usize| -> Vec<(f64, f64)> { (0..n.min(rec.len().saturating_sub(off) / 4)).filter_map(|i| Some((r.i16(off + i * 4)? as f64, r.i16(off + i * 4 + 2)? as f64))).collect() };
    let color = |o: usize| colorref(r.u32(o).unwrap_or(0));
    match func {
        0x020B => {
            // With a placeable header the bbox defines the mapping; the window still moves the origin.
            if !placeable {
                g.dc.win_org = (w(1), w(0));
            } else {
                g.dc.win_org = (w(1), w(0));
            }
        }
        0x020C => {
            g.dc.win_ext = (w(1), w(0));
            if placeable {
                g.dc.map_mode = 8;
            }
        }
        0x020D => g.dc.vp_org = (w(1), w(0)),
        0x020E => g.dc.vp_ext = (w(1), w(0)),
        0x0103 => {
            if !placeable {
                g.dc.map_mode = w(0) as u32;
            }
        }
        0x0106 => g.dc.even_odd = w(0) as i32 == 1,
        0x012E => g.dc.text_align = w(0) as u16 as u32,
        0x0209 => g.dc.text_color = color(6),
        0x001E => g.save(),
        0x0127 => g.restore(w(0) as i32),
        0x0214 => g.move_to(w(1), w(0)),
        0x0213 => g.line_to(w(1), w(0)),
        0x0416 => g.intersect_clip(w(3), w(2), w(1), w(0)),
        0x041B => {
            let pb = g.rect_path(w(3), w(2), w(1), w(0));
            g.shape(pb, true, true);
        }
        0x0418 => {
            let pb = g.ellipse_path(w(3), w(2), w(1), w(0));
            g.shape(pb, true, true);
        }
        0x061C => {
            let pb = g.round_rect_path(w(5), w(4), w(3), w(2), w(1), w(0));
            g.shape(pb, true, true);
        }
        0x0817 | 0x081A | 0x0830 => {
            let bx = (w(7), w(6), w(5), w(4));
            let p1 = (w(3), w(2));
            let p2 = (w(1), w(0));
            let kind = match func {
                0x0830 => 1,
                0x081A => 2,
                _ => 0,
            };
            let pb = g.arc_path(bx, p1, p2, kind);
            g.shape(pb, kind > 0, true);
        }
        0x0324 | 0x0325 => {
            let n = r.u16(6).unwrap_or(0) as usize;
            let p = pts(8, n);
            g.poly(&p, func == 0x0324);
        }
        0x0538 => {
            let n = r.u16(6).unwrap_or(0) as usize;
            if n > 10_000 {
                return;
            }
            let counts: Vec<usize> = (0..n).filter_map(|i| r.u16(8 + i * 2).map(|v| v as usize)).collect();
            let mut off = 8 + n * 2;
            let mut polys = Vec::new();
            for c in counts {
                polys.push(pts(off, c));
                off += c * 4;
            }
            g.polypoly(&polys, true);
        }
        0x012D => g.select(w(0) as u16 as u32),
        0x01F0 => g.delete(w(0) as u16 as u32),
        0x02FA => {
            let style = r.u16(6).unwrap_or(0) as u32;
            let width = r.i16(8).unwrap_or(0) as f64;
            g.add_object(None, Obj::Pen { style, width, color: color(12) });
        }
        0x02FC => {
            let style = r.u16(6).unwrap_or(0) as u32;
            g.add_object(None, Obj::Brush { style, color: color(8) });
        }
        0x0142 | 0x01F9 | 0x00F7 | 0x06FF | 0x01F8 | 0x02F9 | 0x0322 => {
            // Pattern brushes, palettes, regions: keep the object table aligned.
            let o = if func == 0x0142 { Obj::Brush { style: 0, color: Col(128, 128, 128) } } else { Obj::Other };
            g.add_object(None, o);
        }
        0x02FB => {
            let face_bytes = rec.get(24..).unwrap_or(&[]);
            let face: String = face_bytes.iter().take(32).take_while(|&&c| c != 0).map(|&c| c as char).collect();
            g.add_object(None, Obj::Font(Font {
                height: r.i16(6).unwrap_or(-12) as f64,
                escapement: r.i16(10).unwrap_or(0) as f64,
                weight: r.i16(14).unwrap_or(400) as i32,
                italic: rec.get(16).copied().unwrap_or(0) != 0,
                underline: rec.get(17).copied().unwrap_or(0) != 0,
                strike: rec.get(18).copied().unwrap_or(0) != 0,
                face: if face.is_empty() { "Arial".into() } else { face },
            }));
        }
        0x0521 => {
            let n = r.u16(6).unwrap_or(0) as usize;
            let s: String = rec.get(8..8 + n).unwrap_or(&[]).iter().map(|&c| c as char).collect();
            let o = 8 + n.div_ceil(2) * 2;
            let (y, x) = (r.i16(o).unwrap_or(0) as f64, r.i16(o + 2).unwrap_or(0) as f64);
            g.text(x, y, s);
        }
        0x0A32 => {
            let (y, x) = (w(0), w(1));
            let n = r.u16(10).unwrap_or(0) as usize;
            let opts = r.u16(12).unwrap_or(0);
            let off = 14 + if opts & 0x0006 != 0 { 8 } else { 0 };
            let s: String = rec.get(off..off + n).unwrap_or(&[]).iter().map(|&c| c as char).collect();
            g.text(x, y, s);
        }
        0x0F43 => {
            // STRETCHDIB: rop(4) usage srcH srcW srcY srcX destH destW destY destX DIB
            let (sh, sw, sy, sx) = (w(3), w(4), w(5), w(6));
            let (dh, dw, dy, dx) = (w(7), w(8), w(9), w(10));
            if let Some(dib) = rec.get(28..) {
                g.dib(dib, (dx, dy, dw, dh), (sx, sy, sw, sh));
            }
        }
        0x0B41 => {
            // DIBSTRETCHBLT: rop(4) srcH srcW srcY srcX destH destW destY destX DIB
            let (sh, sw, sy, sx) = (w(2), w(3), w(4), w(5));
            let (dh, dw, dy, dx) = (w(6), w(7), w(8), w(9));
            if let Some(dib) = rec.get(26..) {
                g.dib(dib, (dx, dy, dw, dh), (sx, sy, sw, sh));
            }
        }
        0x0940 => {
            // DIBBITBLT: rop(4) srcY srcX height width destY destX DIB
            let (sy, sx, h, wd, dy, dx) = (w(2), w(3), w(4), w(5), w(6), w(7));
            if let Some(dib) = rec.get(22..) {
                g.dib(dib, (dx, dy, wd, h), (sx, sy, wd, h));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(t: u32, payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&t.to_le_bytes());
        v.extend_from_slice(&((8 + payload.len()) as u32).to_le_bytes());
        v.extend_from_slice(payload);
        v
    }

    fn le(vals: &[i32]) -> Vec<u8> {
        vals.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn emf(body: &[u8]) -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(&le(&[1, 88, 0, 0, 100, 100, 0, 0, 2646, 2646]));
        h.extend_from_slice(&0x464D_4520u32.to_le_bytes());
        h.extend_from_slice(&le(&[0x10000, 0, 0, 0]));
        h.extend_from_slice(&le(&[0, 0, 0]));
        h.extend_from_slice(&le(&[1920, 1080, 508, 286]));
        assert_eq!(h.len(), 88);
        [h, body.to_vec(), rec(14, &le(&[0, 16, 20]))].concat()
    }

    #[test]
    fn emf_rectangle_fills_with_the_selected_brush() {
        let body = [rec(39, &le(&[1, 0, 0x0000FF, 0])), rec(37, &le(&[1])), rec(37, &le(&[0x8000_0008u32 as i32])), rec(43, &le(&[0, 0, 50, 50]))].concat();
        let pic = Picture::parse(&emf(&body)).unwrap();
        assert_eq!(pic.ops.len(), 1, "null pen: fill only");
        let pm = pic.render(100, 100).unwrap();
        // Inside the rectangle: red (COLORREF 0x0000FF = red).
        let px = pm.pixel(10, 10).unwrap();
        assert!(px.red() > 200 && px.blue() < 30, "{px:?}");
    }

    #[test]
    fn truncated_or_garbage_metafiles_do_not_panic() {
        let good = emf(&rec(43, &le(&[0, 0, 50, 50])));
        for cut in 0..good.len() {
            let _ = Picture::parse(&good[..cut]).map(|p| p.render(16, 16));
        }
        let mut junk = good.clone();
        for (i, b) in junk.iter_mut().enumerate().skip(88) {
            *b = (i * 37 % 251) as u8;
        }
        let _ = Picture::parse(&junk).map(|p| p.render(16, 16));
        assert!(Picture::parse(b"nothing").is_none());
    }

    #[test]
    fn emf_text_is_drawn_at_its_size() {
        // EXTCREATEFONTINDIRECTW (em height 20), SELECTOBJECT, EXTTEXTOUTW "II" at (10, 60).
        let mut font = le(&[2, -20, 0, 0, 0, 400]);
        font.extend_from_slice(&[0; 8]);
        font.extend("Arial".encode_utf16().flat_map(|u| u.to_le_bytes()));
        font.resize(4 + 92, 0);
        let mut text = le(&[0, 0, 0, 0, 1]);
        text.extend_from_slice(&1.0f32.to_le_bytes());
        text.extend_from_slice(&1.0f32.to_le_bytes());
        text.extend(le(&[10, 60, 2, 76, 0, 0, 0, 0, 0, 0]));
        text.extend("II".encode_utf16().flat_map(|u| u.to_le_bytes()));
        let body = [rec(82, &font), rec(37, &le(&[2])), rec(22, &le(&[24])), rec(84, &text)].concat();
        let pic = Picture::parse(&emf(&body)).unwrap();
        let fonts = crate::text::fonts::FontStore::new(&crate::text::fonts::FontOptions { dirs: crate::text::fonts::default_font_dirs(), system: false });
        let pm = pic.render_with(100, 100, Some(&crate::text::draw::MetaText { fonts: &fonts })).unwrap();
        let ink: Vec<(u32, u32)> = (0..100u32).flat_map(|y| (0..100u32).map(move |x| (x, y))).filter(|(x, y)| pm.pixel(*x, *y).unwrap().alpha() > 128).collect();
        assert!(!ink.is_empty(), "text drawn");
        let (top, bottom) = (ink.iter().map(|p| p.1).min().unwrap(), ink.iter().map(|p| p.1).max().unwrap());
        // Baseline at y=60; cap height of 20-unit Arial ≈ 14.
        assert!(bottom <= 61 && bottom >= 58 && top >= 42 && top <= 50, "glyph rows {top}..{bottom}");
    }

    #[test]
    fn dib_24bit_bottom_up() {
        let mut d = le(&[40, 2, 2]);
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&24u16.to_le_bytes());
        d.extend_from_slice(&le(&[0, 0, 0, 0, 0, 0]));
        // bottom row: blue, green; top row: red, white (BGR, rows padded to 8 bytes)
        d.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0]);
        let img = decode_dib(&d).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 0, 255, 255]);
    }

}
