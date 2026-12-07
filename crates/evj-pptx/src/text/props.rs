//! Text properties and their inheritance: presentation default text style → master text
//! styles → master / layout placeholder list styles → shape list style → paragraph → run.
use crate::xml::{self, N};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spacing {
    /// Fraction of single line spacing.
    Pct(f64),
    /// Points.
    Pts(f64),
}

#[derive(Debug, Clone, Default)]
pub struct RProps<'a> {
    /// Points.
    pub size: Option<f64>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<String>,
    pub strike: Option<String>,
    pub caps: Option<String>,
    /// Character spacing, points.
    pub spacing: Option<f64>,
    /// Superscript (+) / subscript (−), fraction.
    pub baseline: Option<f64>,
    /// Kerning from this size up (points); 0 = always.
    pub kern: Option<f64>,
    pub latin: Option<String>,
    pub ea: Option<String>,
    pub cs: Option<String>,
    pub sym: Option<String>,
    /// solidFill / gradFill / noFill / pattFill / blipFill element.
    pub fill: Option<N<'a>>,
    pub line: Option<N<'a>>,
    pub highlight: Option<N<'a>>,
    pub effects: Option<N<'a>>,
    pub hlink: Option<bool>,
    pub lang: Option<String>,
}

macro_rules! over {
    ($s:ident, $o:ident, $($f:ident),*) => { $( if $o.$f.is_some() { $s.$f = $o.$f.clone(); } )* };
}

impl<'a> RProps<'a> {
    pub fn merge(&mut self, o: &RProps<'a>) {
        over!(self, o, size, bold, italic, underline, strike, caps, spacing, baseline, kern, latin, ea, cs, sym, fill, line, highlight, effects, hlink, lang);
    }

    pub fn parse(n: N<'a>) -> RProps<'a> {
        let s = |k| xml::attr(n, k).map(str::to_string);
        let mut r = RProps {
            size: xml::f64a(n, "sz").filter(|v| *v > 0.0).map(|v| (v / 100.0).clamp(0.5, 4000.0)),
            bold: xml::boola(n, "b"),
            italic: xml::boola(n, "i"),
            underline: s("u"),
            strike: s("strike"),
            caps: s("cap"),
            spacing: xml::f64a(n, "spc").map(|v| v / 100.0),
            baseline: xml::pcta(n, "baseline"),
            kern: xml::f64a(n, "kern").map(|v| v / 100.0),
            lang: s("lang"),
            ..Default::default()
        };
        for c in xml::kids(n) {
            match xml::name(c) {
                "solidFill" | "gradFill" | "noFill" | "pattFill" | "blipFill" | "grpFill" => r.fill = Some(c),
                "ln" => r.line = Some(c),
                "highlight" => r.highlight = Some(c),
                "effectLst" => r.effects = Some(c),
                "latin" => r.latin = xml::attr(c, "typeface").map(str::to_string),
                "ea" => r.ea = xml::attr(c, "typeface").map(str::to_string),
                "cs" => r.cs = xml::attr(c, "typeface").map(str::to_string),
                "sym" => r.sym = xml::attr(c, "typeface").map(str::to_string),
                "hlinkClick" => {
                    // A click action without a target (e.g. "next slide" jumps) is still a link.
                    r.hlink = Some(true);
                }
                _ => {}
            }
        }
        r
    }
}

#[derive(Debug, Clone)]
pub enum Bullet<'a> {
    None,
    Char(String),
    AutoNum { scheme: String, start: i64 },
    Blip(N<'a>),
}

#[derive(Debug, Clone)]
pub enum BuColor<'a> {
    Text,
    Color(N<'a>),
}

#[derive(Debug, Clone, Copy)]
pub enum BuSize {
    Text,
    Pct(f64),
    Pts(f64),
}

#[derive(Debug, Clone)]
pub enum BuFont {
    Text,
    Face(String),
}

#[derive(Debug, Clone, Default)]
pub struct PProps<'a> {
    pub align: Option<String>,
    /// EMU.
    pub mar_l: Option<f64>,
    pub mar_r: Option<f64>,
    pub indent: Option<f64>,
    pub def_tab: Option<f64>,
    pub rtl: Option<bool>,
    pub font_align: Option<String>,
    pub line_spacing: Option<Spacing>,
    pub space_before: Option<Spacing>,
    pub space_after: Option<Spacing>,
    pub bullet: Option<Bullet<'a>>,
    pub bu_color: Option<BuColor<'a>>,
    pub bu_size: Option<BuSize>,
    pub bu_font: Option<BuFont>,
    /// (position EMU, alignment)
    pub tabs: Option<Vec<(f64, String)>>,
    pub def_run: RProps<'a>,
}

fn spacing(n: Option<N>) -> Option<Spacing> {
    let n = n?;
    if let Some(p) = xml::child(n, "spcPct") {
        return xml::pcta(p, "val").map(|v| Spacing::Pct(v.clamp(0.0, 132.0)));
    }
    if let Some(p) = xml::child(n, "spcPts") {
        return xml::f64a(p, "val").map(|v| Spacing::Pts((v / 100.0).clamp(0.0, 1584.0)));
    }
    None
}

impl<'a> PProps<'a> {
    pub fn merge(&mut self, o: &PProps<'a>) {
        over!(self, o, align, mar_l, mar_r, indent, def_tab, rtl, font_align, line_spacing, space_before, space_after, bullet, bu_color, bu_size, bu_font, tabs);
        self.def_run.merge(&o.def_run);
    }

    pub fn parse(n: N<'a>) -> PProps<'a> {
        let emu = |k| xml::f64a(n, k).map(|v| v.clamp(-51_206_400.0, 51_206_400.0));
        let mut p = PProps {
            align: xml::attr(n, "algn").map(str::to_string),
            mar_l: emu("marL"),
            mar_r: emu("marR"),
            indent: emu("indent"),
            def_tab: emu("defTabSz").filter(|v| *v > 0.0),
            rtl: xml::boola(n, "rtl"),
            font_align: xml::attr(n, "fontAlgn").map(str::to_string),
            ..Default::default()
        };
        for c in xml::kids(n) {
            match xml::name(c) {
                "lnSpc" => p.line_spacing = spacing(Some(c)),
                "spcBef" => p.space_before = spacing(Some(c)),
                "spcAft" => p.space_after = spacing(Some(c)),
                "buNone" => p.bullet = Some(Bullet::None),
                "buChar" => p.bullet = Some(Bullet::Char(xml::attr(c, "char").unwrap_or("•").to_string())),
                "buAutoNum" => p.bullet = Some(Bullet::AutoNum { scheme: xml::attr(c, "type").unwrap_or("arabicPeriod").to_string(), start: xml::i64a(c, "startAt").unwrap_or(1).clamp(-1_000_000, 1_000_000) }),
                "buBlip" => p.bullet = Some(Bullet::Blip(c)),
                "buClrTx" => p.bu_color = Some(BuColor::Text),
                "buClr" => p.bu_color = Some(BuColor::Color(c)),
                "buSzTx" => p.bu_size = Some(BuSize::Text),
                "buSzPct" => p.bu_size = xml::pcta(c, "val").map(|v| BuSize::Pct(v.clamp(0.25, 4.0))),
                "buSzPts" => p.bu_size = xml::f64a(c, "val").map(|v| BuSize::Pts(v / 100.0)),
                "buFontTx" => p.bu_font = Some(BuFont::Text),
                "buFont" => p.bu_font = xml::attr(c, "typeface").map(|t| BuFont::Face(t.to_string())),
                "tabLst" => p.tabs = Some(xml::children(c, "tab").filter_map(|t| Some((xml::f64a(t, "pos")?, xml::attr(t, "algn").unwrap_or("l").to_string()))).collect()),
                "defRPr" => p.def_run = RProps::parse(c),
                _ => {}
            }
        }
        p
    }
}

/// Level `lvl` (0-based) of a list style (`a:lstStyle`, `p:titleStyle`, …), with `defPPr` under it.
pub fn level(list: Option<N<'_>>, lvl: usize) -> Option<PProps<'_>> {
    let list = list?;
    let mut out: Option<PProps> = None;
    if let Some(d) = xml::child(list, "defPPr") {
        out = Some(PProps::parse(d));
    }
    let name = format!("lvl{}pPr", lvl.min(8) + 1);
    if let Some(l) = xml::kids(list).into_iter().find(|c| xml::name(*c) == name) {
        let p = PProps::parse(l);
        match out.as_mut() {
            Some(o) => o.merge(&p),
            None => out = Some(p),
        }
    }
    out
}

/// Body properties (insets, anchor, wrap, autofit…), mergeable along the placeholder chain.
#[derive(Debug, Clone, Default)]
pub struct BodyProps {
    pub l_ins: Option<f64>,
    pub t_ins: Option<f64>,
    pub r_ins: Option<f64>,
    pub b_ins: Option<f64>,
    pub anchor: Option<String>,
    pub anchor_ctr: Option<bool>,
    pub wrap: Option<String>,
    pub vert: Option<String>,
    pub rot: Option<f64>,
    pub upright: Option<bool>,
    pub autofit: Option<Autofit>,
    pub num_col: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Autofit {
    None,
    /// fontScale, line spacing reduction; None = not computed by PowerPoint yet.
    Normal(Option<f64>, f64),
    Shape,
}

impl BodyProps {
    pub fn parse(n: N) -> BodyProps {
        let emu = |k| xml::f64a(n, k).map(|v| v.clamp(-51_206_400.0, 51_206_400.0));
        let mut b = BodyProps {
            l_ins: emu("lIns"),
            t_ins: emu("tIns"),
            r_ins: emu("rIns"),
            b_ins: emu("bIns"),
            anchor: xml::attr(n, "anchor").map(str::to_string),
            anchor_ctr: xml::boola(n, "anchorCtr"),
            wrap: xml::attr(n, "wrap").map(str::to_string),
            vert: xml::attr(n, "vert").map(str::to_string),
            rot: xml::f64a(n, "rot").map(|v| v / 60000.0),
            upright: xml::boola(n, "upright"),
            num_col: xml::i64a(n, "numCol").map(|v| v.clamp(1, 16) as u32),
            autofit: None,
        };
        for c in xml::kids(n) {
            match xml::name(c) {
                "noAutofit" => b.autofit = Some(Autofit::None),
                "spAutoFit" => b.autofit = Some(Autofit::Shape),
                "normAutofit" => b.autofit = Some(Autofit::Normal(xml::pcta(c, "fontScale").map(|v| v.clamp(0.01, 1.0)), xml::pcta(c, "lnSpcReduction").unwrap_or(0.0).clamp(0.0, 0.9))),
                _ => {}
            }
        }
        b
    }

    pub fn merge(&mut self, o: &BodyProps) {
        over!(self, o, l_ins, t_ins, r_ins, b_ins, anchor, anchor_ctr, wrap, vert, rot, upright, autofit, num_col);
    }
}

/// PowerPoint list numbering ("1.", "iv)", "(b)", …).
pub fn autonum(scheme: &str, n: i64) -> String {
    let n = n.max(0);
    let roman = |mut v: i64, upper: bool| {
        if v <= 0 || v > 3999 {
            return v.to_string();
        }
        let table = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
        let mut s = String::new();
        for (k, r) in table {
            while v >= k {
                s.push_str(r);
                v -= k;
            }
        }
        if upper { s.to_uppercase() } else { s }
    };
    let alpha = |v: i64, upper: bool| {
        if v <= 0 {
            return v.to_string();
        }
        // a..z, then aa..zz, aaa.. (PowerPoint repeats the letter).
        let letter = (b'a' + ((v - 1) % 26) as u8) as char;
        let count = ((v - 1) / 26 + 1).min(100) as usize;
        let s: String = std::iter::repeat_n(letter, count).collect();
        if upper { s.to_uppercase() } else { s }
    };
    let (core, wrap) = if let Some(rest) = scheme.strip_prefix("arabic") {
        (n.to_string(), rest)
    } else if let Some(rest) = scheme.strip_prefix("romanUc") {
        (roman(n, true), rest)
    } else if let Some(rest) = scheme.strip_prefix("romanLc") {
        (roman(n, false), rest)
    } else if let Some(rest) = scheme.strip_prefix("alphaUc") {
        (alpha(n, true), rest)
    } else if let Some(rest) = scheme.strip_prefix("alphaLc") {
        (alpha(n, false), rest)
    } else if scheme.starts_with("circleNum") && (1..=20).contains(&n) {
        return char::from_u32(0x2460 + n as u32 - 1).map(String::from).unwrap_or_default();
    } else {
        (n.to_string(), "Period")
    };
    match wrap {
        "Period" => format!("{core}."),
        "ParenR" => format!("{core})"),
        "ParenBoth" => format!("({core})"),
        "Minus" => format!("- {core} -"),
        "Plain" | "Db" => core,
        _ if wrap.ends_with("Period") => format!("{core}."),
        _ => format!("{core}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbering_schemes() {
        assert_eq!(autonum("arabicPeriod", 3), "3.");
        assert_eq!(autonum("arabicParenR", 2), "2)");
        assert_eq!(autonum("romanUcPeriod", 4), "IV.");
        assert_eq!(autonum("romanLcParenBoth", 9), "(ix)");
        assert_eq!(autonum("alphaLcParenR", 2), "b)");
        assert_eq!(autonum("alphaUcPeriod", 27), "AA.");
        assert_eq!(autonum("circleNumDbPlain", 1), "①");
        assert_eq!(autonum("weirdScheme", 5), "5.");
    }

    #[test]
    fn levels_merge_def_ppr_and_level() {
        let x = r#"<lstStyle><defPPr algn="ctr"><defRPr sz="1000"/></defPPr><lvl2pPr marL="457200"><defRPr sz="2000" b="1"/></lvl2pPr></lstStyle>"#;
        let d = roxmltree::Document::parse(x).unwrap();
        let p = level(Some(d.root_element()), 1).unwrap();
        assert_eq!(p.align.as_deref(), Some("ctr"));
        assert_eq!(p.mar_l, Some(457200.0));
        assert_eq!(p.def_run.size, Some(20.0));
        assert_eq!(p.def_run.bold, Some(true));
        let p0 = level(Some(d.root_element()), 0).unwrap();
        assert_eq!(p0.def_run.size, Some(10.0));
    }

    #[test]
    fn body_props() {
        let x = r#"<bodyPr lIns="0" anchor="ctr" wrap="none"><normAutofit fontScale="62500" lnSpcReduction="20000"/></bodyPr>"#;
        let d = roxmltree::Document::parse(x).unwrap();
        let b = BodyProps::parse(d.root_element());
        assert_eq!(b.l_ins, Some(0.0));
        assert_eq!(b.autofit, Some(Autofit::Normal(Some(0.625), 0.2)));
    }
}
