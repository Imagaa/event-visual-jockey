//! Presentation structure: slide size, slide order, slide → layout → master → theme chains,
//! notes, table styles and embedded fonts.
use crate::color::{ColorCtx, Rgba};
use crate::opc::{Package, Rel};
use crate::theme::Theme;
use crate::xml::{self, Docs, N};
use std::collections::HashMap;

/// Default slide size when the file does not say: 16:9, 13.333 × 7.5 in.
pub const DEFAULT_SIZE: (f64, f64) = (12_192_000.0, 6_858_000.0);

#[derive(Debug, Clone)]
pub struct SlideRef {
    pub part: String,
    pub layout: Option<String>,
    pub master: Option<String>,
    pub theme: Option<String>,
    pub notes: Option<String>,
    pub hidden: bool,
}

/// An embedded font face: family and style, part name.
#[derive(Debug, Clone)]
pub struct EmbeddedFont {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub part: String,
}

pub struct Deck<'a> {
    pub pkg: &'a Package,
    pub docs: &'a Docs<'a>,
    pub pres_part: String,
    /// Slide size in EMU.
    pub size: (f64, f64),
    pub slides: Vec<SlideRef>,
    pub default_text_style: Option<N<'a>>,
    pub themes: HashMap<String, Theme<'a>>,
    /// Table style id → `a:tblStyle` node (from tableStyles.xml).
    pub table_styles: HashMap<String, N<'a>>,
    pub default_table_style: Option<String>,
    pub embedded_fonts: Vec<EmbeddedFont>,
    /// Slides in the slide list whose XML could not be read (left out of `slides`).
    pub unreadable: Vec<String>,
    rels_cache: std::cell::RefCell<HashMap<String, std::rc::Rc<Vec<Rel>>>>,
}

impl<'a> Deck<'a> {
    pub fn open(pkg: &'a Package, docs: &'a Docs<'a>) -> anyhow::Result<Deck<'a>> {
        let pres_part = pkg.main_part().filter(|p| docs.root(p).is_some()).unwrap_or_else(|| "ppt/presentation.xml".to_string());
        let pres = docs.root(&pres_part).ok_or_else(|| anyhow::anyhow!("the presentation part cannot be read (damaged file?)"))?;
        let mut deck = Deck {
            pkg,
            docs,
            pres_part: pres_part.clone(),
            size: DEFAULT_SIZE,
            slides: Vec::new(),
            default_text_style: xml::child(pres, "defaultTextStyle"),
            themes: HashMap::new(),
            table_styles: HashMap::new(),
            default_table_style: None,
            embedded_fonts: Vec::new(),
            unreadable: Vec::new(),
            rels_cache: Default::default(),
        };
        if let Some(sz) = xml::child(pres, "sldSz") {
            let cx = xml::f64a(sz, "cx").unwrap_or(0.0);
            let cy = xml::f64a(sz, "cy").unwrap_or(0.0);
            // Office's own bounds: 1 in … 56 in.
            if (914_400.0..=51_206_400.0).contains(&cx) && (914_400.0..=51_206_400.0).contains(&cy) {
                deck.size = (cx, cy);
            }
        }
        let pres_rels = deck.rels(&pres_part);
        let by_id = |id: &str| pres_rels.iter().find(|r| r.id == id && !r.external).map(|r| r.target.clone());
        let mut slide_parts: Vec<String> = xml::child(pres, "sldIdLst")
            .map(|l| xml::kids(l).into_iter().filter_map(|s| xml::attr_ns(s, "id").and_then(by_id)).collect())
            .unwrap_or_default();
        if slide_parts.is_empty() {
            // No (readable) slide list: take the slide relationships in part-name order.
            let mut v: Vec<String> = pres_rels.iter().filter(|r| r.kind == "slide").map(|r| r.target.clone()).collect();
            v.sort_by_key(|p| natural_key(p));
            slide_parts = v;
        }
        let mut seen = std::collections::HashSet::new();
        for part in slide_parts {
            if !seen.insert(part.to_ascii_lowercase()) {
                continue;
            }
            if docs.root(&part).is_none() {
                deck.unreadable.push(part);
                continue;
            }
            let rels = deck.rels(&part);
            let layout = rels.iter().find(|r| r.kind == "slideLayout").map(|r| r.target.clone());
            let notes = rels.iter().find(|r| r.kind == "notesSlide").map(|r| r.target.clone());
            let master = layout.as_ref().and_then(|l| deck.rels(l).iter().find(|r| r.kind == "slideMaster").map(|r| r.target.clone()));
            let theme = master.as_ref().and_then(|m| deck.rels(m).iter().find(|r| r.kind == "theme").map(|r| r.target.clone()));
            let hidden = docs.root(&part).and_then(|s| xml::boola(s, "show")).is_some_and(|show| !show);
            deck.slides.push(SlideRef { part, layout, master, theme, notes, hidden });
        }
        let theme_parts: Vec<String> = deck.slides.iter().filter_map(|s| s.theme.clone()).collect();
        for t in theme_parts {
            if !deck.themes.contains_key(&t) {
                deck.themes.insert(t.clone(), Theme::parse(docs.root(&t)));
            }
        }
        if let Some(ts) = pres_rels.iter().find(|r| r.kind == "tableStyles").and_then(|r| docs.root(&r.target)) {
            deck.default_table_style = xml::attr(ts, "def").map(str::to_string);
            for s in xml::children(ts, "tblStyle") {
                if let Some(id) = xml::attr(s, "styleId") {
                    deck.table_styles.insert(id.to_string(), s);
                }
            }
        }
        if let Some(list) = xml::child(pres, "embeddedFontLst") {
            for ef in xml::children(list, "embeddedFont") {
                let Some(family) = xml::child(ef, "font").and_then(|f| xml::attr(f, "typeface")) else { continue };
                for (k, bold, italic) in [("regular", false, false), ("bold", true, false), ("italic", false, true), ("boldItalic", true, true)] {
                    if let Some(part) = xml::child(ef, k).and_then(|n| xml::attr_ns(n, "id")).and_then(by_id) {
                        deck.embedded_fonts.push(EmbeddedFont { family: family.to_string(), bold, italic, part });
                    }
                }
            }
        }
        Ok(deck)
    }

    pub fn rels(&self, part: &str) -> std::rc::Rc<Vec<Rel>> {
        if let Some(r) = self.rels_cache.borrow().get(part) {
            return r.clone();
        }
        let r = std::rc::Rc::new(self.pkg.rels(part));
        self.rels_cache.borrow_mut().insert(part.to_string(), r.clone());
        r
    }

    /// Internal relationship target by id.
    pub fn rel_target(&self, part: &str, id: &str) -> Option<String> {
        self.rels(part).iter().find(|r| r.id == id && !r.external).map(|r| r.target.clone())
    }

    pub fn theme(&self, s: &SlideRef) -> Theme<'a> {
        s.theme.as_ref().and_then(|t| self.themes.get(t)).cloned().unwrap_or_else(|| Theme::parse(None))
    }

    /// Colour context of a slide: theme colours + master colour map + overrides
    /// (slide's `clrMapOvr`, else the layout's).
    pub fn color_ctx(&self, s: &SlideRef, theme: &Theme) -> ColorCtx {
        let mut map = HashMap::new();
        let read_map = |n: N, map: &mut HashMap<String, String>| {
            for a in n.attributes() {
                map.insert(a.name().to_string(), a.value().to_string());
            }
        };
        if let Some(cm) = s.master.as_ref().and_then(|m| self.docs.root(m)).and_then(|m| xml::child(m, "clrMap")) {
            read_map(cm, &mut map);
        }
        let ovr = |part: &Option<String>| part.as_ref().and_then(|p| self.docs.root(p)).and_then(|r| xml::path(r, &["clrMapOvr", "overrideClrMapping"]));
        if let Some(o) = ovr(&Some(s.part.clone())).or_else(|| ovr(&s.layout)) {
            read_map(o, &mut map);
        }
        ColorCtx { scheme: theme.colors.clone(), map, ph: None }
    }

    /// Speaker notes: the text of the notes page's body placeholder.
    pub fn notes(&self, s: &SlideRef) -> String {
        let Some(root) = s.notes.as_ref().and_then(|n| self.docs.root(n)) else { return String::new() };
        let Some(tree) = xml::path(root, &["cSld", "spTree"]) else { return String::new() };
        for sp in tree.descendants().filter(|n| n.is_element() && n.tag_name().name() == "sp") {
            let ph = xml::path(sp, &["nvSpPr", "nvPr", "ph"]);
            if ph.and_then(|p| xml::attr(p, "type")) == Some("body")
                && let Some(body) = xml::child(sp, "txBody") {
                    return paragraphs_text(body);
                }
        }
        String::new()
    }
}

/// Plain text of a text body: paragraphs joined by newlines, `a:br` as newline.
pub fn paragraphs_text(body: N) -> String {
    let mut out = Vec::new();
    for p in xml::children(body, "p") {
        let mut s = String::new();
        for r in xml::kids(p) {
            match xml::name(r) {
                "r" | "fld" => s.push_str(&xml::text_of(r)),
                "br" => s.push('\n'),
                _ => {}
            }
        }
        out.push(s);
    }
    let text = out.join("\n");
    text.trim_end().to_string()
}

/// "slide10.xml" after "slide9.xml".
fn natural_key(s: &str) -> (String, u64) {
    let digits: String = s.chars().rev().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
    let stem = s.trim_end_matches(|c: char| !c.is_ascii_digit()).trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
    (stem, digits.parse().unwrap_or(0))
}

/// The background fill of a slide, following slide → layout → master.
pub fn background_node<'a>(chain: &[N<'a>]) -> Option<N<'a>> {
    chain.iter().find_map(|r| xml::path(*r, &["cSld", "bg"]))
}

#[allow(dead_code)]
pub(crate) fn rgba_debug(c: Rgba) -> String {
    c.to_hex()
}
