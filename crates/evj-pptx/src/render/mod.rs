//! Slide rendering: background, master / layout / slide shapes with placeholder inheritance,
//! shapes, pictures, groups, tables, SmartArt drawings, text bodies and shadows.
pub mod paint;
pub mod table;

use crate::color::{self, ColorCtx, Rgba};
use crate::deck::{Deck, SlideRef};
use crate::geom::{self, FillMode};
use crate::media::{self, Media};
use crate::text::draw::{MetaText, TextPaints};
use crate::text::fonts::FontStore;
use crate::text::layout::{self as tl, Align, Caps, Frame, InBullet, InPara, InRun, Laid, RunStyle};
use crate::text::props::{self, Autofit, BodyProps, BuColor, BuFont, BuSize, Bullet, PProps, RProps, Spacing};
use crate::theme::Theme;
use crate::xml::{self, N};
use paint::{Fill, Line};
use resvg::tiny_skia::{self as sk, Pixmap, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Master,
    Layout,
    Slide,
}

/// A top-level drawable of the slide (in z-order): its node and the part its relationships use.
#[derive(Clone)]
pub struct Item<'a> {
    pub node: N<'a>,
    pub part: String,
    pub level: Level,
    /// `cNvPr id` (animation target).
    pub id: Option<u32>,
}

/// What to draw of an item.
#[derive(Clone, Default)]
pub struct Opts {
    /// Only these paragraphs of the text body (None = all).
    pub paras: Option<Vec<usize>>,
    pub no_text: bool,
    pub no_body: bool,
}

impl Opts {
    pub fn all() -> Opts {
        Opts::default()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Xfrm {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub rot: f64,
    pub flip_h: bool,
    pub flip_v: bool,
    pub ch: Option<(f64, f64, f64, f64)>,
}

pub fn parse_xfrm(n: N) -> Option<Xfrm> {
    let off = xml::child(n, "off");
    let ext = xml::child(n, "ext");
    let clampv = |v: f64| v.clamp(-1e9, 1e9);
    let mut x = Xfrm {
        x: off.and_then(|o| xml::f64a(o, "x")).map_or(0.0, clampv),
        y: off.and_then(|o| xml::f64a(o, "y")).map_or(0.0, clampv),
        w: ext.and_then(|e| xml::f64a(e, "cx")).map_or(0.0, |v| v.clamp(0.0, 1e9)),
        h: ext.and_then(|e| xml::f64a(e, "cy")).map_or(0.0, |v| v.clamp(0.0, 1e9)),
        rot: xml::f64a(n, "rot").unwrap_or(0.0) / 60000.0,
        flip_h: xml::boola(n, "flipH").unwrap_or(false),
        flip_v: xml::boola(n, "flipV").unwrap_or(false),
        ch: None,
    };
    if let (Some(co), Some(ce)) = (xml::child(n, "chOff"), xml::child(n, "chExt")) {
        x.ch = Some((xml::f64a(co, "x").map_or(0.0, clampv), xml::f64a(co, "y").map_or(0.0, clampv), xml::f64a(ce, "cx").unwrap_or(0.0).clamp(0.0, 1e9), xml::f64a(ce, "cy").unwrap_or(0.0).clamp(0.0, 1e9)));
    }
    (off.is_some() || ext.is_some()).then_some(x)
}

/// Shape-local (0..w, 0..h) → parent coordinates.
pub fn shape_ts(parent: Transform, x: &Xfrm, mirror: bool) -> Transform {
    let (cx, cy) = ((x.x + x.w / 2.0) as f32, (x.y + x.h / 2.0) as f32);
    let mut t = parent.pre_translate(cx, cy).pre_rotate(x.rot as f32);
    if mirror {
        t = t.pre_scale(if x.flip_h { -1.0 } else { 1.0 }, if x.flip_v { -1.0 } else { 1.0 });
    } else if x.flip_v {
        // Text is not mirrored: a vertical flip turns it upside down.
        t = t.pre_rotate(180.0);
    }
    t.pre_translate(-(x.w / 2.0) as f32, -(x.h / 2.0) as f32)
}

fn group_child_ts(parent: Transform, x: &Xfrm) -> Transform {
    let t = shape_ts(parent, x, true);
    match x.ch {
        Some((cx, cy, cw, ch)) if cw > 0.0 && ch > 0.0 => t.pre_scale((x.w / cw) as f32, (x.h / ch) as f32).pre_translate(-cx as f32, -cy as f32),
        Some((cx, cy, _, _)) => t.pre_translate(-cx as f32, -cy as f32),
        None => t,
    }
}

/// Placeholder of a shape: (type, idx).
pub fn ph_of(n: N) -> Option<(String, Option<String>)> {
    let nv = xml::kids(n).into_iter().find(|c| xml::name(*c).starts_with("nv"))?;
    let ph = xml::path(nv, &["nvPr", "ph"])?;
    Some((xml::attr(ph, "type").unwrap_or("obj").to_string(), xml::attr(ph, "idx").map(str::to_string)))
}

pub fn shape_id(n: N) -> Option<u32> {
    let nv = xml::kids(n).into_iter().find(|c| xml::name(*c).starts_with("nv"))?;
    xml::child(nv, "cNvPr").and_then(|c| xml::attr(c, "id")).and_then(|v| v.parse().ok())
}

fn is_hidden(n: N) -> bool {
    xml::kids(n).into_iter().find(|c| xml::name(*c).starts_with("nv")).and_then(|nv| xml::child(nv, "cNvPr")).and_then(|c| xml::boola(c, "hidden")).unwrap_or(false)
}

fn norm_type(t: &str) -> &str {
    match t {
        "ctrTitle" => "title",
        other => other,
    }
}

fn master_type(t: &str) -> &str {
    match t {
        "title" | "ctrTitle" => "title",
        "dt" | "ftr" | "sldNum" | "hdr" => t,
        _ => "body",
    }
}

fn sp_tree(root: N) -> Option<N> {
    xml::path(root, &["cSld", "spTree"])
}

fn find_ph<'a>(root: Option<N<'a>>, ty: &str, idx: Option<&str>, by_master_type: bool) -> Option<N<'a>> {
    let tree = sp_tree(root?)?;
    let phs: Vec<(N, String, Option<String>)> = xml::kids(tree).into_iter().filter_map(|c| ph_of(c).map(|(t, i)| (c, t, i))).collect();
    if by_master_type {
        let want = master_type(ty);
        return phs.iter().find(|(_, t, _)| master_type(t) == want).map(|p| p.0);
    }
    if let Some(i) = idx {
        if let Some(p) = phs.iter().find(|(_, _, pi)| pi.as_deref() == Some(i)) {
            return Some(p.0);
        }
    }
    let want = norm_type(ty);
    phs.iter().find(|(_, t, _)| norm_type(t) == want).or_else(|| if want == "obj" || want == "body" { phs.iter().find(|(_, t, _)| t == "body" || t == "obj") } else { None }).map(|p| p.0)
}

/// Style matrix references of a shape (`p:style`).
#[derive(Clone, Default)]
struct StyleRefs<'a> {
    line: Option<(i64, Option<N<'a>>)>,
    fill: Option<(i64, Option<N<'a>>)>,
    effect: Option<(i64, Option<N<'a>>)>,
    font: Option<(String, Option<N<'a>>)>,
}

fn style_refs(n: N) -> StyleRefs {
    let Some(st) = xml::child(n, "style") else { return StyleRefs::default() };
    let r = |k: &str| xml::child(st, k).map(|c| (xml::i64a(c, "idx").unwrap_or(0), color::find_color(c)));
    StyleRefs { line: r("lnRef"), fill: r("fillRef"), effect: r("effectRef"), font: xml::child(st, "fontRef").map(|c| (xml::attr(c, "idx").unwrap_or("minor").to_string(), color::find_color(c))) }
}

#[derive(Clone, Copy)]
struct Shadow {
    dx: f64,
    dy: f64,
    blur: f64,
    color: Rgba,
}

pub struct Ctx<'a, 'd> {
    pub deck: &'d Deck<'a>,
    pub slide: &'d SlideRef,
    /// 1-based slide number.
    pub number: usize,
    pub theme: Theme<'a>,
    pub colors: ColorCtx,
    pub fonts: &'d FontStore,
    pub media: &'d Media,
    pub root: N<'a>,
    pub layout: Option<N<'a>>,
    pub master: Option<N<'a>>,
    pub px_per_emu: f64,
    pub width: u32,
    pub height: u32,
    /// Group nesting while drawing (bounded: hostile files nest thousands deep).
    depth: std::cell::Cell<u32>,
}

/// Deepest group nesting drawn.
const MAX_DEPTH: u32 = 48;

/// Laid-out text of an item and its transform to slide EMU.
pub struct TextLaid {
    pub laid: Laid,
    pub ts: Transform,
}

impl<'a, 'd> Ctx<'a, 'd> {
    pub fn new(deck: &'d Deck<'a>, index: usize, fonts: &'d FontStore, media: &'d Media, width: u32, height: u32) -> Option<Ctx<'a, 'd>> {
        let slide = deck.slides.get(index)?;
        let root = deck.docs.root(&slide.part)?;
        let theme = deck.theme(slide);
        let colors = deck.color_ctx(slide, &theme);
        let px_per_emu = width as f64 / deck.size.0;
        Some(Ctx {
            deck,
            slide,
            number: index + 1,
            colors,
            theme,
            fonts,
            media,
            root,
            layout: slide.layout.as_ref().and_then(|p| deck.docs.root(p)),
            master: slide.master.as_ref().and_then(|p| deck.docs.root(p)),
            px_per_emu,
            width,
            height,
            depth: std::cell::Cell::new(0),
        })
    }

    pub fn device(&self) -> Transform {
        Transform::from_scale(self.px_per_emu as f32, self.px_per_emu as f32)
    }

    fn rel(&self, part: &str) -> impl Fn(&str) -> Option<String> + '_ {
        let part = part.to_string();
        move |id: &str| self.deck.rel_target(&part, id)
    }

    /// A fill element, a colour element, or an element holding a colour (style references).
    fn fill_or_color(&self, n: N) -> Option<Fill> {
        paint::parse_fill(n, &self.colors, &|_| None).or_else(|| color::parse_color(n, &self.colors).or_else(|| color::color_in(n, &self.colors)).map(Fill::Solid))
    }

    fn color(&self, n: Option<N>, ph: Option<Rgba>) -> Option<Rgba> {
        color::parse_color(n?, &self.colors.with_ph(ph))
    }

    // ------------------------------------------------------------------ background
    pub fn background(&self, pm: &mut Pixmap) {
        pm.fill(sk::Color::WHITE);
        let chain: Vec<(N, String)> = [(Some(self.root), Some(self.slide.part.clone())), (self.layout, self.slide.layout.clone()), (self.master, self.slide.master.clone())]
            .into_iter()
            .filter_map(|(r, p)| Some((r?, p?)))
            .collect();
        let Some((bg, part)) = chain.iter().find_map(|(r, p)| xml::path(*r, &["cSld", "bg"]).map(|b| (b, p.clone()))) else { return };
        let rel = self.rel(&part);
        let fill = if let Some(bp) = xml::child(bg, "bgPr") {
            paint::fill_of(bp, &self.colors, &rel)
        } else if let Some(br) = xml::child(bg, "bgRef") {
            let ph = self.color(color::find_color(br), None);
            let idx = xml::i64a(br, "idx").unwrap_or(0);
            match self.theme.fill_style(idx) {
                Some(f) => paint::parse_fill(f, &self.colors.with_ph(ph), &rel),
                None => ph.map(Fill::Solid),
            }
        } else {
            None
        };
        let Some(fill) = fill else { return };
        let (w, h) = self.deck.size;
        let mut pb = sk::PathBuilder::new();
        if let Some(r) = sk::Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
            pb.push_rect(r);
        }
        if let Some(path) = pb.finish() {
            self.fill_path(pm, &path, &fill, sk::Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap_or(sk::Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap()), self.device(), None);
        }
    }

    // ------------------------------------------------------------------ items
    fn shows_master_shapes(&self) -> (bool, bool) {
        let slide = xml::boola(self.root, "showMasterSp").unwrap_or(true);
        let layout = self.layout.and_then(|l| xml::boola(l, "showMasterSp")).unwrap_or(true);
        (slide && layout, slide)
    }

    /// Drawables in z-order: master and layout shapes (not placeholders), then the slide's.
    pub fn items(&self) -> Vec<Item<'a>> {
        let mut v = Vec::new();
        let (master, layout) = self.shows_master_shapes();
        let mut add = |root: Option<N<'a>>, part: &Option<String>, level: Level, skip_ph: bool| {
            let (Some(root), Some(part)) = (root, part) else { return };
            let Some(tree) = sp_tree(root) else { return };
            for c in xml::kids(tree) {
                if !matches!(xml::name(c), "sp" | "pic" | "grpSp" | "graphicFrame" | "cxnSp") || is_hidden(c) {
                    continue;
                }
                if skip_ph && ph_of(c).is_some() {
                    continue;
                }
                v.push(Item { node: c, part: part.clone(), level, id: shape_id(c) });
            }
        };
        if master {
            add(self.master, &self.slide.master, Level::Master, true);
        }
        if layout {
            add(self.layout, &self.slide.layout, Level::Layout, true);
        }
        add(Some(self.root), &Some(self.slide.part.clone()), Level::Slide, false);
        v
    }

    /// Inheritance chain (master first) of a placeholder.
    fn ph_chain(&self, n: N<'a>, level: Level) -> Vec<N<'a>> {
        let Some((ty, idx)) = ph_of(n) else { return Vec::new() };
        match level {
            Level::Slide => {
                let lay = find_ph(self.layout, &ty, idx.as_deref(), false);
                let mty = lay.and_then(ph_of).map(|(t, _)| t).unwrap_or_else(|| ty.clone());
                let mas = find_ph(self.master, &mty, None, true);
                [mas, lay].into_iter().flatten().collect()
            }
            Level::Layout => find_ph(self.master, &ty, None, true).into_iter().collect(),
            Level::Master => Vec::new(),
        }
    }

    fn xfrm_of(&self, n: N<'a>, chain: &[N<'a>]) -> Option<Xfrm> {
        let own = |n: N| -> Option<Xfrm> {
            match xml::name(n) {
                "graphicFrame" => xml::child(n, "xfrm").and_then(parse_xfrm),
                "grpSp" => xml::path(n, &["grpSpPr", "xfrm"]).and_then(parse_xfrm),
                _ => xml::path(n, &["spPr", "xfrm"]).and_then(parse_xfrm),
            }
        };
        own(n).or_else(|| chain.iter().rev().find_map(|c| own(*c)))
    }

    /// Slide-EMU transform of a top-level item's local space (shape box 0..w × 0..h).
    pub fn item_box(&self, item: &Item<'a>) -> Option<(Xfrm, Transform)> {
        let chain = self.ph_chain(item.node, item.level);
        let x = self.xfrm_of(item.node, &chain)?;
        Some((x, shape_ts(Transform::identity(), &x, true)))
    }

    pub fn draw_item(&self, pm: &mut Pixmap, item: &Item<'a>, opts: &Opts) {
        let ts = self.device();
        self.draw_node(pm, item.node, &item.part, item.level, ts, opts, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_node(&self, pm: &mut Pixmap, n: N<'a>, part: &str, level: Level, parent: Transform, opts: &Opts, group_fill: Option<&Fill>) {
        if is_hidden(n) || self.depth.get() >= MAX_DEPTH {
            return;
        }
        self.depth.set(self.depth.get() + 1);
        self.draw_node_inner(pm, n, part, level, parent, opts, group_fill);
        self.depth.set(self.depth.get() - 1);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_node_inner(&self, pm: &mut Pixmap, n: N<'a>, part: &str, level: Level, parent: Transform, opts: &Opts, group_fill: Option<&Fill>) {
        match xml::name(n) {
            "sp" | "cxnSp" => self.draw_shape(pm, n, part, level, parent, opts, group_fill),
            "pic" => self.draw_pic(pm, n, part, level, parent, opts),
            "grpSp" => {
                let Some(x) = xml::path(n, &["grpSpPr", "xfrm"]).and_then(parse_xfrm) else {
                    for c in xml::kids(n) {
                        self.draw_node(pm, c, part, level, parent, opts, group_fill);
                    }
                    return;
                };
                let ts = group_child_ts(parent, &x);
                let rel = self.rel(part);
                let gf = xml::child(n, "grpSpPr").and_then(|p| paint::fill_of(p, &self.colors, &rel));
                let gf = match gf {
                    Some(Fill::Group) | None => group_fill.cloned(),
                    f => f,
                };
                let effects = xml::path(n, &["grpSpPr", "effectLst"]);
                let shadow = effects.and_then(|e| self.shadow_of(e, None));
                let draw_children = |pm: &mut Pixmap| {
                    for c in xml::kids(n) {
                        if matches!(xml::name(c), "sp" | "pic" | "grpSp" | "graphicFrame" | "cxnSp") {
                            self.draw_node(pm, c, part, level, ts, opts, gf.as_ref());
                        }
                    }
                };
                match shadow {
                    Some(s) => self.with_shadow(pm, s, draw_children),
                    None => draw_children(pm),
                }
            }
            "graphicFrame" => self.draw_frame(pm, n, part, level, parent, opts),
            _ => {}
        }
    }

    fn shadow_of(&self, effects: N, ph: Option<Rgba>) -> Option<Shadow> {
        let s = xml::child(effects, "outerShdw")?;
        let color = self.color(color::find_color(s), ph).unwrap_or(Rgba::BLACK.with_alpha(0.5));
        let dist = xml::f64a(s, "dist").unwrap_or(0.0);
        let dir = (xml::f64a(s, "dir").unwrap_or(0.0) / 60000.0).to_radians();
        Some(Shadow { dx: dist * dir.cos(), dy: dist * dir.sin(), blur: xml::f64a(s, "blurRad").unwrap_or(0.0), color })
    }

    /// Draws `f` into a layer, puts its blurred, tinted, offset silhouette underneath.
    fn with_shadow(&self, pm: &mut Pixmap, s: Shadow, f: impl FnOnce(&mut Pixmap)) {
        let Some(mut layer) = Pixmap::new(pm.width(), pm.height()) else { return f(pm) };
        f(&mut layer);
        let blur_px = (s.blur * self.px_per_emu) as f32;
        let (dx, dy) = ((s.dx * self.px_per_emu).round() as i32, (s.dy * self.px_per_emu).round() as i32);
        // Only the painted region (plus the blur margin) is blurred.
        let Some((x0, y0, x1, y1)) = alpha_bbox(&layer) else { return };
        let m = (blur_px * 2.0).ceil() as i32 + 2;
        let (w, h) = (layer.width() as i32, layer.height() as i32);
        if let Some(r) = sk::IntRect::from_ltrb((x0 - m).max(0), (y0 - m).max(0), (x1 + m).min(w), (y1 + m).min(h)) {
            if let Some(region) = layer.clone_rect(r) {
                if let Some(sh) = shadow_layer(&region, s.color, blur_px) {
                    crate::anim::blit::over(pm, &sh, r.x() + dx, r.y() + dy, 1.0, None);
                }
            }
        }
        crate::anim::blit::over(pm, &layer, 0, 0, 1.0, Some((x0, y0, x1, y1)));
    }

    // ------------------------------------------------------------------ shapes
    fn resolve_fill(&self, n: N<'a>, chain: &[N<'a>], refs: &StyleRefs<'a>, part: &str, group_fill: Option<&Fill>) -> Fill {
        let rel = self.rel(part);
        let own = xml::child(n, "spPr").and_then(|p| paint::fill_of(p, &self.colors, &rel));
        let inherited = || chain.iter().rev().find_map(|c| xml::child(*c, "spPr").and_then(|p| paint::fill_of(p, &self.colors, &rel)));
        let styled = || {
            let (idx, col) = refs.fill.clone()?;
            let ph = self.color(col, None);
            if idx == 0 {
                return Some(Fill::None);
            }
            self.theme.fill_style(idx).and_then(|f| paint::parse_fill(f, &self.colors.with_ph(ph), &rel)).or(ph.map(Fill::Solid))
        };
        let f = own.or_else(inherited).or_else(styled).unwrap_or(Fill::None);
        match f {
            Fill::Group => group_fill.cloned().unwrap_or(Fill::None),
            f => f,
        }
    }

    fn resolve_line(&self, n: N<'a>, chain: &[N<'a>], refs: &StyleRefs<'a>, part: &str) -> Line {
        let rel = self.rel(part);
        let mut line = refs.line.clone().and_then(|(idx, col)| {
            let ph = self.color(col, None);
            let st = self.theme.line_style(idx)?;
            Some(paint::parse_line(st, None, &self.colors.with_ph(ph), &rel))
        });
        for c in chain.iter().chain(std::iter::once(&n)) {
            if let Some(ln) = xml::path(*c, &["spPr", "ln"]) {
                line = Some(paint::parse_line(ln, line, &self.colors, &rel));
            }
        }
        line.unwrap_or_else(Line::none)
    }

    pub(crate) fn fill_path(&self, pm: &mut Pixmap, path: &sk::Path, fill: &Fill, bbox: sk::Rect, ts: Transform, clip: Option<&sk::Mask>) {
        match fill {
            Fill::Blip(b) => {
                let part = b.svg.as_ref().or(b.part.as_ref());
                let Some(src) = part.and_then(|p| self.media.source(self.deck.pkg, p)) else { return };
                let Some(mask) = path_mask(pm, path, ts, clip) else { return };
                let text = MetaText { fonts: self.fonts };
                if let Some((tx, ty, sx, sy, _, _)) = &b.tile {
                    // Tiled picture: natural size (96 dpi) × scale, repeated.
                    let (nw, nh) = src.0.size();
                    let (tw, th) = (nw * 9525.0 * sx, nh * 9525.0 * sy);
                    let dev = media::scale_of(ts);
                    let Some(tile) = media::rasterize(&src.0, (tw * dev.0).ceil().max(1.0) as u32, (th * dev.1).ceil().max(1.0) as u32, &b.fx, Some(&text)) else { return };
                    let pat_ts = Transform::from_translate((bbox.x() as f64 + tx) as f32, (bbox.y() as f64 + ty) as f32).pre_scale((tw / tile.width() as f64) as f32, (th / tile.height() as f64) as f32);
                    let shader = sk::Pattern::new(tile.as_ref(), sk::SpreadMode::Repeat, sk::FilterQuality::Bilinear, b.fx.alpha.unwrap_or(1.0), pat_ts);
                    let paint = sk::Paint { shader, anti_alias: true, ..Default::default() };
                    pm.fill_path(path, &paint, sk::FillRule::Winding, ts, clip);
                    return;
                }
                let (l, t, r, bt) = b.fill_rect;
                let dst = sk::Rect::from_ltrb(bbox.left() + (l * bbox.width() as f64) as f32, bbox.top() + (t * bbox.height() as f64) as f32, bbox.right() - (r * bbox.width() as f64) as f32, bbox.bottom() - (bt * bbox.height() as f64) as f32).unwrap_or(bbox);
                media::draw_picture(pm, &src.0, dst, b.crop, ts, &b.fx, Some(&mask), Some(&text));
            }
            Fill::Pattern { prst, fg, bg } => paint::fill_pattern(pm, path, prst, *fg, *bg, 1.0, ts, self.px_per_emu, clip),
            Fill::None | Fill::Group => {}
            f => {
                if let Some(p) = paint::paint_for(f, bbox, 1.0, self.px_per_emu) {
                    pm.fill_path(path, &p, sk::FillRule::Winding, ts, clip);
                }
            }
        }
    }

    fn stroke_path(&self, pm: &mut Pixmap, path: &sk::Path, line: &Line, bbox: sk::Rect, ts: Transform, clip: Option<&sk::Mask>) {
        if line.fill.is_none() {
            return;
        }
        let Some((paint, mut stroke)) = paint::stroke_for(line, bbox, 1.0) else { return };
        let path = match (&line.head, &line.tail) {
            (None, None) => path.clone(),
            _ => {
                let (p, heads) = arrows(path, line);
                for (h, filled) in heads {
                    if filled {
                        pm.fill_path(&h, &paint, sk::FillRule::Winding, ts, clip);
                    } else {
                        let st = sk::Stroke { width: stroke.width, line_cap: sk::LineCap::Round, line_join: sk::LineJoin::Round, ..Default::default() };
                        pm.stroke_path(&h, &paint, &st, ts, clip);
                    }
                }
                p
            }
        };
        let dev = media::scale_of(ts).0 as f32;
        if stroke.width * dev < 1.0 {
            // Hairlines: one device pixel.
            stroke.width = 1.0 / dev.max(1e-9);
        }
        pm.stroke_path(&path, &paint, &stroke, ts, clip);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_shape(&self, pm: &mut Pixmap, n: N<'a>, part: &str, level: Level, parent: Transform, opts: &Opts, group_fill: Option<&Fill>) {
        let chain = self.ph_chain(n, level);
        let Some(x) = self.xfrm_of(n, &chain) else { return };
        let refs = {
            let own = style_refs(n);
            if own.fill.is_none() && own.line.is_none() && own.font.is_none() { chain.iter().rev().map(|c| style_refs(*c)).find(|r| r.fill.is_some() || r.font.is_some()).unwrap_or(own) } else { own }
        };
        let sp_pr = xml::child(n, "spPr");
        let geom_src = sp_pr.filter(|p| xml::child(*p, "prstGeom").is_some() || xml::child(*p, "custGeom").is_some()).or_else(|| chain.iter().rev().find_map(|c| xml::child(*c, "spPr").filter(|p| xml::child(*p, "prstGeom").is_some() || xml::child(*p, "custGeom").is_some())));
        let g = geom::shape_geometry(geom_src, x.w, x.h);
        let ts = shape_ts(parent, &x, true);
        let effects = sp_pr.and_then(|p| xml::child(p, "effectLst")).or_else(|| {
            let (idx, col) = refs.effect.clone()?;
            let st = self.theme.effect_style(idx)?;
            let _ = col;
            xml::child(st, "effectLst")
        });
        let ph_col = refs.effect.as_ref().and_then(|(_, c)| self.color(*c, None));
        let shadow = effects.and_then(|e| self.shadow_of(e, ph_col));
        let body = |pm: &mut Pixmap| {
            if !opts.no_body {
                let fill = self.resolve_fill(n, &chain, &refs, part, group_fill);
                let line = self.resolve_line(n, &chain, &refs, part);
                let bbox = sk::Rect::from_xywh(0.0, 0.0, x.w.max(1.0) as f32, x.h.max(1.0) as f32).unwrap_or(sk::Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap());
                for gp in &g.paths {
                    if gp.fill != FillMode::None && !fill.is_none() {
                        let f = if gp.fill == FillMode::Norm { fill.clone() } else { paint::shade_fill(&fill, gp.fill) };
                        self.fill_path(pm, &gp.path, &f, bbox, ts, None);
                    }
                }
                for gp in &g.paths {
                    if gp.stroke {
                        self.stroke_path(pm, &gp.path, &line, bbox, ts, None);
                    }
                }
            }
            if !opts.no_text {
                if let Some(t) = self.layout_text(n, part, level, &chain, &refs, &x, Some(g.text_rect), parent) {
                    self.draw_text(pm, &t, opts);
                }
            }
        };
        match shadow {
            Some(s) if !opts.no_body => self.with_shadow(pm, s, body),
            _ => body(pm),
        }
    }

    fn draw_pic(&self, pm: &mut Pixmap, n: N<'a>, part: &str, level: Level, parent: Transform, opts: &Opts) {
        if opts.no_body {
            return;
        }
        let chain = self.ph_chain(n, level);
        let Some(x) = self.xfrm_of(n, &chain) else { return };
        let ts = shape_ts(parent, &x, true);
        let rel = self.rel(part);
        let sp_pr = xml::child(n, "spPr");
        let g = geom::shape_geometry(sp_pr, x.w, x.h);
        let bbox = sk::Rect::from_xywh(0.0, 0.0, x.w.max(1.0) as f32, x.h.max(1.0) as f32).unwrap_or(sk::Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap());
        let shadow = sp_pr.and_then(|p| xml::child(p, "effectLst")).and_then(|e| self.shadow_of(e, None));
        let draw = |pm: &mut Pixmap| {
            if let Some(bf) = xml::child(n, "blipFill").and_then(|b| paint::parse_fill(b, &self.colors, &rel)) {
                for gp in g.paths.iter().filter(|p| p.fill != FillMode::None) {
                    self.fill_path(pm, &gp.path, &bf, bbox, ts, None);
                }
            }
            let refs = style_refs(n);
            let line = self.resolve_line(n, &chain, &refs, part);
            for gp in g.paths.iter().filter(|p| p.stroke) {
                self.stroke_path(pm, &gp.path, &line, bbox, ts, None);
            }
        };
        match shadow {
            Some(s) => self.with_shadow(pm, s, draw),
            None => draw(pm),
        }
    }

    fn draw_frame(&self, pm: &mut Pixmap, n: N<'a>, part: &str, level: Level, parent: Transform, opts: &Opts) {
        let Some(gd) = xml::path(n, &["graphic", "graphicData"]) else { return };
        let chain = self.ph_chain(n, level);
        let Some(x) = self.xfrm_of(n, &chain) else { return };
        let uri = xml::attr(gd, "uri").unwrap_or("");
        if let Some(tbl) = xml::child(gd, "tbl") {
            let ts = shape_ts(parent, &x, false);
            table::draw(self, pm, tbl, part, ts, opts);
            return;
        }
        if uri.ends_with("/diagram") {
            if let Some((drawing_part, tree)) = self.diagram_drawing(gd, part) {
                // The drawing's shapes are positioned relative to the frame.
                let ts = parent.pre_translate(x.x as f32, x.y as f32);
                for c in xml::kids(tree) {
                    if matches!(xml::name(c), "sp" | "pic" | "grpSp" | "cxnSp") {
                        self.draw_node(pm, c, &drawing_part, Level::Slide, ts, opts, None);
                    }
                }
            }
            return;
        }
        // OLE objects and others: their picture, when one is stored.
        if let Some(pic) = gd.descendants().find(|d| d.is_element() && d.tag_name().name() == "pic") {
            if !opts.no_body {
                // Use the frame's box for the picture.
                let ts = shape_ts(parent, &x, true);
                let rel = self.rel(part);
                if let Some(bf) = xml::child(pic, "blipFill").and_then(|b| paint::parse_fill(b, &self.colors, &rel)) {
                    let bbox = sk::Rect::from_xywh(0.0, 0.0, x.w.max(1.0) as f32, x.h.max(1.0) as f32).unwrap_or(sk::Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap());
                    let g = geom::rect_geometry(x.w, x.h);
                    for gp in &g.paths {
                        self.fill_path(pm, &gp.path, &bf, bbox, ts, None);
                    }
                }
            }
        }
    }

    fn diagram_drawing(&self, gd: N<'a>, part: &str) -> Option<(String, N<'a>)> {
        let rels = self.deck.rels(part);
        let relids = xml::child(gd, "relIds");
        // dsp:dataModelExt relId in the data part names the drawing relationship.
        let from_data = relids.and_then(|r| xml::attr_ns(r, "dm")).and_then(|dm| self.deck.rel_target(part, dm)).and_then(|data| self.deck.docs.root(&data)).and_then(|root| {
            root.descendants().find(|d| d.is_element() && d.tag_name().name() == "dataModelExt").and_then(|e| xml::attr(e, "relId")).and_then(|id| self.deck.rel_target(part, id))
        });
        let target = from_data.or_else(|| rels.iter().find(|r| r.kind == "diagramDrawing").map(|r| r.target.clone()))?;
        let root = self.deck.docs.root(&target)?;
        let tree = xml::child(root, "spTree")?;
        Some((target, tree))
    }

    // ------------------------------------------------------------------ text
    fn list_chain(&self, n: N<'a>, chain: &[N<'a>], kind: &str) -> Vec<N<'a>> {
        let mut v = Vec::new();
        if let Some(d) = self.deck.default_text_style {
            v.push(d);
        }
        let tx = self.master.and_then(|m| xml::child(m, "txStyles"));
        let style = match kind {
            "title" => "titleStyle",
            "body" => "bodyStyle",
            _ => "otherStyle",
        };
        if let Some(s) = tx.and_then(|t| xml::child(t, style)) {
            v.push(s);
        }
        for c in chain {
            if let Some(l) = xml::path(*c, &["txBody", "lstStyle"]) {
                v.push(l);
            }
        }
        let _ = n;
        v
    }

    /// Resolved run style for `rp` and its paint index (registered in `paints`).
    fn run_style(&self, rp: &RProps<'a>, font_scale: f64, paints: &mut PaintTable) -> RunStyle {
        let size = rp.size.unwrap_or(18.0) * font_scale;
        let face = |f: &Option<String>, default: &str| -> String {
            let raw = f.as_deref().unwrap_or(default);
            let t = self.theme.font(raw);
            if t.is_empty() { self.theme.font(default).to_string() } else { t.to_string() }
        };
        let latin = face(&rp.latin, "+mn-lt");
        let mut fill = rp.fill.and_then(|f| self.fill_or_color(f)).unwrap_or(Fill::Solid(self.colors.scheme_color("tx1").unwrap_or(Rgba::BLACK)));
        let mut underline = rp.underline.as_deref().is_some_and(|u| u != "none");
        if rp.hlink == Some(true) {
            if let Some(c) = self.colors.scheme_color("hlink") {
                fill = Fill::Solid(c);
            }
            underline = true;
        }
        let outline = rp.line.and_then(|l| {
            let line = paint::parse_line(l, Some(Line { width: 9525.0, ..Line::none() }), &self.colors, &|_| None);
            (!line.fill.is_none()).then_some(line)
        });
        RunStyle {
            size,
            bold: rp.bold.unwrap_or(false),
            italic: rp.italic.unwrap_or(false),
            underline,
            double_underline: rp.underline.as_deref().is_some_and(|u| u.starts_with("dbl")),
            strike: rp.strike.as_deref().is_some_and(|s| s != "noStrike"),
            caps: match rp.caps.as_deref() {
                Some("all") => Caps::All,
                Some("small") => Caps::Small,
                _ => Caps::None,
            },
            spacing: rp.spacing.unwrap_or(0.0) * font_scale,
            baseline: rp.baseline.unwrap_or(0.0),
            kern: rp.kern.is_some_and(|k| k > 0.0 && rp.size.unwrap_or(18.0) >= k),
            latin,
            ea: face(&rp.ea, "+mn-ea"),
            cs: face(&rp.cs, "+mn-cs"),
            paint: paints.fill(fill),
            outline: outline.map(|l| paints.outline(l)),
            highlight: rp.highlight.and_then(|h| color::color_in(h, &self.colors)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_text(&self, n: N<'a>, part: &str, level: Level, chain: &[N<'a>], refs: &StyleRefs<'a>, x: &Xfrm, text_rect: Option<(f64, f64, f64, f64)>, parent: Transform) -> Option<TextLaidFull> {
        let body = xml::child(n, "txBody")?;
        let kind = match ph_of(n).map(|(t, _)| t) {
            Some(t) if t == "title" || t == "ctrTitle" => "title",
            Some(t) if matches!(t.as_str(), "dt" | "ftr" | "sldNum" | "hdr") => "other",
            Some(_) => "body",
            None => "other",
        };
        let lists = self.list_chain(n, chain, kind);
        let mut bp = BodyProps::default();
        for c in chain {
            if let Some(b) = xml::path(*c, &["txBody", "bodyPr"]) {
                bp.merge(&BodyProps::parse(b));
            }
        }
        if let Some(b) = xml::child(body, "bodyPr") {
            bp.merge(&BodyProps::parse(b));
        }
        // Font reference of the shape style (colour + major/minor font).
        let font_ref: Option<RProps> = refs.font.as_ref().map(|(idx, col)| RProps {
            latin: Some(if idx == "major" { "+mj-lt" } else { "+mn-lt" }.to_string()).filter(|_| idx != "none"),
            ea: Some(if idx == "major" { "+mj-ea" } else { "+mn-ea" }.to_string()).filter(|_| idx != "none"),
            cs: Some(if idx == "major" { "+mj-cs" } else { "+mn-cs" }.to_string()).filter(|_| idx != "none"),
            fill: *col,
            ..Default::default()
        });
        // dsp shapes: an explicit text box.
        let txxfrm = xml::child(n, "txXfrm").and_then(parse_xfrm);
        let rect = match (txxfrm, text_rect) {
            (Some(t), _) => (t.x - x.x, t.y - x.y, t.x - x.x + t.w, t.y - x.y + t.h),
            (None, Some(r)) => r,
            (None, None) => (0.0, 0.0, x.w, x.h),
        };
        let _ = (part, level);
        self.layout_body(body, &lists, font_ref, &bp, rect, shape_ts(parent, x, false))
    }

    /// Lays out a text body in `rect` (l, t, r, b of the box, before insets) of `base` space.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn layout_body(&self, body: N<'a>, lists: &[N<'a>], font_ref: Option<RProps<'a>>, bp: &BodyProps, rect: (f64, f64, f64, f64), base: Transform) -> Option<TextLaidFull> {
        let paras: Vec<N> = xml::children(body, "p").collect();
        if paras.is_empty() {
            return None;
        }
        let own_list = xml::child(body, "lstStyle");
        let (rl, rt, rr, rb) = rect;
        let ins = |v: Option<f64>, d: f64| v.unwrap_or(d);
        let (li, ti, ri, bi) = (ins(bp.l_ins, 91_440.0), ins(bp.t_ins, 45_720.0), ins(bp.r_ins, 91_440.0), ins(bp.b_ins, 45_720.0));
        let vert = bp.vert.as_deref().unwrap_or("horz");
        let rot90 = matches!(vert, "vert" | "eaVert" | "wordArtVert" | "mongolianVert" | "wordArtVertRtl");
        let rot270 = vert == "vert270";
        let area = (rl + li, rt + ti, (rr - rl - li - ri).max(0.0), (rb - rt - ti - bi).max(0.0));
        let (fw, fh) = if rot90 || rot270 { (area.3, area.2) } else { (area.2, area.3) };
        let anchor = match bp.anchor.as_deref() {
            Some("ctr") => 1,
            Some("b") => 2,
            _ => 0,
        };
        let wrap = bp.wrap.as_deref() != Some("none");
        let mut frame = Frame { width: fw, height: fh, wrap, anchor, ln_reduction: 0.0 };
        let (mut scale, reduction, search) = match bp.autofit {
            Some(Autofit::Normal(Some(s), r)) => (s, r, false),
            Some(Autofit::Normal(None, r)) => (1.0, r, true),
            _ => (1.0, 0.0, false),
        };
        frame.ln_reduction = reduction;
        let build = |scale: f64| -> (Vec<InPara>, PaintTable) {
            let mut paints = PaintTable::default();
            let mut counters: Vec<Option<(String, i64)>> = vec![None; 9];
            let mut out = Vec::new();
            for p in &paras {
                let ppr = xml::child(*p, "pPr");
                let lvl = ppr.and_then(|q| xml::i64a(q, "lvl")).unwrap_or(0).clamp(0, 8) as usize;
                let mut pp = PProps::default();
                for l in lists {
                    if let Some(x) = props::level(Some(*l), lvl) {
                        pp.merge(&x);
                    }
                }
                if let Some(fr) = &font_ref {
                    pp.def_run.merge(fr);
                }
                if let Some(x) = props::level(own_list, lvl) {
                    pp.merge(&x);
                }
                if let Some(q) = ppr {
                    pp.merge(&PProps::parse(q));
                }
                let mut runs = Vec::new();
                for r in xml::kids(*p) {
                    match xml::name(r) {
                        "r" | "fld" => {
                            let mut rp = pp.def_run.clone();
                            if let Some(x) = xml::child(r, "rPr") {
                                rp.merge(&RProps::parse(x));
                            }
                            let mut text = xml::child(r, "t").and_then(|t| t.text()).unwrap_or("").to_string();
                            if xml::name(r) == "fld" && xml::attr(r, "type") == Some("slidenum") {
                                text = self.number.to_string();
                            }
                            let text = text.replace('\u{b}', "\n").replace('\r', "");
                            runs.push(InRun { text, style: self.run_style(&rp, scale, &mut paints) });
                        }
                        "br" => {
                            let mut rp = pp.def_run.clone();
                            if let Some(x) = xml::child(r, "rPr") {
                                rp.merge(&RProps::parse(x));
                            }
                            runs.push(InRun { text: "\n".into(), style: self.run_style(&rp, scale, &mut paints) });
                        }
                        _ => {}
                    }
                }
                let mut end_rp = pp.def_run.clone();
                if let Some(x) = xml::child(*p, "endParaRPr") {
                    end_rp.merge(&RProps::parse(x));
                }
                let end_style = self.run_style(&end_rp, scale, &mut paints);
                let empty = runs.iter().all(|r| r.text.is_empty());
                for c in counters.iter_mut().skip(lvl + 1) {
                    *c = None;
                }
                let first = runs.iter().find(|r| !r.text.is_empty()).map(|r| r.style.clone()).unwrap_or_else(|| end_style.clone());
                let bullet = match pp.bullet.clone() {
                    Some(Bullet::Char(c)) => Some(c),
                    Some(Bullet::AutoNum { scheme, start }) if !empty => {
                        let n = match &counters[lvl] {
                            Some((s, k)) if *s == scheme => k + 1,
                            _ => start,
                        };
                        counters[lvl] = Some((scheme.clone(), n));
                        Some(props::autonum(&scheme, n))
                    }
                    Some(Bullet::Blip(_)) => Some("•".to_string()),
                    _ => None,
                };
                if !matches!(pp.bullet, Some(Bullet::AutoNum { .. })) && !empty {
                    counters[lvl] = None;
                }
                let bullet = bullet.filter(|_| !empty).map(|text| {
                    let mut st = first.clone();
                    st.underline = false;
                    st.strike = false;
                    st.highlight = None;
                    st.baseline = 0.0;
                    st.spacing = 0.0;
                    match &pp.bu_size {
                        Some(BuSize::Pct(k)) => st.size = first.size * k,
                        Some(BuSize::Pts(v)) => st.size = v * scale,
                        _ => {}
                    }
                    if let Some(BuFont::Face(f)) = &pp.bu_font {
                        let t = self.theme.font(f);
                        st.latin = t.to_string();
                        st.ea = t.to_string();
                        st.cs = t.to_string();
                        st.bold = false;
                        st.italic = false;
                    }
                    if let Some(BuColor::Color(c)) = &pp.bu_color {
                        if let Some(col) = color::color_in(*c, &self.colors) {
                            st.paint = paints.fill(Fill::Solid(col));
                        }
                    }
                    InBullet { text, style: st }
                });
                let sp = |s: Option<Spacing>, d: Spacing| s.unwrap_or(d);
                let scale_pts = |s: Spacing| match s {
                    Spacing::Pts(v) => Spacing::Pts(v * scale),
                    o => o,
                };
                out.push(InPara {
                    runs,
                    end_style,
                    align: Align::parse(pp.align.as_deref()),
                    mar_l: pp.mar_l.unwrap_or(0.0),
                    mar_r: pp.mar_r.unwrap_or(0.0),
                    indent: pp.indent.unwrap_or(0.0),
                    line_spacing: sp(pp.line_spacing, Spacing::Pct(1.0)),
                    space_before: scale_pts(sp(pp.space_before, Spacing::Pts(0.0))),
                    space_after: scale_pts(sp(pp.space_after, Spacing::Pts(0.0))),
                    bullet,
                    def_tab: pp.def_tab.unwrap_or(914_400.0),
                    tabs: pp.tabs.as_ref().map(|t| t.iter().map(|(p, _)| *p).collect()).unwrap_or_default(),
                });
            }
            (out, paints)
        };
        let (mut inparas, mut paints) = build(scale);
        if search && tl::measure(self.fonts, &frame, &inparas) > frame.height + 1.0 {
            // PowerPoint's shrink steps: spacing −10 %, −20 %, then font size in 7.5 % steps.
            for (fs, red) in [(1.0, 0.1), (0.925, 0.1), (0.85, 0.2), (0.775, 0.2), (0.7, 0.2), (0.625, 0.2), (0.55, 0.2), (0.475, 0.2), (0.4, 0.2), (0.25, 0.2)] {
                frame.ln_reduction = red;
                scale = fs;
                let (p2, t2) = build(scale);
                inparas = p2;
                paints = t2;
                if tl::measure(self.fonts, &frame, &inparas) <= frame.height + 1.0 {
                    break;
                }
            }
        }
        let laid = tl::layout(self.fonts, &frame, &inparas);
        // Text-area transform: area origin, rotated for vertical text.
        let ts = if rot90 {
            base.pre_translate((area.0 + area.2) as f32, area.1 as f32).pre_rotate(90.0)
        } else if rot270 {
            base.pre_translate(area.0 as f32, (area.1 + area.3) as f32).pre_rotate(-90.0)
        } else {
            base.pre_translate(area.0 as f32, area.1 as f32)
        };
        Some(TextLaidFull { laid, ts, paints, area: (fw, fh) })
    }

    pub(crate) fn draw_text(&self, pm: &mut Pixmap, t: &TextLaidFull, opts: &Opts) {
        let bbox = sk::Rect::from_xywh(0.0, 0.0, t.area.0.max(1.0) as f32, t.area.1.max(1.0) as f32).unwrap_or(sk::Rect::from_xywh(0.0, 0.0, 1.0, 1.0).unwrap());
        let fills = t.paints.fills.iter().map(|f| paint::paint_for(f, bbox, 1.0, self.px_per_emu)).collect();
        let outlines = t
            .paints
            .outlines
            .iter()
            .filter_map(|l| paint::stroke_for(l, bbox, 1.0).map(|(p, mut s)| {
                s.width = l.width.max(3175.0) as f32;
                (p, s)
            }))
            .collect();
        let paints = TextPaints { fills, outlines };
        crate::text::draw::draw(pm, &t.laid, t.ts, &paints, opts.paras.as_deref(), None);
    }

    /// Text layout of a top-level item in slide EMU (for paragraph animation bounds).
    pub fn item_text(&self, item: &Item<'a>) -> Option<TextLaid> {
        if !matches!(xml::name(item.node), "sp") {
            return None;
        }
        let chain = self.ph_chain(item.node, item.level);
        let x = self.xfrm_of(item.node, &chain)?;
        let refs = style_refs(item.node);
        let sp_pr = xml::child(item.node, "spPr");
        let geom_src = sp_pr.filter(|p| xml::child(*p, "prstGeom").is_some() || xml::child(*p, "custGeom").is_some()).or_else(|| chain.iter().rev().find_map(|c| xml::child(*c, "spPr")));
        let g = geom::shape_geometry(geom_src, x.w, x.h);
        let t = self.layout_text(item.node, &item.part, item.level, &chain, &refs, &x, Some(g.text_rect), Transform::identity())?;
        Some(TextLaid { laid: t.laid, ts: t.ts })
    }

    /// Draws the whole slide (all objects visible).
    pub fn render(&self) -> Option<Pixmap> {
        let mut pm = Pixmap::new(self.width, self.height)?;
        self.background(&mut pm);
        for it in self.items() {
            self.draw_item(&mut pm, &it, &Opts::all());
        }
        Some(pm)
    }
}

/// Text paints collected while resolving runs.
#[derive(Default)]
pub struct PaintTable {
    pub fills: Vec<Fill>,
    pub outlines: Vec<Line>,
}

impl PaintTable {
    fn fill(&mut self, f: Fill) -> usize {
        self.fills.push(f);
        self.fills.len() - 1
    }
    fn outline(&mut self, l: Line) -> usize {
        self.outlines.push(l);
        self.outlines.len() - 1
    }
}

pub struct TextLaidFull {
    pub laid: Laid,
    pub ts: Transform,
    pub paints: PaintTable,
    pub area: (f64, f64),
}

fn path_mask(pm: &Pixmap, path: &sk::Path, ts: Transform, clip: Option<&sk::Mask>) -> Option<sk::Mask> {
    let mut m = sk::Mask::new(pm.width(), pm.height())?;
    m.fill_path(path, sk::FillRule::Winding, true, ts);
    if let Some(c) = clip {
        let (a, b) = (m.data_mut(), c.data());
        for (x, y) in a.iter_mut().zip(b) {
            *x = ((*x as u16 * *y as u16) / 255) as u8;
        }
    }
    Some(m)
}

/// Tinted, blurred copy of a layer's alpha.
fn shadow_layer(layer: &Pixmap, color: Rgba, blur_px: f32) -> Option<Pixmap> {
    let (w, h) = (layer.width() as usize, layer.height() as usize);
    let mut alpha: Vec<f32> = layer.data().chunks_exact(4).map(|p| p[3] as f32 / 255.0).collect();
    if blur_px >= 0.5 {
        let sigma = blur_px / 2.0;
        let r = ((sigma * 3.0f32.sqrt()).round() as usize).clamp(1, 200);
        for _ in 0..3 {
            box_blur(&mut alpha, w, h, r);
        }
    }
    let mut out = Pixmap::new(w as u32, h as u32)?;
    let a0 = color.a;
    for (px, a) in out.pixels_mut().iter_mut().zip(alpha) {
        let a = (a * a0).clamp(0.0, 1.0);
        if a > 0.0 {
            let c = |v: f32| (v * a * 255.0).round() as u8;
            if let Some(p) = sk::PremultipliedColorU8::from_rgba(c(color.r), c(color.g), c(color.b), (a * 255.0).round() as u8) {
                *px = p;
            }
        }
    }
    Some(out)
}

fn box_blur(v: &mut [f32], w: usize, h: usize, r: usize) {
    let mut tmp = vec![0.0f32; v.len()];
    let k = 1.0 / (2 * r + 1) as f32;
    for y in 0..h {
        let row = &v[y * w..(y + 1) * w];
        let mut acc: f32 = (0..=r).map(|i| row[i.min(w - 1)]).sum::<f32>() + row[0] * r as f32;
        for x in 0..w {
            tmp[y * w + x] = acc * k;
            let add = row[(x + r + 1).min(w - 1)];
            let sub = row[x.saturating_sub(r)];
            acc += add - sub;
        }
    }
    for x in 0..w {
        let col = |y: usize| tmp[y.min(h - 1) * w + x];
        let mut acc: f32 = (0..=r).map(col).sum::<f32>() + col(0) * r as f32;
        for y in 0..h {
            v[y * w + x] = acc * k;
            acc += col(y + r + 1) - col(y.saturating_sub(r));
        }
    }
}

/// Arrowheads at the path ends: (shortened path, [(head path, filled)]).
fn arrows(path: &sk::Path, line: &Line) -> (sk::Path, Vec<(sk::Path, bool)>) {
    let pts: Vec<sk::PathSegment> = path.segments().collect();
    let w = line.width.max(9525.0) as f32;
    let mut heads = Vec::new();
    // Start point and direction (pointing outwards), end point and direction.
    let first = pts.iter().find_map(|s| if let sk::PathSegment::MoveTo(p) = s { Some(*p) } else { None });
    let second = pts.iter().skip(1).find_map(|s| match s {
        sk::PathSegment::LineTo(p) => Some(*p),
        sk::PathSegment::QuadTo(a, _) => Some(*a),
        sk::PathSegment::CubicTo(a, _, _) => Some(*a),
        _ => None,
    });
    let last = pts.iter().rev().find_map(|s| match s {
        sk::PathSegment::LineTo(p) | sk::PathSegment::QuadTo(_, p) | sk::PathSegment::CubicTo(_, _, p) => Some(*p),
        _ => None,
    });
    let before_last = pts.iter().rev().find_map(|s| match s {
        sk::PathSegment::LineTo(_) => None,
        sk::PathSegment::QuadTo(a, _) => Some(*a),
        sk::PathSegment::CubicTo(_, b, _) => Some(*b),
        _ => None,
    });
    let before_last = before_last.or_else(|| {
        let line_pts: Vec<sk::Point> = pts.iter().filter_map(|s| match s {
            sk::PathSegment::MoveTo(p) | sk::PathSegment::LineTo(p) => Some(*p),
            _ => None,
        }).collect();
        line_pts.len().checked_sub(2).map(|i| line_pts[i])
    });
    let mut shorten_start = 0.0f32;
    let mut shorten_end = 0.0f32;
    let mut mk = |tip: sk::Point, from: sk::Point, a: &paint::Arrow| -> f32 {
        let (dx, dy) = (tip.x - from.x, tip.y - from.y);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-6 {
            return 0.0;
        }
        let (ux, uy) = (dx / len, dy / len);
        let (px, py) = (-uy, ux);
        let hw = a.w as f32 * w / 2.0;
        let hl = a.len as f32 * w;
        let base = sk::Point::from_xy(tip.x - ux * hl, tip.y - uy * hl);
        let mut pb = sk::PathBuilder::new();
        let filled;
        let shorten;
        match a.kind.as_str() {
            "oval" => {
                let c = tip;
                let mut b2 = sk::PathBuilder::new();
                let k = 0.5523;
                let (rx, ry) = (hl / 2.0, hw);
                let p = |a: f32, b: f32| sk::Point::from_xy(c.x + ux * a + px * b, c.y + uy * a + py * b);
                let s = p(rx, 0.0);
                b2.move_to(s.x, s.y);
                for (q1, q2, e) in [((rx, ry * k), (rx * k, ry), (0.0, ry)), ((-rx * k, ry), (-rx, ry * k), (-rx, 0.0)), ((-rx, -ry * k), (-rx * k, -ry), (0.0, -ry)), ((rx * k, -ry), (rx, -ry * k), (rx, 0.0))] {
                    let (a1, a2, a3) = (p(q1.0, q1.1), p(q2.0, q2.1), p(e.0, e.1));
                    b2.cubic_to(a1.x, a1.y, a2.x, a2.y, a3.x, a3.y);
                }
                b2.close();
                pb = b2;
                filled = true;
                shorten = 0.0;
            }
            "diamond" => {
                let c = tip;
                let p = |a: f32, b: f32| sk::Point::from_xy(c.x + ux * a + px * b, c.y + uy * a + py * b);
                for (i, (a1, b1)) in [(hl / 2.0, 0.0), (0.0, hw), (-hl / 2.0, 0.0), (0.0, -hw)].iter().enumerate() {
                    let q = p(*a1, *b1);
                    if i == 0 {
                        pb.move_to(q.x, q.y);
                    } else {
                        pb.line_to(q.x, q.y);
                    }
                }
                pb.close();
                filled = true;
                shorten = 0.0;
            }
            "arrow" => {
                let l1 = sk::Point::from_xy(base.x + px * hw, base.y + py * hw);
                let l2 = sk::Point::from_xy(base.x - px * hw, base.y - py * hw);
                pb.move_to(l1.x, l1.y);
                pb.line_to(tip.x, tip.y);
                pb.line_to(l2.x, l2.y);
                filled = false;
                shorten = w / 2.0;
            }
            "stealth" => {
                let notch = sk::Point::from_xy(tip.x - ux * hl * 0.6, tip.y - uy * hl * 0.6);
                pb.move_to(tip.x, tip.y);
                pb.line_to(base.x + px * hw, base.y + py * hw);
                pb.line_to(notch.x, notch.y);
                pb.line_to(base.x - px * hw, base.y - py * hw);
                pb.close();
                filled = true;
                shorten = hl * 0.6;
            }
            _ => {
                pb.move_to(tip.x, tip.y);
                pb.line_to(base.x + px * hw, base.y + py * hw);
                pb.line_to(base.x - px * hw, base.y - py * hw);
                pb.close();
                filled = true;
                // The line ends where the triangle is as wide as the line.
                shorten = (hl * w / (2.0f32 * hw).max(1e-6)).min(hl);
            }
        }
        if let Some(p) = pb.finish() {
            heads.push((p, filled));
        }
        shorten
    };
    if let (Some(a), Some(s), Some(n)) = (&line.head, first, second) {
        shorten_start = mk(s, n, a);
    }
    if let (Some(a), Some(e), Some(b)) = (&line.tail, last, before_last) {
        shorten_end = mk(e, b, a);
    }
    // Shorten the first and last segments along their direction.
    let mut pb = sk::PathBuilder::new();
    let n = pts.len();
    let last_draw = pts.iter().rposition(|s| !matches!(s, sk::PathSegment::MoveTo(_) | sk::PathSegment::Close));
    for (i, s) in pts.iter().enumerate() {
        match *s {
            sk::PathSegment::MoveTo(p) => {
                let p = if i == 0 && shorten_start > 0.0 { if let Some(nx) = second { move_toward(p, nx, shorten_start) } else { p } } else { p };
                pb.move_to(p.x, p.y);
            }
            sk::PathSegment::LineTo(p) => {
                let p = if Some(i) == last_draw && shorten_end > 0.0 { before_last.map_or(p, |b| move_toward(p, b, shorten_end)) } else { p };
                pb.line_to(p.x, p.y);
            }
            sk::PathSegment::QuadTo(a, p) => {
                let p = if Some(i) == last_draw && shorten_end > 0.0 { move_toward(p, a, shorten_end) } else { p };
                pb.quad_to(a.x, a.y, p.x, p.y);
            }
            sk::PathSegment::CubicTo(a, b, p) => {
                let p = if Some(i) == last_draw && shorten_end > 0.0 { move_toward(p, b, shorten_end) } else { p };
                pb.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y);
            }
            sk::PathSegment::Close => pb.close(),
        }
    }
    let _ = n;
    (pb.finish().unwrap_or_else(|| path.clone()), heads)
}

fn move_toward(p: sk::Point, toward: sk::Point, d: f32) -> sk::Point {
    let (dx, dy) = (toward.x - p.x, toward.y - p.y);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return p;
    }
    let d = d.min(len * 0.9);
    sk::Point::from_xy(p.x + dx / len * d, p.y + dy / len * d)
}

/// Bounding box (x0, y0, x1, y1) of pixels with any alpha.
pub fn alpha_bbox(pm: &Pixmap) -> Option<(i32, i32, i32, i32)> {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let d = pm.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        let row = &d[y * w * 4..(y + 1) * w * 4];
        let Some(first) = row.chunks_exact(4).position(|p| p[3] != 0) else { continue };
        let last = row.chunks_exact(4).rposition(|p| p[3] != 0).unwrap_or(first);
        x0 = x0.min(first);
        x1 = x1.max(last + 1);
        y0 = y0.min(y);
        y1 = y1.max(y + 1);
    }
    (x1 > x0 && y1 > y0).then_some((x0 as i32, y0 as i32, x1 as i32, y1 as i32))
}
