//! Pictures: raster decoding (PNG, JPEG, GIF, BMP, TIFF) with size limits, SVG through resvg,
//! EMF / WMF through our own metafile renderer; blip effects; drawing into a shape.
use crate::color::Rgba;
use crate::opc::Package;
use resvg::tiny_skia::{self as sk, Pixmap, PixmapPaint, Transform};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Largest decoded raster side; bigger pictures are refused (and drawn as nothing).
const MAX_SIDE: u32 = 16_384;
const MAX_ALLOC: u64 = 1 << 30;

pub enum Source {
    Raster(Rc<image::RgbaImage>),
    Svg(Rc<resvg::usvg::Tree>),
    Meta(Rc<crate::metafile::Picture>),
}

impl Source {
    /// Natural size in pixels (vector: its declared size).
    pub fn size(&self) -> (f64, f64) {
        match self {
            Source::Raster(i) => (i.width() as f64, i.height() as f64),
            Source::Svg(t) => (t.size().width() as f64, t.size().height() as f64),
            Source::Meta(m) => m.size(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlipEffects {
    pub alpha: Option<f32>,
    pub grayscale: bool,
    /// (brightness, contrast) −1..1.
    pub lum: Option<(f32, f32)>,
    pub duotone: Option<(Rgba, Rgba)>,
    pub clr_change: Option<(Rgba, Rgba)>,
    pub bilevel: Option<f32>,
}

/// Decoded pictures, kept while they are likely to be drawn again (logos of masters and
/// layouts, the same photo on several slides) within a memory budget: the least recently used
/// are dropped first. Rasters far larger than the slide are reduced while decoding.
pub struct Media {
    cache: RefCell<Lru<Option<Rc<SourceHolder>>>>,
    /// Longest raster side kept (0 = full size).
    max_side: u32,
}

impl Default for Media {
    fn default() -> Self {
        Media::new(DEFAULT_BUDGET, 0)
    }
}

/// Bytes of decoded pictures kept between slides.
pub const DEFAULT_BUDGET: usize = 384 << 20;

/// Size-bounded least-recently-used map (small: a linear scan per eviction is fine).
pub struct Lru<V> {
    map: HashMap<String, (V, usize, u64)>,
    bytes: usize,
    budget: usize,
    clock: u64,
}

impl<V: Clone> Lru<V> {
    pub fn new(budget: usize) -> Lru<V> {
        Lru { map: HashMap::new(), bytes: 0, budget, clock: 0 }
    }
    pub fn get(&mut self, k: &str) -> Option<V> {
        self.clock += 1;
        let c = self.clock;
        self.map.get_mut(k).map(|e| {
            e.2 = c;
            e.0.clone()
        })
    }
    /// Inserts `v` costing `bytes`, then drops the least recently used others until within budget.
    pub fn put(&mut self, k: &str, v: V, bytes: usize) {
        self.clock += 1;
        if let Some(old) = self.map.insert(k.to_string(), (v, bytes, self.clock)) {
            self.bytes -= old.1;
        }
        self.bytes += bytes;
        while self.bytes > self.budget && self.map.len() > 1 {
            let Some(victim) = self.map.iter().filter(|(key, _)| key.as_str() != k).min_by_key(|(_, e)| e.2).map(|(key, _)| key.clone()) else { break };
            if let Some(e) = self.map.remove(&victim) {
                self.bytes -= e.1;
            }
        }
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Target size when a raster is worth reducing for slides that need at most `max` pixels on
/// the long side (None = keep it as decoded).
pub fn reduce_to(w: u32, h: u32, max: u32) -> Option<(u32, u32)> {
    // Below 1.5× the needed size, resizing costs more time than the memory it saves.
    if max == 0 || (w.max(h) as u64) * 2 <= max as u64 * 3 {
        return None;
    }
    Some(fit_side(w, h, max))
}

/// Size after fitting the longest side into `max` (0 = no limit), keeping the aspect.
pub fn fit_side(w: u32, h: u32, max: u32) -> (u32, u32) {
    if max == 0 || w.max(h) <= max {
        return (w, h);
    }
    let k = max as f64 / w.max(h) as f64;
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

pub struct SourceHolder(pub Source);

fn sniff(b: &[u8]) -> &'static str {
    if b.starts_with(b"\x89PNG") {
        "png"
    } else if b.starts_with(&[0xFF, 0xD8]) {
        "jpeg"
    } else if b.starts_with(b"GIF8") {
        "gif"
    } else if b.starts_with(b"BM") {
        "bmp"
    } else if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        "tiff"
    } else if b.len() > 44 && b[0..4] == [1, 0, 0, 0] && &b[40..44] == b" EMF" {
        "emf"
    } else if b.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) || (b.len() > 4 && (b[0..2] == [1, 0] || b[0..2] == [2, 0]) && b[2..4] == [9, 0]) {
        "wmf"
    } else if b.starts_with(&[0x1F, 0x8B]) {
        "gz"
    } else {
        let head = String::from_utf8_lossy(&b[..b.len().min(512)]).to_ascii_lowercase();
        if head.contains("<svg") || head.contains("<?xml") { "svg" } else { "?" }
    }
}

fn decode_raster(bytes: &[u8], max_side: u32) -> Option<image::RgbaImage> {
    let fmt = match sniff(bytes) {
        "png" => image::ImageFormat::Png,
        "jpeg" => image::ImageFormat::Jpeg,
        "gif" => image::ImageFormat::Gif,
        "bmp" => image::ImageFormat::Bmp,
        "tiff" => image::ImageFormat::Tiff,
        _ => return None,
    };
    let mut r = image::ImageReader::with_format(std::io::Cursor::new(bytes), fmt);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    r.limits(limits);
    let img = r.decode().ok()?;
    let img = match reduce_to(img.width(), img.height(), max_side) {
        // Integer area averaging: much faster than a filtered resize at these ratios.
        Some((w, h)) => img.thumbnail_exact(w, h),
        None => img,
    };
    Some(img.to_rgba8())
}

pub fn svg_tree(bytes: &[u8]) -> Option<resvg::usvg::Tree> {
    let opt = resvg::usvg::Options::default();
    let mut res = resvg::usvg::Resolvers::default();
    // Never touch the file system or the network from a document's SVG.
    res.image_href.resolve_string = Box::new(|_, _, _| None);
    resvg::usvg::Tree::from_data(bytes, &opt, &res).ok()
}

impl Media {
    /// `budget`: bytes of decoded pictures kept; `max_side`: longest raster side (0 = full).
    pub fn new(budget: usize, max_side: u32) -> Media {
        Media { cache: RefCell::new(Lru::new(budget)), max_side }
    }

    /// For slides drawn at most `w`×`h`: pictures keep twice that (room for crops and zooms).
    pub fn for_output(w: u32, h: u32) -> Media {
        Media::new(DEFAULT_BUDGET, (w.max(h).saturating_mul(2)).max(2048))
    }

    pub fn source(&self, pkg: &Package, part: &str) -> Option<Rc<SourceHolder>> {
        if let Some(s) = self.cache.borrow_mut().get(part) {
            return s;
        }
        let s = pkg.bytes(part).ok().and_then(|b| {
            let src = match sniff(&b) {
                "svg" | "gz" => Source::Svg(Rc::new(svg_tree(&b)?)),
                "emf" | "wmf" => Source::Meta(Rc::new(crate::metafile::Picture::parse(&b)?)),
                _ => Source::Raster(Rc::new(decode_raster(&b, self.max_side)?)),
            };
            Some(Rc::new(SourceHolder(src)))
        });
        let bytes = match s.as_deref() {
            Some(SourceHolder(Source::Raster(i))) => i.as_raw().len(),
            Some(_) => 1 << 20, // vector pictures: small, flat estimate
            None => 64,
        };
        self.cache.borrow_mut().put(part, s.clone(), bytes);
        s
    }

    /// Bytes of decoded pictures currently cached.
    pub fn cached_bytes(&self) -> usize {
        self.cache.borrow().bytes()
    }
}

fn premultiply(img: &image::RgbaImage) -> Option<Pixmap> {
    let mut data = img.as_raw().clone();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a < 255 {
            px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
        }
    }
    Pixmap::from_vec(data, sk::IntSize::from_wh(img.width(), img.height())?)
}

fn apply_effects(img: &mut image::RgbaImage, fx: &BlipEffects) {
    if !(fx.grayscale || fx.lum.is_some() || fx.duotone.is_some() || fx.clr_change.is_some() || fx.bilevel.is_some()) {
        return;
    }
    for px in img.pixels_mut() {
        let [mut r, mut g, mut b, mut a] = px.0.map(|v| v as f32 / 255.0);
        if let Some((from, to)) = fx.clr_change {
            let close = |x: f32, y: f32| (x - y).abs() < 0.02;
            if close(r, from.r) && close(g, from.g) && close(b, from.b) {
                (r, g, b) = (to.r, to.g, to.b);
                a *= to.a;
            }
        }
        if fx.grayscale {
            let y = 0.299 * r + 0.587 * g + 0.114 * b;
            (r, g, b) = (y, y, y);
        }
        if let Some((bright, contrast)) = fx.lum {
            let f = |c: f32| {
                let c = c + bright;
                let k = if contrast >= 0.0 { 1.0 / (1.0 - contrast).max(0.01) } else { 1.0 + contrast };
                (c - 0.5) * k + 0.5
            };
            (r, g, b) = (f(r), f(g), f(b));
        }
        if let Some(t) = fx.bilevel {
            let y = 0.299 * r + 0.587 * g + 0.114 * b;
            let v = if y >= t { 1.0 } else { 0.0 };
            (r, g, b) = (v, v, v);
        }
        if let Some((c1, c2)) = fx.duotone {
            let y = 0.299 * r + 0.587 * g + 0.114 * b;
            (r, g, b) = (c1.r + (c2.r - c1.r) * y, c1.g + (c2.g - c1.g) * y, c1.b + (c2.b - c1.b) * y);
        }
        px.0 = [r, g, b, a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    }
}

/// Renders a picture source to `w`×`h` pixels (vectors at that resolution, rasters resampled).
pub fn rasterize(src: &Source, w: u32, h: u32, fx: &BlipEffects, text: Option<&dyn crate::metafile::TextPainter>) -> Option<Pixmap> {
    let (w, h) = (w.clamp(1, 8192), h.clamp(1, 8192));
    match src {
        Source::Raster(img) => {
            let resized;
            let base: &image::RgbaImage = if img.width() > w.saturating_mul(3) / 2 || img.height() > h.saturating_mul(3) / 2 {
                // Downscale with a proper filter: bilinear sampling of a much larger image aliases.
                resized = image::imageops::resize(&**img, w.max(1), h.max(1), image::imageops::FilterType::Triangle);
                &resized
            } else {
                img
            };
            let mut owned;
            let base = if fx == &BlipEffects::default() {
                base
            } else {
                owned = base.clone();
                apply_effects(&mut owned, fx);
                &owned
            };
            premultiply(base)
        }
        Source::Svg(tree) => {
            let mut pm = Pixmap::new(w, h)?;
            let s = tree.size();
            let t = Transform::from_scale(w as f32 / s.width().max(1e-3), h as f32 / s.height().max(1e-3));
            resvg::render(tree, t, &mut pm.as_mut());
            post_effects(pm, fx)
        }
        Source::Meta(m) => {
            let pm = m.render_with(w, h, text)?;
            post_effects(pm, fx)
        }
    }
}

fn post_effects(pm: Pixmap, fx: &BlipEffects) -> Option<Pixmap> {
    if fx.grayscale || fx.lum.is_some() || fx.duotone.is_some() || fx.clr_change.is_some() || fx.bilevel.is_some() {
        let mut img = image::RgbaImage::from_raw(pm.width(), pm.height(), unpremultiply(&pm))?;
        apply_effects(&mut img, fx);
        return premultiply(&img);
    }
    Some(pm)
}

pub fn unpremultiply(pm: &Pixmap) -> Vec<u8> {
    let mut out = pm.data().to_vec();
    for px in out.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            px[0] = ((px[0] as u32 * 255 + a / 2) / a).min(255) as u8;
            px[1] = ((px[1] as u32 * 255 + a / 2) / a).min(255) as u8;
            px[2] = ((px[2] as u32 * 255 + a / 2) / a).min(255) as u8;
        }
    }
    out
}

/// Draws a picture so that its (cropped) image fills `dst` (local units) under `ts`,
/// clipped by `clip` (device-space mask) when given.
#[allow(clippy::too_many_arguments)]
pub fn draw_picture(target: &mut Pixmap, src: &Source, dst: sk::Rect, crop: (f64, f64, f64, f64), ts: Transform, fx: &BlipEffects, clip: Option<&sk::Mask>, text: Option<&dyn crate::metafile::TextPainter>) {
    let (l, t, r, b) = crop;
    let vis_w = (1.0 - l - r).max(1e-6);
    let vis_h = (1.0 - t - b).max(1e-6);
    // The whole image in local units.
    let full_w = dst.width() as f64 / vis_w;
    let full_h = dst.height() as f64 / vis_h;
    let left = dst.x() as f64 - l * full_w;
    let top = dst.y() as f64 - t * full_h;
    // Device-space size of the whole image, to pick the raster resolution.
    let (sx, sy) = scale_of(ts);
    let dev_w = (full_w * sx).abs().ceil().clamp(1.0, 8192.0) as u32;
    let dev_h = (full_h * sy).abs().ceil().clamp(1.0, 8192.0) as u32;
    let Some(pm) = rasterize(src, dev_w, dev_h, fx, text) else { return };
    let img_ts = ts.pre_translate(left as f32, top as f32).pre_scale((full_w / pm.width() as f64) as f32, (full_h / pm.height() as f64) as f32);
    let paint = PixmapPaint { opacity: fx.alpha.unwrap_or(1.0).clamp(0.0, 1.0), blend_mode: sk::BlendMode::SourceOver, quality: sk::FilterQuality::Bilinear };
    // Only the visible (cropped) part: clip to dst unless a mask already does.
    let own_clip;
    let clip = match clip {
        Some(c) => Some(c),
        None if l > 0.0 || t > 0.0 || r > 0.0 || b > 0.0 => {
            own_clip = rect_mask(target.width(), target.height(), dst, ts);
            own_clip.as_ref()
        }
        None => None,
    };
    target.draw_pixmap(0, 0, pm.as_ref(), &paint, img_ts, clip);
}

pub fn rect_mask(w: u32, h: u32, r: sk::Rect, ts: Transform) -> Option<sk::Mask> {
    let mut m = sk::Mask::new(w, h)?;
    let p = sk::PathBuilder::from_rect(r);
    m.fill_path(&p, sk::FillRule::Winding, true, ts);
    Some(m)
}

/// Length scale of a transform along x and y.
pub fn scale_of(t: Transform) -> (f64, f64) {
    let sx = ((t.sx as f64).powi(2) + (t.ky as f64).powi(2)).sqrt();
    let sy = ((t.kx as f64).powi(2) + (t.sy as f64).powi(2)).sqrt();
    (sx, sy)
}

#[cfg(test)]
mod tests {
    use super::{Lru, fit_side};

    #[test]
    fn lru_stays_within_budget_and_keeps_recent_entries() {
        let mut c: Lru<u32> = Lru::new(100);
        c.put("logo", 1, 10);
        c.put("a", 2, 40);
        assert_eq!(c.get("logo"), Some(1)); // the logo is used again
        c.put("b", 3, 40);
        c.put("c", 4, 40); // over budget: "a" is the least recently used
        assert!(c.bytes() <= 100, "{}", c.bytes());
        assert_eq!(c.get("a"), None);
        assert_eq!(c.get("logo"), Some(1));
        assert_eq!(c.get("c"), Some(4));
        // One entry larger than the budget is still kept (it is being drawn).
        c.put("huge", 5, 1000);
        assert_eq!(c.get("huge"), Some(5));
        assert_eq!(c.len(), 1);
        // Replacing an entry does not leak its size.
        let mut d: Lru<u32> = Lru::new(100);
        d.put("x", 1, 30);
        d.put("x", 2, 50);
        assert_eq!(d.bytes(), 50);
    }

    #[test]
    fn photos_are_only_reduced_when_it_saves_a_lot() {
        use super::reduce_to;
        assert_eq!(reduce_to(4000, 3000, 3840), None, "12 MP for a 1080p deck: resizing costs more than it saves");
        assert_eq!(reduce_to(6000, 4000, 3840), Some((3840, 2560)));
        assert_eq!(reduce_to(8000, 6000, 2048), Some((2048, 1536)));
        assert_eq!(reduce_to(1000, 800, 3840), None);
        assert_eq!(reduce_to(9000, 9000, 0), None, "0 = no limit");
    }

    #[test]
    fn big_photos_are_reduced_to_the_needed_size() {
        assert_eq!(fit_side(4000, 3000, 3840), (3840, 2880));
        assert_eq!(fit_side(6000, 4000, 3840), (3840, 2560));
        assert_eq!(fit_side(1000, 800, 3840), (1000, 800));
        assert_eq!(fit_side(4000, 3000, 0), (4000, 3000), "0 = no limit");
        assert_eq!(fit_side(100_000, 1, 2048), (2048, 1));
    }

    use super::*;

    #[test]
    fn sniffs_formats() {
        assert_eq!(sniff(b"\x89PNG\r\n"), "png");
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF]), "jpeg");
        assert_eq!(sniff(b"<svg xmlns=..."), "svg");
        assert_eq!(sniff(&[0xD7, 0xCD, 0xC6, 0x9A, 0, 0]), "wmf");
        assert_eq!(sniff(b"garbage"), "?");
    }

    #[test]
    fn broken_images_decode_to_nothing() {
        assert!(decode_raster(b"\x89PNG\r\n\x1a\nbroken", 0).is_none());
        assert!(decode_raster(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0], 0).is_none());
        assert!(svg_tree(b"<svg").is_none());
    }

    #[test]
    fn svg_cannot_load_local_files() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image xlink:href="/etc/hosts" width="10" height="10"/></svg>"#;
        let t = svg_tree(svg).unwrap();
        let pm = rasterize(&Source::Svg(Rc::new(t)), 10, 10, &BlipEffects::default(), None).unwrap();
        assert!(pm.data().iter().all(|&v| v == 0));
    }
}
