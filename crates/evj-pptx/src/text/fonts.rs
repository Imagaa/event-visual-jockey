//! Font lookup: fonts embedded in the PPTX, then system fonts, then the bundled metric-compatible
//! substitutes (Carlito, Caladea, Liberation), then per-character fallback for other scripts.
use fontdb::{Database, Family, ID, Query, Stretch, Style, Weight};
use rustybuzz::ttf_parser;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Metric-compatible substitutes, most specific first.
const SUBSTITUTES: &[(&str, &[&str])] = &[
    ("calibri", &["Carlito"]),
    ("calibri light", &["Carlito"]),
    ("cambria", &["Caladea"]),
    ("cambria math", &["Caladea"]),
    ("arial", &["Liberation Sans", "Arimo", "Helvetica"]),
    ("helvetica", &["Liberation Sans", "Arial"]),
    ("helvetica neue", &["Liberation Sans", "Arial"]),
    ("arial narrow", &["Liberation Sans Narrow", "Liberation Sans"]),
    ("times new roman", &["Liberation Serif", "Tinos", "Times"]),
    ("times", &["Liberation Serif", "Times New Roman"]),
    ("courier new", &["Liberation Mono", "Cousine", "Courier"]),
    ("courier", &["Liberation Mono", "Courier New"]),
    ("segoe ui", &["Liberation Sans", "Arial"]),
    ("segoe ui light", &["Liberation Sans", "Arial"]),
    ("segoe ui semibold", &["Liberation Sans", "Arial"]),
    ("verdana", &["DejaVu Sans", "Liberation Sans"]),
    ("tahoma", &["DejaVu Sans", "Liberation Sans"]),
    ("trebuchet ms", &["Liberation Sans"]),
    ("century gothic", &["Liberation Sans"]),
    ("gill sans mt", &["Gill Sans", "Liberation Sans"]),
    ("franklin gothic medium", &["Liberation Sans"]),
    ("georgia", &["Liberation Serif"]),
    ("garamond", &["Liberation Serif"]),
    ("book antiqua", &["Palatino", "Liberation Serif"]),
    ("palatino linotype", &["Palatino", "Liberation Serif"]),
    ("consolas", &["Menlo", "Liberation Mono"]),
    ("lucida console", &["Menlo", "Liberation Mono"]),
    ("aptos", &["Carlito"]),
    ("aptos display", &["Carlito"]),
];

/// Fonts tried for characters the chosen font lacks (first that has the glyph wins).
const FALLBACKS: &[&str] = &[
    "Segoe UI Symbol",
    "Segoe UI",
    "Arial Unicode MS",
    "Microsoft YaHei",
    "Yu Gothic",
    "MS Gothic",
    "SimSun",
    "Malgun Gothic",
    "Nirmala UI",
    "Leelawadee UI",
    "Segoe UI Historic",
    "Hiragino Sans",
    "PingFang SC",
    "Apple SD Gothic Neo",
    "Geeza Pro",
    "Apple Symbols",
    "Menlo",
    "Noto Sans",
    "DejaVu Sans",
    "Liberation Sans",
    "Carlito",
];

/// A loaded face with the metrics the layout needs (font units).
pub struct FaceData {
    pub id: ID,
    pub data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    pub index: u32,
    pub upem: f64,
    /// Line ascent / descent (positive), as GDI reports them (usWin metrics).
    pub ascent: f64,
    pub descent: f64,
    pub underline: (f64, f64),
    pub strike: (f64, f64),
    pub bold: bool,
    pub italic: bool,
    /// Symbol-encoded font (Wingdings…): chars live at U+F000+.
    pub symbol: bool,
    pub family: String,
    outlines: RefCell<HashMap<u16, Option<Rc<resvg::tiny_skia::Path>>>>,
}

impl FaceData {
    pub fn bytes(&self) -> &[u8] {
        (*self.data).as_ref()
    }

    pub fn face(&self) -> Option<rustybuzz::Face<'_>> {
        rustybuzz::Face::from_slice(self.bytes(), self.index)
    }

    /// Glyph for a character (symbol fonts: also U+F0xx).
    pub fn glyph(&self, face: &ttf_parser::Face, c: char) -> Option<ttf_parser::GlyphId> {
        let g = face.glyph_index(c).filter(|g| g.0 != 0);
        if g.is_some() || !self.symbol {
            return g;
        }
        symbol_glyph(face, c)
    }

    pub fn has_char(&self, c: char) -> bool {
        self.face().is_some_and(|f| self.glyph(&f, c).is_some())
    }

    /// Glyph outline in font units (y up), cached.
    pub fn outline(&self, gid: u16) -> Option<Rc<resvg::tiny_skia::Path>> {
        if let Some(p) = self.outlines.borrow().get(&gid) {
            return p.clone();
        }
        let p = self.face().and_then(|f| {
            let mut b = PathSink(resvg::tiny_skia::PathBuilder::new());
            f.outline_glyph(ttf_parser::GlyphId(gid), &mut b)?;
            b.0.finish().map(Rc::new)
        });
        if self.outlines.borrow().len() < 20_000 {
            self.outlines.borrow_mut().insert(gid, p.clone());
        }
        p
    }
}

/// Glyph from a (3,0) symbol cmap (ttf-parser's lookup only reads Unicode subtables):
/// the code itself, or U+F000 + code for 8-bit codes as Windows maps them.
pub fn symbol_glyph(face: &ttf_parser::Face, c: char) -> Option<ttf_parser::GlyphId> {
    let cmap = face.tables().cmap?;
    let u = c as u32;
    for s in cmap.subtables {
        if s.platform_id == ttf_parser::PlatformId::Windows && s.encoding_id == 0 {
            if let Some(g) = s.glyph_index(u).filter(|g| g.0 != 0) {
                return Some(g);
            }
            if u < 0x100 {
                if let Some(g) = s.glyph_index(0xF000 + u).filter(|g| g.0 != 0) {
                    return Some(g);
                }
            }
        }
    }
    None
}

struct PathSink(resvg::tiny_skia::PathBuilder);

impl ttf_parser::OutlineBuilder for PathSink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

/// A face chosen for a run, with the styles the face lacks (drawn synthetically).
#[derive(Clone)]
pub struct Chosen {
    pub face: Rc<FaceData>,
    pub fake_bold: bool,
    pub fake_italic: bool,
}

pub struct FontStore {
    db: Database,
    /// Embedded family (lower case) → faces.
    embedded: HashMap<String, Vec<ID>>,
    faces: RefCell<HashMap<ID, Option<Rc<FaceData>>>>,
    lookups: RefCell<HashMap<(String, bool, bool), Option<Chosen>>>,
    fallback: RefCell<HashMap<char, Option<ID>>>,
    scanned_all: RefCell<usize>,
}

#[derive(Default, Clone)]
pub struct FontOptions {
    /// Directories with the bundled fonts (Carlito, Caladea, Liberation…).
    pub dirs: Vec<PathBuf>,
    /// Scan the system's font folders.
    pub system: bool,
}

impl FontStore {
    pub fn new(opts: &FontOptions) -> FontStore {
        let mut db = Database::new();
        if opts.system {
            db.load_system_fonts();
        }
        for d in &opts.dirs {
            db.load_fonts_dir(d);
        }
        FontStore { db, embedded: HashMap::new(), faces: Default::default(), lookups: Default::default(), fallback: Default::default(), scanned_all: RefCell::new(0) }
    }

    /// Registers a font embedded in the presentation under its PPTX family name.
    pub fn add_embedded(&mut self, family: &str, data: Vec<u8>) -> bool {
        let Some(font) = crate::text::embedded::decode(&data) else { return false };
        let ids = self.db.load_font_source(fontdb::Source::Binary(Arc::new(font)));
        if ids.is_empty() {
            return false;
        }
        self.embedded.entry(family.to_ascii_lowercase()).or_default().extend(ids.iter().copied());
        self.lookups.borrow_mut().clear();
        true
    }

    pub fn face_count(&self) -> usize {
        self.db.len()
    }

    fn load(&self, id: ID) -> Option<Rc<FaceData>> {
        if let Some(f) = self.faces.borrow().get(&id) {
            return f.clone();
        }
        let info = self.db.face(id);
        let family = info.and_then(|i| i.families.first()).map(|f| f.0.clone()).unwrap_or_default();
        let data: Option<Arc<dyn AsRef<[u8]> + Send + Sync>> = match self.db.face_source(id) {
            Some((fontdb::Source::Binary(b), _)) => Some(b),
            Some((fontdb::Source::SharedFile(_, b), _)) => Some(b),
            Some((fontdb::Source::File(p), _)) => std::fs::read(p).ok().map(|v| Arc::new(v) as Arc<dyn AsRef<[u8]> + Send + Sync>),
            None => None,
        };
        let index = self.db.face_source(id).map_or(0, |(_, i)| i);
        let fd = data.and_then(|data| {
            let bytes: &[u8] = (*data).as_ref();
            let f = ttf_parser::Face::parse(bytes, index).ok()?;
            let upem = f.units_per_em().max(16) as f64;
            let os2 = f.tables().os2;
            let (mut ascent, mut descent) = match os2 {
                Some(o) if o.windows_ascender() != 0 || o.windows_descender() != 0 => (o.windows_ascender() as u16 as f64, (-(o.windows_descender() as i32)) as u16 as f64),
                _ => (f.ascender() as f64, -(f.descender() as f64)),
            };
            if ascent + descent <= 0.0 {
                ascent = upem * 0.9;
                descent = upem * 0.25;
            }
            let ul = f.underline_metrics().map_or((-0.1 * upem, 0.05 * upem), |m| (m.position as f64, m.thickness.max(1) as f64));
            let st = os2.map(|o| o.strikeout_metrics()).map_or((0.26 * upem, 0.05 * upem), |m| (m.position as f64, m.thickness.max(1) as f64));
            let symbol = f.tables().cmap.is_some_and(|c| c.subtables.into_iter().any(|s| s.platform_id == ttf_parser::PlatformId::Windows && s.encoding_id == 0));
            Some(Rc::new(FaceData { id, data: data.clone(), index, upem, ascent, descent, underline: ul, strike: st, bold: f.is_bold() || f.weight().to_number() >= 600, italic: f.is_italic() || f.is_oblique(), symbol, family: family.clone(), outlines: Default::default() }))
        });
        self.faces.borrow_mut().insert(id, fd.clone());
        fd
    }

    fn query(&self, family: &str, bold: bool, italic: bool, weight: Option<u16>) -> Option<ID> {
        let q = Query { families: &[Family::Name(family)], weight: Weight(weight.unwrap_or(if bold { 700 } else { 400 })), stretch: Stretch::Normal, style: if italic { Style::Italic } else { Style::Normal } };
        let id = self.db.query(&q)?;
        // fontdb falls back to any face of another family only for generic families; a named
        // query returns that family or nothing — but double-check the name.
        let info = self.db.face(id)?;
        info.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(family)).then_some(id)
    }

    fn best_embedded(&self, ids: &[ID], bold: bool, italic: bool) -> Option<ID> {
        ids.iter()
            .copied()
            .min_by_key(|id| {
                let Some(i) = self.db.face(*id) else { return 9 };
                let b = i.weight.0 >= 600;
                let it = i.style != Style::Normal;
                (b != bold) as u8 * 2 + (it != italic) as u8
            })
    }

    fn chosen(&self, id: ID, bold: bool, italic: bool) -> Option<Chosen> {
        let face = self.load(id)?;
        Some(Chosen { fake_bold: bold && !face.bold, fake_italic: italic && !face.italic, face })
    }

    /// The face for a typeface name as PowerPoint would pick it, or a substitute.
    pub fn resolve(&self, name: &str, bold: bool, italic: bool) -> Option<Chosen> {
        let key = (name.to_ascii_lowercase(), bold, italic);
        if let Some(c) = self.lookups.borrow().get(&key) {
            return c.clone();
        }
        let c = self.resolve_uncached(name.trim(), bold, italic);
        self.lookups.borrow_mut().insert(key, c.clone());
        c
    }

    fn resolve_uncached(&self, name: &str, bold: bool, italic: bool) -> Option<Chosen> {
        let lower = name.to_ascii_lowercase();
        if let Some(ids) = self.embedded.get(&lower) {
            if let Some(id) = self.best_embedded(ids, bold, italic) {
                return self.chosen(id, bold, italic);
            }
        }
        if !name.is_empty() {
            if let Some(id) = self.query(name, bold, italic, None) {
                return self.chosen(id, bold, italic);
            }
            // "Calibri Light", "Segoe UI Semibold": family + weight word.
            for (word, w) in [(" light", 300u16), (" semilight", 350), (" semibold", 600), (" bold", 700), (" black", 900), (" medium", 500), (" thin", 100)] {
                if let Some(base) = lower.strip_suffix(word) {
                    if let Some(id) = self.query(&name[..base.len()], bold, italic, Some(if bold { 700 } else { w })) {
                        return self.chosen(id, bold, italic);
                    }
                }
            }
        }
        let subs: Vec<&str> = SUBSTITUTES.iter().find(|(k, _)| *k == lower).map(|(_, v)| v.to_vec()).unwrap_or_default();
        for s in subs {
            if let Some(id) = self.query(s, bold, italic, None) {
                return self.chosen(id, bold, italic);
            }
        }
        // Unknown font: a sans / serif / mono stand-in by name.
        let generic: &[&str] = if lower.contains("mono") || lower.contains("courier") || lower.contains("consol") || lower.contains("code") {
            &["Liberation Mono", "Courier New", "Menlo"]
        } else if lower.contains("serif") && !lower.contains("sans") || lower.contains("times") || lower.contains("roman") || lower.contains("garamond") || lower.contains("georgia") {
            &["Liberation Serif", "Times New Roman", "Times"]
        } else {
            &["Carlito", "Liberation Sans", "Arial", "Helvetica"]
        };
        for s in generic {
            if let Some(id) = self.query(s, bold, italic, None) {
                return self.chosen(id, bold, italic);
            }
        }
        // Anything at all.
        let id = self.db.faces().next()?.id;
        self.chosen(id, bold, italic)
    }

    /// A face that has `c`, preferring `preferred` typefaces (theme East Asian / complex fonts).
    pub fn fallback(&self, c: char, preferred: &[&str], bold: bool, italic: bool) -> Option<Chosen> {
        for p in preferred.iter().filter(|p| !p.is_empty()) {
            if let Some(ch) = self.resolve(p, bold, italic) {
                if ch.face.has_char(c) {
                    return Some(ch);
                }
            }
        }
        if let Some(hit) = self.fallback.borrow().get(&c) {
            return hit.and_then(|id| self.chosen(id, bold, italic));
        }
        let mut found = None;
        for name in FALLBACKS {
            if let Some(id) = self.query(name, bold, italic, None).or_else(|| self.query(name, false, false, None)) {
                if self.load(id).is_some_and(|f| f.has_char(c)) {
                    found = Some(id);
                    break;
                }
            }
        }
        if found.is_none() && *self.scanned_all.borrow() < 4 {
            // Last resort: scan every face (bounded: at most a few full scans per import).
            *self.scanned_all.borrow_mut() += 1;
            let ids: Vec<ID> = self.db.faces().map(|f| f.id).take(3000).collect();
            found = ids.into_iter().find(|id| self.load(*id).is_some_and(|f| f.has_char(c)));
        }
        self.fallback.borrow_mut().insert(c, found);
        found.and_then(|id| self.chosen(id, bold, italic))
    }
}

/// Bundled font directories next to the executable / in the source tree.
pub fn default_font_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            v.push(dir.join("fonts"));
        }
    }
    v.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts"));
    v.into_iter().filter(|d| d.is_dir()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled() -> FontStore {
        FontStore::new(&FontOptions { dirs: default_font_dirs(), system: false })
    }

    #[test]
    fn substitutes_are_metric_compatible_fonts() {
        let s = bundled();
        assert_eq!(s.resolve("Calibri", false, false).unwrap().face.family, "Carlito");
        assert_eq!(s.resolve("Cambria", false, false).unwrap().face.family, "Caladea");
        assert_eq!(s.resolve("Arial", false, false).unwrap().face.family, "Liberation Sans");
        assert_eq!(s.resolve("Times New Roman", false, false).unwrap().face.family, "Liberation Serif");
        assert_eq!(s.resolve("Courier New", false, false).unwrap().face.family, "Liberation Mono");
        let b = s.resolve("Calibri", true, false).unwrap();
        assert!(b.face.bold && !b.fake_bold);
        let i = s.resolve("Arial", true, true).unwrap();
        assert!(i.face.bold && i.face.italic);
    }

    #[test]
    fn unknown_fonts_get_a_stand_in() {
        let s = bundled();
        assert_eq!(s.resolve("Foo Sans Unknown", false, false).unwrap().face.family, "Carlito");
        assert_eq!(s.resolve("Some Mono", false, false).unwrap().face.family, "Liberation Mono");
        assert_eq!(s.resolve("", false, false).unwrap().face.family, "Carlito");
    }

    #[test]
    fn carlito_metrics_match_calibri() {
        // Calibri: winAscent 1950, winDescent 550, 2048 units per em.
        let f = bundled().resolve("Calibri", false, false).unwrap().face;
        assert_eq!((f.ascent, f.descent, f.upem), (1950.0, 550.0, 2048.0));
    }
}
