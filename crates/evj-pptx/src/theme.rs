//! Theme part: colour scheme, major/minor fonts and the style matrix (fill / line / effect /
//! background styles referenced by `p:style` and `p:bgRef`).
use crate::color::Rgba;
use crate::xml::{self, N};
use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct FontSet {
    pub latin: String,
    pub ea: String,
    pub cs: String,
}

#[derive(Debug, Clone, Default)]
pub struct Theme<'a> {
    pub colors: HashMap<String, Rgba>,
    pub major: FontSet,
    pub minor: FontSet,
    pub fill_styles: Vec<N<'a>>,
    pub bg_fill_styles: Vec<N<'a>>,
    pub line_styles: Vec<N<'a>>,
    pub effect_styles: Vec<N<'a>>,
}

/// Office 2013+ default theme colours, for files without a theme part.
pub fn default_colors() -> HashMap<String, Rgba> {
    [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "44546A"),
        ("lt2", "E7E6E6"),
        ("accent1", "4472C4"),
        ("accent2", "ED7D31"),
        ("accent3", "A5A5A5"),
        ("accent4", "FFC000"),
        ("accent5", "5B9BD5"),
        ("accent6", "70AD47"),
        ("hlink", "0563C1"),
        ("folHlink", "954F72"),
    ]
    .iter()
    .filter_map(|(k, v)| Some((k.to_string(), Rgba::from_hex(v)?)))
    .collect()
}

fn font_set(n: Option<N>) -> FontSet {
    let get = |k: &str| n.and_then(|n| xml::child(n, k)).and_then(|f| xml::attr(f, "typeface")).unwrap_or("").to_string();
    FontSet { latin: get("latin"), ea: get("ea"), cs: get("cs") }
}

impl<'a> Theme<'a> {
    pub fn parse(root: Option<N<'a>>) -> Theme<'a> {
        let mut t = Theme { colors: default_colors(), major: FontSet { latin: "Calibri Light".into(), ..Default::default() }, minor: FontSet { latin: "Calibri".into(), ..Default::default() }, ..Default::default() };
        let Some(root) = root else { return t };
        let Some(el) = xml::child(root, "themeElements") else { return t };
        if let Some(cs) = xml::child(el, "clrScheme") {
            let ctx = crate::color::ColorCtx::default();
            for c in xml::kids(cs) {
                if let Some(v) = crate::color::color_in(c, &ctx) {
                    t.colors.insert(xml::name(c).to_string(), v);
                }
            }
        }
        if let Some(fs) = xml::child(el, "fontScheme") {
            let major = font_set(xml::child(fs, "majorFont"));
            let minor = font_set(xml::child(fs, "minorFont"));
            if !major.latin.is_empty() {
                t.major = major;
            }
            if !minor.latin.is_empty() {
                t.minor = minor;
            }
        }
        if let Some(fm) = xml::child(el, "fmtScheme") {
            let list = |k: &str| xml::child(fm, k).map(xml::kids).unwrap_or_default();
            t.fill_styles = list("fillStyleLst");
            t.bg_fill_styles = list("bgFillStyleLst");
            t.line_styles = list("lnStyleLst");
            t.effect_styles = list("effectStyleLst");
        }
        t
    }

    /// `+mj-lt`, `+mn-ea`, … → the theme font; anything else unchanged.
    pub fn font<'s>(&'s self, name: &'s str) -> &'s str {
        match name {
            "+mj-lt" => &self.major.latin,
            "+mj-ea" => &self.major.ea,
            "+mj-cs" => &self.major.cs,
            "+mn-lt" => &self.minor.latin,
            "+mn-ea" => &self.minor.ea,
            "+mn-cs" => &self.minor.cs,
            other => other,
        }
    }

    /// Fill style `idx` (1-based; 1000+ = background list).
    pub fn fill_style(&self, idx: i64) -> Option<N<'a>> {
        if idx >= 1001 {
            return self.bg_fill_styles.get((idx - 1001) as usize).copied();
        }
        if idx < 1 {
            return None;
        }
        self.fill_styles.get((idx - 1) as usize).copied()
    }

    pub fn line_style(&self, idx: i64) -> Option<N<'a>> {
        if idx < 1 {
            return None;
        }
        self.line_styles.get((idx - 1) as usize).copied()
    }

    pub fn effect_style(&self, idx: i64) -> Option<N<'a>> {
        if idx < 1 {
            return None;
        }
        self.effect_styles.get((idx - 1) as usize).copied()
    }
}
