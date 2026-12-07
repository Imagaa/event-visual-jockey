//! Paragraph layout the way PowerPoint does it: font-metric line heights (usWin ascent +
//! descent) scaled by percentage spacing with the extra space above the line, space before
//! ignored on the first paragraph, hanging bullets at marL+indent, greedy UAX #14 line
//! breaking with character breaks for over-long words, trailing spaces hanging past the margin.
//! All lengths are EMU in the text area's coordinates (origin at the inset corner).
use super::fonts::{Chosen, FontStore};
use super::props::Spacing;
use crate::color::Rgba;
use std::rc::Rc;

pub const EMU_PER_PT: f64 = 12_700.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
    Distributed,
}

impl Align {
    pub fn parse(s: Option<&str>) -> Align {
        match s {
            Some("ctr") => Align::Center,
            Some("r") => Align::Right,
            Some("just") | Some("justLow") | Some("thaiDist") => Align::Justify,
            Some("dist") => Align::Distributed,
            _ => Align::Left,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caps {
    None,
    All,
    Small,
}

#[derive(Debug, Clone)]
pub struct RunStyle {
    /// Points, already autofit-scaled.
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub double_underline: bool,
    pub strike: bool,
    pub caps: Caps,
    /// Points added after every character.
    pub spacing: f64,
    /// Superscript (+) / subscript (−), fraction of the size.
    pub baseline: f64,
    pub kern: bool,
    pub latin: String,
    pub ea: String,
    pub cs: String,
    /// Caller's paint table index (fill), outline index.
    pub paint: usize,
    pub outline: Option<usize>,
    pub highlight: Option<Rgba>,
}

impl Default for RunStyle {
    fn default() -> Self {
        RunStyle { size: 18.0, bold: false, italic: false, underline: false, double_underline: false, strike: false, caps: Caps::None, spacing: 0.0, baseline: 0.0, kern: false, latin: "Calibri".into(), ea: String::new(), cs: String::new(), paint: 0, outline: None, highlight: None }
    }
}

#[derive(Debug, Clone)]
pub struct InRun {
    /// `\n` = line break (`a:br`), `\t` = tab.
    pub text: String,
    pub style: RunStyle,
}

#[derive(Debug, Clone)]
pub struct InBullet {
    pub text: String,
    pub style: RunStyle,
}

#[derive(Debug, Clone)]
pub struct InPara {
    pub runs: Vec<InRun>,
    pub end_style: RunStyle,
    pub align: Align,
    pub mar_l: f64,
    pub mar_r: f64,
    pub indent: f64,
    pub line_spacing: Spacing,
    pub space_before: Spacing,
    pub space_after: Spacing,
    pub bullet: Option<InBullet>,
    pub def_tab: f64,
    pub tabs: Vec<f64>,
}

#[derive(Debug, Clone, Copy)]
pub struct Frame {
    /// Text area (after insets).
    pub width: f64,
    pub height: f64,
    pub wrap: bool,
    /// 0 = top, 1 = middle, 2 = bottom.
    pub anchor: u8,
    /// Line spacing reduction (normAutofit), subtracted from percentage spacing.
    pub ln_reduction: f64,
}

#[derive(Clone)]
pub struct Glyph {
    pub face: Rc<super::fonts::FaceData>,
    pub gid: u16,
    pub x: f64,
    /// Baseline.
    pub y: f64,
    /// Em size, EMU.
    pub size: f64,
    pub fake_bold: bool,
    pub fake_italic: bool,
    pub paint: usize,
    pub outline: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
pub struct Deco {
    pub x0: f64,
    pub x1: f64,
    pub y: f64,
    pub thickness: f64,
    pub paint: usize,
}

#[derive(Clone, Default)]
pub struct LineOut {
    pub top: f64,
    pub height: f64,
    pub baseline: f64,
    /// Ink extent (for paragraph bounds).
    pub x0: f64,
    pub x1: f64,
    pub glyphs: Vec<Glyph>,
    pub decos: Vec<Deco>,
    pub highlights: Vec<(f64, f64, f64, f64, Rgba)>,
}

#[derive(Clone, Default)]
pub struct ParaOut {
    pub lines: Vec<LineOut>,
    pub top: f64,
    pub bottom: f64,
}

impl ParaOut {
    /// (x0, y0, x1, y1) of the paragraph's lines.
    pub fn bounds(&self) -> (f64, f64, f64, f64) {
        let x0 = self.lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
        let x1 = self.lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
        let (x0, x1) = if x0.is_finite() && x1 > x0 { (x0, x1) } else { (0.0, 0.0) };
        (x0, self.top, x1, self.bottom)
    }
}

#[derive(Clone, Default)]
pub struct Laid {
    pub paras: Vec<ParaOut>,
    /// Height of all text.
    pub height: f64,
}

// --------------------------------------------------------------------------- shaping

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Latin,
    Ea,
    Cs,
}

fn slot_of(c: char) -> Slot {
    let u = c as u32;
    match u {
        0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x2FF0..=0x303F | 0x3040..=0x30FF | 0x3100..=0x31FF | 0x3200..=0x4DBF | 0x4E00..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF => Slot::Ea,
        0x0590..=0x08FF | 0x0900..=0x0DFF | 0x0E00..=0x0EFF | 0x0F00..=0x0FFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF => Slot::Cs,
        _ => Slot::Latin,
    }
}

fn is_rtl(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Common Wingdings / Symbol bullet characters as Unicode, for when the symbol font is missing.
fn symbol_to_unicode(font: &str, c: char) -> Option<char> {
    let f = font.to_ascii_lowercase();
    if f.starts_with("wingdings") {
        return Some(match c {
            'l' => '●',
            'n' => '■',
            'q' => '❑',
            'u' => '◆',
            'v' => '❖',
            'Ø' => '➢',
            'ü' => '✔',
            '§' => '▪',
            '¨' => '◻',
            'Ÿ' => '•',
            'à' => '→',
            'è' => '➔',
            'o' => '□',
            'p' => '□',
            's' => '◆',
            't' => '◆',
            'w' => '⬥',
            'ª' => '✦',
            _ => return None,
        });
    }
    if f == "symbol" {
        return Some(match c {
            '·' => '•',
            '¨' => '♦',
            'Þ' => '⇒',
            '®' => '→',
            _ => return None,
        });
    }
    None
}

/// One laid-out cluster (one or more chars → glyphs).
#[derive(Clone)]
struct Cluster {
    /// Char index range in the paragraph text.
    start: usize,
    end: usize,
    advance: f64,
    glyphs: Vec<(Glyph, f64)>, // glyph with x relative to cluster start
    ascent: f64,
    descent: f64,
    run: usize,
    is_space: bool,
    is_tab: bool,
    is_break: bool,
    rtl: bool,
    /// Underline / strike metrics (EMU): (pos, thickness) pairs.
    ul: (f64, f64),
    st: (f64, f64),
    rise: f64,
}

struct CharInfo {
    c: char,
    run: usize,
    chosen: Option<Chosen>,
    size_k: f64,
}

fn char_face(fonts: &FontStore, st: &RunStyle, c: char) -> (char, Option<Chosen>) {
    let slot = slot_of(c);
    let name = match slot {
        Slot::Ea if !st.ea.is_empty() => &st.ea,
        Slot::Cs if !st.cs.is_empty() => &st.cs,
        _ => &st.latin,
    };
    let chosen = fonts.resolve(name, st.bold, st.italic);
    if let Some(ch) = chosen.as_ref() {
        if c.is_whitespace() || c.is_control() {
            return (c, chosen);
        }
        if let Some(face) = ch.face.face() {
            if face.glyph_index(c).is_some_and(|g| g.0 != 0) {
                return (c, chosen);
            }
            // Symbol fonts (Wingdings…): their own cmap, laid out without shaping.
            if ch.face.symbol && super::fonts::symbol_glyph(&face, c).is_some() {
                return (c, chosen);
            }
        }
        // A symbol font that is not installed: map well-known bullets to Unicode.
        if !ch.face.family.eq_ignore_ascii_case(name) {
            if let Some(u) = symbol_to_unicode(name, c) {
                if ch.face.has_char(u) {
                    return (u, chosen);
                }
                return (u, fonts.fallback(u, &[&st.ea, &st.cs, &st.latin], st.bold, st.italic).or(chosen));
            }
        }
    }
    let fb = fonts.fallback(c, &[&st.ea, &st.cs, &st.latin], st.bold, st.italic);
    (c, fb.or(chosen))
}

fn shape_paragraph(fonts: &FontStore, runs: &[InRun]) -> Vec<Cluster> {
    // Characters with their run, face and size factor (small caps).
    let mut chars: Vec<CharInfo> = Vec::new();
    for (ri, r) in runs.iter().enumerate() {
        for c in r.text.chars() {
            if chars.len() > 200_000 {
                break;
            }
            let (mut c2, mut k) = (c, 1.0);
            match r.style.caps {
                Caps::All => c2 = c.to_uppercase().next().unwrap_or(c),
                Caps::Small if c.is_lowercase() => {
                    c2 = c.to_uppercase().next().unwrap_or(c);
                    k = 0.8;
                }
                _ => {}
            }
            if c2 == '\n' || c2 == '\t' {
                chars.push(CharInfo { c: c2, run: ri, chosen: fonts.resolve(&r.style.latin, r.style.bold, r.style.italic), size_k: k });
                continue;
            }
            let (c3, chosen) = char_face(fonts, &r.style, c2);
            chars.push(CharInfo { c: c3, run: ri, chosen, size_k: k });
        }
    }
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        // Segment: same run, face, size factor, direction; breaks and tabs alone.
        let first = &chars[i];
        let special = first.c == '\n' || first.c == '\t';
        let mut j = i + 1;
        if !special {
            while j < chars.len() {
                let c = &chars[j];
                let same_face = match (&c.chosen, &first.chosen) {
                    (Some(a), Some(b)) => a.face.id == b.face.id && a.fake_bold == b.fake_bold && a.fake_italic == b.fake_italic,
                    (None, None) => true,
                    _ => false,
                };
                if c.c == '\n' || c.c == '\t' || c.run != first.run || !same_face || c.size_k != first.size_k || is_rtl(c.c) != is_rtl(first.c) || j - i > 4000 {
                    break;
                }
                j += 1;
            }
        }
        let st = &runs[first.run].style;
        let sup = if st.baseline != 0.0 { 2.0 / 3.0 } else { 1.0 };
        let size = (st.size * first.size_k * sup).max(1e-6) * EMU_PER_PT;
        let rise = st.baseline * st.size * EMU_PER_PT;
        let spacing = st.spacing * EMU_PER_PT;
        let Some(ch) = first.chosen.clone() else {
            // No font at all: invisible placeholders with a nominal advance.
            for (k, c) in chars[i..j].iter().enumerate() {
                out.push(Cluster { start: i + k, end: i + k + 1, advance: if c.c == '\n' { 0.0 } else { size * 0.5 }, glyphs: Vec::new(), ascent: size * 0.9, descent: size * 0.25, run: c.run, is_space: c.c.is_whitespace(), is_tab: c.c == '\t', is_break: c.c == '\n', rtl: false, ul: (size * 0.1, size * 0.05), st: (size * 0.3, size * 0.05), rise });
            }
            i = j;
            continue;
        };
        let f = &ch.face;
        let k = size / f.upem;
        let (asc, desc) = (f.ascent * k, f.descent * k);
        let ul = (-f.underline.0 * k, f.underline.1 * k);
        let stk = (-f.strike.0 * k, f.strike.1 * k);
        if special {
            let c = first.c;
            out.push(Cluster { start: i, end: i + 1, advance: 0.0, glyphs: Vec::new(), ascent: asc, descent: desc, run: first.run, is_space: true, is_tab: c == '\t', is_break: c == '\n', rtl: false, ul, st: stk, rise });
            i = j;
            continue;
        }
        if f.symbol {
            // Symbol fonts: one glyph per character from the symbol cmap, no shaping.
            if let Some(face) = f.face() {
                for (k, c) in chars[i..j].iter().enumerate() {
                    let gid = super::fonts::symbol_glyph(&face, c.c).or_else(|| face.glyph_index(c.c)).map_or(0, |g| g.0);
                    let adv = face.glyph_hor_advance(rustybuzz::ttf_parser::GlyphId(gid)).unwrap_or(0) as f64 * (size / f.upem) + spacing;
                    let g = Glyph { face: f.clone(), gid, x: 0.0, y: 0.0, size, fake_bold: ch.fake_bold, fake_italic: ch.fake_italic, paint: st.paint, outline: st.outline };
                    out.push(Cluster { start: i + k, end: i + k + 1, advance: adv, glyphs: vec![(g, 0.0)], ascent: asc, descent: desc, run: first.run, is_space: c.c == ' ', is_tab: false, is_break: false, rtl: false, ul, st: stk, rise });
                }
            }
            i = j;
            continue;
        }
        let text: String = chars[i..j].iter().map(|c| c.c).collect();
        // char index for each byte offset of `text`.
        let mut byte_to_char = Vec::with_capacity(text.len() + 1);
        for (ci, c) in text.chars().enumerate() {
            for _ in 0..c.len_utf8() {
                byte_to_char.push(ci);
            }
        }
        byte_to_char.push(j - i);
        let mut clusters: Vec<Cluster> = Vec::new();
        if let Some(face) = f.face() {
            let mut buf = rustybuzz::UnicodeBuffer::new();
            buf.push_str(&text);
            buf.guess_segment_properties();
            let rtl = buf.direction() == rustybuzz::Direction::RightToLeft;
            let tag = |s: &[u8; 4]| rustybuzz::ttf_parser::Tag::from_bytes(s);
            let mut feats = vec![rustybuzz::Feature::new(tag(b"kern"), st.kern as u32, ..)];
            if slot_of(first.c) == Slot::Latin {
                feats.push(rustybuzz::Feature::new(tag(b"liga"), 0, ..));
                feats.push(rustybuzz::Feature::new(tag(b"clig"), 0, ..));
            }
            let gb = rustybuzz::shape(&face, &feats, buf);
            let infos = gb.glyph_infos();
            let poss = gb.glyph_positions();
            // Group glyphs by cluster, in visual order (RTL clusters are reordered when placed).
            let order: Vec<usize> = (0..infos.len()).collect();
            let mut cur: Option<(usize, Cluster)> = None;
            let mut pen = 0.0;
            let emit = |c: Option<(usize, Cluster)>, clusters: &mut Vec<Cluster>| {
                if let Some((_, c)) = c {
                    clusters.push(c);
                }
            };
            for gi in order {
                let info = &infos[gi];
                let pos = &poss[gi];
                let ci = byte_to_char.get(info.cluster as usize).copied().unwrap_or(0);
                let adv = pos.x_advance as f64 * k;
                let g = Glyph { face: f.clone(), gid: info.glyph_id as u16, x: 0.0, y: 0.0, size, fake_bold: ch.fake_bold, fake_italic: ch.fake_italic, paint: st.paint, outline: st.outline };
                match cur.as_mut() {
                    Some((start, c)) if *start == ci => {
                        c.glyphs.push((g, pen + pos.x_offset as f64 * k));
                        pen += adv;
                        c.advance = pen;
                    }
                    _ => {
                        emit(cur.take(), &mut clusters);
                        pen = 0.0;
                        let mut c = Cluster { start: i + ci, end: i + ci + 1, advance: 0.0, glyphs: Vec::new(), ascent: asc, descent: desc, run: first.run, is_space: false, is_tab: false, is_break: false, rtl, ul, st: stk, rise };
                        c.glyphs.push((g, pos.x_offset as f64 * k));
                        pen += adv;
                        c.advance = pen;
                        cur = Some((ci, c));
                    }
                }
                let _ = pos.y_offset;
            }
            emit(cur.take(), &mut clusters);
            clusters.sort_by_key(|c| c.start);
            // Cluster char ranges.
            for idx in 0..clusters.len() {
                clusters[idx].end = clusters.get(idx + 1).map_or(j, |n| n.start).max(clusters[idx].start + 1);
            }
        }
        for mut c in clusters {
            c.is_space = chars[c.start..c.end].iter().all(|x| x.c.is_whitespace());
            if c.is_space && chars[c.start].c == '\u{a0}' {
                c.is_space = false;
            }
            c.advance += spacing * (c.end - c.start) as f64;
            out.push(c);
        }
        i = j;
    }
    out
}

/// Bullet glyphs (shaped as one cluster run).
fn shape_bullet(fonts: &FontStore, b: &InBullet) -> Vec<Cluster> {
    shape_paragraph(fonts, &[InRun { text: b.text.clone(), style: b.style.clone() }])
}

// --------------------------------------------------------------------------- lines

fn single_height(asc: f64, desc: f64) -> f64 {
    asc + desc
}

fn break_allowed(text_chars: &[usize], opps: &[(usize, bool)]) -> Vec<u8> {
    // Per char index: 0 = none, 1 = allowed before, 2 = mandatory before.
    let mut v = vec![0u8; text_chars.len() + 1];
    for &(byte, mandatory) in opps {
        if let Ok(ci) = text_chars.binary_search(&byte) {
            v[ci] = if mandatory { 2 } else { 1 };
        } else if byte >= *text_chars.last().unwrap_or(&0) {
            let n = v.len() - 1;
            v[n] = if mandatory { 2 } else { 1 };
        }
    }
    v
}

pub fn layout(fonts: &FontStore, frame: &Frame, paras: &[InPara]) -> Laid {
    let mut out = Laid::default();
    let mut y = 0.0;
    let n = paras.len();
    for (pi, p) in paras.iter().enumerate() {
        let mut po = ParaOut { top: y, ..Default::default() };
        let clusters = shape_paragraph(fonts, &p.runs);
        let empty = clusters.iter().all(|c| c.is_break);
        // The end-of-paragraph metrics (empty paragraphs, trailing breaks).
        let end_metrics = {
            let st = &p.end_style;
            let size = st.size.max(1e-6) * EMU_PER_PT;
            match fonts.resolve(&st.latin, st.bold, st.italic) {
                Some(c) => (c.face.ascent / c.face.upem * size, c.face.descent / c.face.upem * size),
                None => (size * 0.9, size * 0.25),
            }
        };
        let first_metrics = clusters.iter().find(|c| !c.is_break).map(|c| (c.ascent, c.descent)).unwrap_or(end_metrics);
        // Space before: not on the first paragraph.
        if pi > 0 {
            y += match p.space_before {
                Spacing::Pts(v) => v * EMU_PER_PT,
                Spacing::Pct(v) => v * single_height(first_metrics.0, first_metrics.1),
            };
        }
        po.top = y;
        let line_factor = |sp: Spacing| match sp {
            Spacing::Pct(v) => Some((v - frame.ln_reduction).max(0.05)),
            Spacing::Pts(_) => None,
        };
        // Bullet (not on empty paragraphs).
        let bullet = if empty { None } else { p.bullet.as_ref().map(|b| (shape_bullet(fonts, b), b)) };
        let bullet_x = p.mar_l + p.indent;
        let bullet_w: f64 = bullet.as_ref().map_or(0.0, |(c, _)| c.iter().map(|c| c.advance).sum());
        let first_x = match &bullet {
            Some(_) => {
                let end = bullet_x + bullet_w;
                if p.mar_l >= end - 1.0 {
                    p.mar_l
                } else {
                    let tab = p.def_tab.max(EMU_PER_PT);
                    ((end / tab).floor() + 1.0) * tab
                }
            }
            None => p.mar_l + p.indent,
        };
        let right = if frame.wrap { frame.width - p.mar_r } else { f64::INFINITY };
        // Break opportunities by char index.
        let text: String = p.runs.iter().map(|r| r.text.as_str()).collect::<String>();
        let char_bytes: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
        let opps: Vec<(usize, bool)> = unicode_linebreak::linebreaks(&text).map(|(b, o)| (b, o == unicode_linebreak::BreakOpportunity::Mandatory)).collect();
        let brk = break_allowed(&char_bytes, &opps);
        let allowed_before = |ci: usize| brk.get(ci).copied().unwrap_or(0) >= 1;
        let mut i = 0;
        let mut first_line = true;
        let mut lines: Vec<(usize, usize, f64, bool)> = Vec::new(); // (from, to, start_x, ended_by_break)
        if clusters.is_empty() {
            lines.push((0, 0, first_x, true));
        }
        while i < clusters.len() {
            let start_x = if first_line { first_x } else { p.mar_l };
            let mut x = start_x;
            let mut last_break: Option<usize> = None;
            let mut j = i;
            let mut ended = false;
            let (to, next) = loop {
                if j >= clusters.len() {
                    break (clusters.len(), clusters.len());
                }
                let c = &clusters[j];
                if c.is_break {
                    ended = true;
                    break (j, j + 1);
                }
                let w = if c.is_tab {
                    let rel = x;
                    let stop = p.tabs.iter().copied().find(|t| *t > rel + 1.0).unwrap_or_else(|| {
                        let tab = p.def_tab.max(EMU_PER_PT);
                        ((rel / tab).floor() + 1.0) * tab
                    });
                    stop - x
                } else {
                    c.advance
                };
                if x + w > right && j > i && !c.is_space {
                    // Break at the last opportunity on this line, else inside the word.
                    let b = match last_break {
                        Some(b) if b > i => b,
                        _ => j,
                    };
                    break (b, b);
                }
                x += w;
                j += 1;
                if j < clusters.len() && allowed_before(clusters[j].start) {
                    last_break = Some(j);
                }
            };
            lines.push((i, to, start_x, ended));
            i = next.max(i + 1);
            first_line = false;
            // A trailing break opens one more (empty) line.
            if ended && i >= clusters.len() {
                lines.push((i, i, p.mar_l, true));
            }
        }
        let nlines = lines.len();
        for (li, &(from, to, start_x, ended)) in lines.iter().enumerate() {
            let segs = &clusters[from.min(clusters.len())..to.min(clusters.len())];
            let (mut asc, mut desc) = (0.0f64, 0.0f64);
            for c in segs.iter().filter(|c| !c.is_break) {
                asc = asc.max(c.ascent + c.rise.max(0.0));
                desc = desc.max(c.descent - c.rise.min(0.0));
            }
            if li == 0 {
                if let Some((bc, _)) = &bullet {
                    for c in bc {
                        asc = asc.max(c.ascent);
                        desc = desc.max(c.descent);
                    }
                }
            }
            if asc == 0.0 && desc == 0.0 {
                (asc, desc) = if segs.is_empty() && !clusters.is_empty() && from > 0 { (clusters[from - 1].ascent, clusters[from - 1].descent) } else { end_metrics };
            }
            let single = single_height(asc, desc);
            let h = match line_factor(p.line_spacing) {
                Some(f) => single * f,
                None => match p.line_spacing {
                    Spacing::Pts(v) => v * EMU_PER_PT,
                    _ => single,
                },
            };
            let baseline = y + h - desc;
            // Horizontal placement.
            let content_end = segs.iter().rposition(|c| !c.is_space && !c.is_break).map_or(0, |k| k + 1);
            let mut widths: Vec<f64> = Vec::with_capacity(segs.len());
            let mut x = start_x;
            for c in segs {
                let w = if c.is_tab {
                    let stop = p.tabs.iter().copied().find(|t| *t > x + 1.0).unwrap_or_else(|| {
                        let tab = p.def_tab.max(EMU_PER_PT);
                        ((x / tab).floor() + 1.0) * tab
                    });
                    stop - x
                } else {
                    c.advance
                };
                widths.push(w);
                x += w;
            }
            let content_w: f64 = widths[..content_end].iter().sum();
            let avail_right = if frame.wrap { frame.width - p.mar_r } else { frame.width - p.mar_r };
            let free = avail_right - start_x - content_w;
            let last_line = li + 1 == nlines || ended;
            let (mut offset, mut gap) = (0.0, 0.0);
            match p.align {
                Align::Left => {}
                Align::Center => offset = free / 2.0,
                Align::Right => offset = free,
                Align::Justify if !last_line && free > 0.0 => {
                    let spaces = segs[..content_end].iter().filter(|c| c.is_space && !c.is_tab).count();
                    if spaces > 0 {
                        gap = free / spaces as f64;
                    }
                }
                Align::Distributed if free > 0.0 && content_end > 1 => gap = free / (content_end - 1) as f64,
                _ => {}
            }
            let mut lo = LineOut { top: y, height: h, baseline, x0: f64::INFINITY, x1: f64::NEG_INFINITY, ..Default::default() };
            let mut x = start_x + offset;
            // Right-to-left runs are placed in reverse (visual) order.
            let mut display: Vec<usize> = Vec::with_capacity(segs.len());
            let mut k = 0;
            while k < segs.len() {
                if segs[k].rtl {
                    let mut e = k;
                    while e < segs.len() && (segs[e].rtl || (segs[e].is_space && !segs[e].is_tab && segs[e + 1..].iter().find(|c| !c.is_space).is_some_and(|c| c.rtl))) {
                        e += 1;
                    }
                    display.extend((k..e).rev());
                    k = e;
                } else {
                    display.push(k);
                    k += 1;
                }
            }
            for k in display {
                let c = &segs[k];
                let w = widths[k];
                if k < content_end {
                    lo.x0 = lo.x0.min(x);
                    lo.x1 = lo.x1.max(x + w);
                }
                let st = &p.runs.get(c.run).map(|r| r.style.clone()).unwrap_or_default();
                for (g, gx) in &c.glyphs {
                    let mut g = g.clone();
                    g.x = x + gx;
                    g.y = baseline - c.rise;
                    lo.glyphs.push(g);
                }
                if k < content_end || !c.is_space {
                    if st.underline {
                        lo.decos.push(Deco { x0: x, x1: x + w, y: baseline - c.rise + c.ul.0, thickness: c.ul.1, paint: st.paint });
                        if st.double_underline {
                            lo.decos.push(Deco { x0: x, x1: x + w, y: baseline - c.rise + c.ul.0 + c.ul.1 * 2.0, thickness: c.ul.1, paint: st.paint });
                        }
                    }
                    if st.strike {
                        lo.decos.push(Deco { x0: x, x1: x + w, y: baseline - c.rise + c.st.0, thickness: c.st.1, paint: st.paint });
                    }
                    if let Some(hl) = st.highlight {
                        lo.highlights.push((x, baseline - c.rise - c.ascent, x + w, baseline - c.rise + c.descent, hl));
                    }
                }
                x += w;
                if c.is_space && !c.is_tab && p.align == Align::Justify || p.align == Align::Distributed && k + 1 < content_end {
                    x += gap;
                }
            }
            if li == 0 {
                if let Some((bc, b)) = &bullet {
                    let mut bx = bullet_x;
                    for c in bc {
                        for (g, gx) in &c.glyphs {
                            let mut g = g.clone();
                            g.x = bx + gx;
                            g.y = baseline;
                            g.paint = b.style.paint;
                            lo.glyphs.push(g);
                        }
                        bx += c.advance;
                    }
                    lo.x0 = lo.x0.min(bullet_x);
                    lo.x1 = lo.x1.max(bx);
                }
            }
            if !lo.x0.is_finite() {
                lo.x0 = start_x + offset;
                lo.x1 = lo.x0;
            }
            merge_decos(&mut lo.decos);
            y += h;
            po.lines.push(lo);
        }
        po.bottom = y;
        if pi + 1 < n {
            y += match p.space_after {
                Spacing::Pts(v) => v * EMU_PER_PT,
                Spacing::Pct(v) => v * single_height(first_metrics.0, first_metrics.1),
            };
        }
        out.paras.push(po);
    }
    out.height = y;
    // Vertical anchor.
    let dy = match frame.anchor {
        1 => (frame.height - out.height) / 2.0,
        2 => frame.height - out.height,
        _ => 0.0,
    };
    if dy != 0.0 {
        for p in &mut out.paras {
            p.top += dy;
            p.bottom += dy;
            for l in &mut p.lines {
                l.top += dy;
                l.baseline += dy;
                for g in &mut l.glyphs {
                    g.y += dy;
                }
                for d in &mut l.decos {
                    d.y += dy;
                }
                for h in &mut l.highlights {
                    h.1 += dy;
                    h.3 += dy;
                }
            }
        }
    }
    out
}

/// Joins adjacent underline pieces of the same paint into one stroke.
fn merge_decos(d: &mut Vec<Deco>) {
    let mut out: Vec<Deco> = Vec::with_capacity(d.len());
    for x in d.drain(..) {
        if let Some(last) = out.last_mut() {
            if last.paint == x.paint && (last.y - x.y).abs() < 1.0 && (last.x1 - x.x0).abs() < 1.0 && (last.thickness - x.thickness).abs() < 1.0 {
                last.x1 = x.x1;
                continue;
            }
        }
        out.push(x);
    }
    *d = out;
}

/// Total text height for given paragraphs (used by autofit search).
pub fn measure(fonts: &FontStore, frame: &Frame, paras: &[InPara]) -> f64 {
    layout(fonts, frame, paras).height
}
