//! Tables: grid, merged cells, rows growing to fit their text, cell fills / borders, and table
//! styles (tableStyles.xml, or PowerPoint's built-in styles referenced only by id).
use super::paint::{self, Fill, Line};
use super::{Ctx, Opts};
use crate::color;
use crate::text::props::{BodyProps, RProps};
use crate::xml::{self, N};
use resvg::tiny_skia::{self as sk, Pixmap, Transform};

const MEDIUM2: &[(&str, &str)] = &[
    ("{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}", "accent1"),
    ("{F5AB1C69-6EDB-4FF4-983F-18BD219EF322}", "accent2"),
    ("{00A15C55-8517-42AA-B614-E9B94910E393}", "accent3"),
    ("{7DF18680-E054-41AD-8BC1-D1AEF772440D}", "accent4"),
    ("{93296810-A885-4BE3-A3E7-6D5BEEA58F35}", "accent5"),
    ("{21E4AEA4-8DFA-4A89-87EB-49C32662AFE8}", "accent6"),
    ("{073A0DAA-6AF3-43AB-8588-CEC1D06C72B9}", "dk1"),
];

fn medium2(accent: &str) -> String {
    let ln = |w: u32, c: &str| format!(r#"<a:ln w="{w}" cmpd="sng"><a:solidFill><a:schemeClr val="{c}"/></a:solidFill></a:ln>"#);
    let fill = |extra: &str| format!(r#"<a:fill><a:solidFill><a:schemeClr val="{accent}">{extra}</a:schemeClr></a:solidFill></a:fill>"#);
    let bold_lt1 = r#"<a:tcTxStyle b="on"><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="lt1"/></a:tcTxStyle>"#;
    let b = ln(12700, "lt1");
    format!(
        r#"<a:tblStyle xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<a:wholeTbl><a:tcTxStyle><a:fontRef idx="minor"><a:prstClr val="black"/></a:fontRef><a:schemeClr val="dk1"/></a:tcTxStyle>
<a:tcStyle><a:tcBdr><a:left>{b}</a:left><a:right>{b}</a:right><a:top>{b}</a:top><a:bottom>{b}</a:bottom><a:insideH>{b}</a:insideH><a:insideV>{b}</a:insideV></a:tcBdr>{f20}</a:tcStyle></a:wholeTbl>
<a:band1H><a:tcStyle><a:tcBdr/>{f40}</a:tcStyle></a:band1H><a:band2H><a:tcStyle><a:tcBdr/></a:tcStyle></a:band2H>
<a:band1V><a:tcStyle><a:tcBdr/>{f40}</a:tcStyle></a:band1V><a:band2V><a:tcStyle><a:tcBdr/></a:tcStyle></a:band2V>
<a:lastCol>{bold_lt1}<a:tcStyle><a:tcBdr/>{f}</a:tcStyle></a:lastCol>
<a:firstCol>{bold_lt1}<a:tcStyle><a:tcBdr/>{f}</a:tcStyle></a:firstCol>
<a:lastRow>{bold_lt1}<a:tcStyle><a:tcBdr><a:top>{b3}</a:top></a:tcBdr>{f}</a:tcStyle></a:lastRow>
<a:firstRow>{bold_lt1}<a:tcStyle><a:tcBdr><a:bottom>{b3}</a:bottom></a:tcBdr>{f}</a:tcStyle></a:firstRow>
</a:tblStyle>"#,
        f20 = fill(r#"<a:tint val="20000"/>"#),
        f40 = fill(r#"<a:tint val="40000"/>"#),
        f = fill(""),
        b3 = ln(38100, "lt1"),
    )
}

fn plain(grid: bool) -> String {
    let b = r#"<a:ln w="12700" cmpd="sng"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:ln>"#;
    let bdr = if grid { format!("<a:tcBdr><a:left>{b}</a:left><a:right>{b}</a:right><a:top>{b}</a:top><a:bottom>{b}</a:bottom><a:insideH>{b}</a:insideH><a:insideV>{b}</a:insideV></a:tcBdr>") } else { "<a:tcBdr/>".into() };
    format!(r#"<a:tblStyle xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:wholeTbl><a:tcTxStyle><a:fontRef idx="minor"/><a:schemeClr val="tx1"/></a:tcTxStyle><a:tcStyle>{bdr}<a:fill><a:noFill/></a:fill></a:tcStyle></a:wholeTbl></a:tblStyle>"#)
}

/// Built-in styles, parsed once (they live for the whole program).
fn builtin_style(id: &str) -> Option<N<'static>> {
    use std::sync::OnceLock;
    static DOCS: OnceLock<Vec<(String, roxmltree::Document<'static>)>> = OnceLock::new();
    let docs = DOCS.get_or_init(|| {
        let mut ids: Vec<String> = MEDIUM2.iter().map(|(k, _)| k.to_string()).collect();
        ids.push("{5940675A-B579-460E-94D1-54222C63F5DA}".into());
        ids.push("{2D5ABB26-0587-4C30-8999-92F81FD0307C}".into());
        ids.push(String::new());
        ids.into_iter()
            .filter_map(|id| {
                let text: &'static str = Box::leak(builtin(&id).into_boxed_str());
                roxmltree::Document::parse(text).ok().map(|d| (id.to_ascii_uppercase(), d))
            })
            .collect()
    });
    let key = id.to_ascii_uppercase();
    docs.iter().find(|(k, _)| *k == key).or_else(|| docs.iter().find(|(k, _)| k.is_empty())).map(|(_, d)| d.root_element())
}

/// XML of a built-in style by id (PowerPoint writes only the id when the file has no copy).
fn builtin(id: &str) -> String {
    if let Some((_, a)) = MEDIUM2.iter().find(|(k, _)| k.eq_ignore_ascii_case(id)) {
        return medium2(a);
    }
    match id.to_ascii_uppercase().as_str() {
        "{5940675A-B579-460E-94D1-54222C63F5DA}" => plain(true),
        "{2D5ABB26-0587-4C30-8999-92F81FD0307C}" => plain(false),
        _ => medium2("accent1"),
    }
}

#[derive(Clone, Copy)]
struct Flags {
    first_row: bool,
    first_col: bool,
    last_row: bool,
    last_col: bool,
    band_row: bool,
    band_col: bool,
}

struct Cell<'a> {
    tc: N<'a>,
    r: usize,
    c: usize,
    rs: usize,
    cs: usize,
}

/// Style parts that apply to cell (r, c), lowest priority first.
fn parts(f: Flags, r: usize, c: usize, nr: usize, nc: usize) -> Vec<&'static str> {
    let mut v = vec!["wholeTbl"];
    if f.band_col {
        let k = c.saturating_sub(f.first_col as usize);
        if !(f.first_col && c == 0) && !(f.last_col && c + 1 == nc) {
            v.push(if k % 2 == 0 { "band1V" } else { "band2V" });
        }
    }
    if f.band_row {
        let k = r.saturating_sub(f.first_row as usize);
        if !(f.first_row && r == 0) && !(f.last_row && r + 1 == nr) {
            v.push(if k % 2 == 0 { "band1H" } else { "band2H" });
        }
    }
    if f.last_col && c + 1 == nc {
        v.push("lastCol");
    }
    if f.first_col && c == 0 {
        v.push("firstCol");
    }
    if f.last_row && r + 1 == nr {
        v.push("lastRow");
    }
    if f.first_row && r == 0 {
        v.push("firstRow");
    }
    v
}

pub fn draw<'a>(ctx: &Ctx<'a, '_>, pm: &mut Pixmap, tbl: N<'a>, part: &str, ts: Transform, opts: &Opts) {
    let rel = |id: &str| ctx.deck.rel_target(part, id);
    let cols: Vec<f64> = xml::child(tbl, "tblGrid").map(|g| xml::children(g, "gridCol").map(|c| xml::f64a(c, "w").unwrap_or(0.0).clamp(0.0, 1e9)).collect()).unwrap_or_default();
    let rows: Vec<N> = xml::children(tbl, "tr").take(1000).collect();
    if cols.is_empty() || rows.is_empty() {
        return;
    }
    let (nr, nc) = (rows.len(), cols.len().min(1000));
    let tpr = xml::child(tbl, "tblPr");
    let flag = |k| tpr.and_then(|p| xml::boola(p, k)).unwrap_or(false);
    let flags = Flags { first_row: flag("firstRow"), first_col: flag("firstCol"), last_row: flag("lastRow"), last_col: flag("lastCol"), band_row: flag("bandRow"), band_col: flag("bandCol") };
    let style_id = tpr.and_then(|p| xml::child(p, "tableStyleId")).and_then(|n| n.text()).map(|s| s.trim().to_string()).or_else(|| ctx.deck.default_table_style.clone());
    let style: Option<N<'a>> = match style_id.as_deref() {
        Some(id) => match ctx.deck.table_styles.get(id) {
            Some(s) => Some(*s),
            None => builtin_style(id),
        },
        None => None,
    };
    let part_node = |name: &str| style.and_then(|s| xml::child(s, name));
    // Cells and their spans.
    let mut cells: Vec<Cell> = Vec::new();
    for (r, tr) in rows.iter().enumerate() {
        for (c, tc) in xml::children(*tr, "tc").take(nc).enumerate() {
            if xml::boola(tc, "hMerge").unwrap_or(false) || xml::boola(tc, "vMerge").unwrap_or(false) {
                continue;
            }
            let cs = xml::i64a(tc, "gridSpan").unwrap_or(1).clamp(1, (nc - c) as i64) as usize;
            let rs = xml::i64a(tc, "rowSpan").unwrap_or(1).clamp(1, (nr - r) as i64) as usize;
            cells.push(Cell { tc, r, c, rs, cs });
        }
    }
    let col_x: Vec<f64> = std::iter::once(0.0).chain(cols.iter().scan(0.0, |s, w| {
        *s += w;
        Some(*s)
    })).collect();
    let mut heights: Vec<f64> = rows.iter().map(|tr| xml::f64a(*tr, "h").unwrap_or(0.0).clamp(0.0, 1e9)).collect();
    // Text per cell: lists, text style layer from the table style.
    let lists: Vec<N> = {
        let mut v = Vec::new();
        if let Some(d) = ctx.deck.default_text_style {
            v.push(d);
        }
        if let Some(o) = ctx.master.and_then(|m| xml::path(m, &["txStyles", "otherStyle"])) {
            v.push(o);
        }
        v
    };
    let tx_layer = |cell: &Cell| -> Option<RProps<'a>> {
        let mut rp: Option<RProps> = None;
        for name in parts(flags, cell.r, cell.c, nr, nc) {
            let Some(tx) = part_node(name).and_then(|p| xml::child(p, "tcTxStyle")) else { continue };
            let mut layer = RProps::default();
            match xml::attr(tx, "b") {
                Some("on") => layer.bold = Some(true),
                Some("off") => layer.bold = Some(false),
                _ => {}
            }
            match xml::attr(tx, "i") {
                Some("on") => layer.italic = Some(true),
                Some("off") => layer.italic = Some(false),
                _ => {}
            }
            if let Some(fr) = xml::child(tx, "fontRef") {
                let major = xml::attr(fr, "idx") == Some("major");
                layer.latin = Some(if major { "+mj-lt" } else { "+mn-lt" }.into());
            }
            if let Some(f) = xml::child(tx, "font") {
                layer.latin = xml::child(f, "latin").and_then(|l| xml::attr(l, "typeface")).map(str::to_string);
            }
            // The text colour is a direct colour child.
            if xml::kids(tx).into_iter().any(|c| matches!(xml::name(c), "srgbClr" | "schemeClr" | "prstClr" | "sysClr" | "hslClr" | "scrgbClr")) {
                layer.fill = Some(tx);
            }
            match rp.as_mut() {
                Some(r) => r.merge(&layer),
                None => rp = Some(layer),
            }
        }
        rp
    };
    let body_props = |cell: &Cell| -> BodyProps {
        let pr = xml::child(cell.tc, "tcPr");
        let g = |k| pr.and_then(|p| xml::f64a(p, k));
        let mut b = BodyProps { l_ins: Some(g("marL").unwrap_or(91_440.0)), r_ins: Some(g("marR").unwrap_or(91_440.0)), t_ins: Some(g("marT").unwrap_or(45_720.0)), b_ins: Some(g("marB").unwrap_or(45_720.0)), ..Default::default() };
        b.anchor = pr.and_then(|p| xml::attr(p, "anchor")).map(str::to_string);
        b.vert = pr.and_then(|p| xml::attr(p, "vert")).map(str::to_string);
        b
    };
    let cell_w = |c: &Cell| col_x[(c.c + c.cs).min(nc)] - col_x[c.c];
    // Grow rows to fit text (single-row cells first, then spans into their last row).
    let measure = |c: &Cell| -> f64 {
        let Some(body) = xml::child(c.tc, "txBody") else { return 0.0 };
        let bp = body_props(c);
        let w = cell_w(c);
        let probe = ctx.layout_body(body, &lists, tx_layer(c), &bp, (0.0, 0.0, w, 1e9), Transform::identity());
        probe.map_or(0.0, |t| t.laid.height + bp.t_ins.unwrap_or(0.0) + bp.b_ins.unwrap_or(0.0))
    };
    for c in cells.iter().filter(|c| c.rs == 1) {
        let h = measure(c);
        if h > heights[c.r] {
            heights[c.r] = h;
        }
    }
    for c in cells.iter().filter(|c| c.rs > 1) {
        let h = measure(c);
        let have: f64 = heights[c.r..c.r + c.rs].iter().sum();
        if h > have {
            heights[c.r + c.rs - 1] += h - have;
        }
    }
    let row_y: Vec<f64> = std::iter::once(0.0).chain(heights.iter().scan(0.0, |s, h| {
        *s += h;
        Some(*s)
    })).collect();
    let rect_of = |c: &Cell| (col_x[c.c], row_y[c.r], col_x[(c.c + c.cs).min(nc)], row_y[(c.r + c.rs).min(nr)]);
    // Fills.
    if !opts.no_body {
        for c in &cells {
            let (x0, y0, x1, y1) = rect_of(c);
            let Some(r) = sk::Rect::from_ltrb(x0 as f32, y0 as f32, x1 as f32, y1 as f32) else { continue };
            let own = xml::child(c.tc, "tcPr").and_then(|p| paint::fill_of(p, &ctx.colors, &rel));
            let styled = || {
                let mut f = None;
                for name in parts(flags, c.r, c.c, nr, nc) {
                    if let Some(fill) = part_node(name).and_then(|p| xml::path(p, &["tcStyle", "fill"])).and_then(|n| paint::fill_of(n, &ctx.colors, &rel)) {
                        f = Some(fill);
                    }
                    if let Some(fr) = part_node(name).and_then(|p| xml::path(p, &["tcStyle", "fillRef"])) {
                        let ph = color::find_color(fr).and_then(|n| color::parse_color(n, &ctx.colors));
                        f = ctx.theme.fill_style(xml::i64a(fr, "idx").unwrap_or(0)).and_then(|s| paint::parse_fill(s, &ctx.colors.with_ph(ph), &rel)).or(ph.map(Fill::Solid));
                    }
                }
                f
            };
            let fill = own.or_else(styled).or_else(|| tpr.and_then(|p| paint::fill_of(p, &ctx.colors, &rel)));
            if let Some(fill) = fill {
                let path = Some(sk::PathBuilder::from_rect(r));
                ctx_fill(ctx, pm, &path, &fill, r, ts);
            }
        }
        // Borders: table-style edges first, then the cells' own lines on top (an explicit
        // border wins on an edge two cells share).
        for explicit in [false, true] {
            for c in &cells {
                let (x0, y0, x1, y1) = rect_of(c);
                let edges = [
                    ("lnL", "left", if c.c == 0 { "left" } else { "insideV" }, (x0, y0, x0, y1)),
                    ("lnR", "right", if c.c + c.cs >= nc { "right" } else { "insideV" }, (x1, y0, x1, y1)),
                    ("lnT", "top", if c.r == 0 { "top" } else { "insideH" }, (x0, y0, x1, y0)),
                    ("lnB", "bottom", if c.r + c.rs >= nr { "bottom" } else { "insideH" }, (x0, y1, x1, y1)),
                ];
                for (own_name, side_name, style_edge, (ax, ay, bx, by)) in edges {
                    let own = xml::child(c.tc, "tcPr").and_then(|p| xml::child(p, own_name));
                    let line = if explicit {
                        let Some(ln) = own else { continue };
                        paint::parse_line(ln, None, &ctx.colors, &rel)
                    } else {
                        let mut line: Option<Line> = None;
                        for name in parts(flags, c.r, c.c, nr, nc) {
                            let bdr = part_node(name).and_then(|p| xml::path(p, &["tcStyle", "tcBdr"]));
                            // A part's own outer side wins for that side, else the table edge kind.
                            let el = bdr.and_then(|b| xml::child(b, side_name).filter(|_| name != "wholeTbl").or_else(|| xml::child(b, style_edge)));
                            if let Some(ln) = el.and_then(|e| xml::child(e, "ln")) {
                                line = Some(paint::parse_line(ln, None, &ctx.colors, &rel));
                            }
                        }
                        let Some(line) = line else { continue };
                        line
                    };
                    if line.fill.is_none() || line.width <= 0.0 {
                        continue;
                    }
                    let mut pb = sk::PathBuilder::new();
                    pb.move_to(ax as f32, ay as f32);
                    pb.line_to(bx as f32, by as f32);
                    if let (Some(path), Some(bbox)) = (pb.finish(), sk::Rect::from_ltrb(x0 as f32, y0 as f32, x1.max(x0 + 1.0) as f32, y1.max(y0 + 1.0) as f32)) {
                        if let Some((p, mut st)) = paint::stroke_for(&line, bbox, 1.0) {
                            st.line_cap = sk::LineCap::Square;
                            let dev = crate::media::scale_of(ts).0 as f32;
                            if st.width * dev < 1.0 {
                                st.width = 1.0 / dev.max(1e-9);
                            }
                            pm.stroke_path(&path, &p, &st, ts, None);
                        }
                    }
                }
            }
        }
    }
    if !opts.no_text {
        for c in &cells {
            let Some(body) = xml::child(c.tc, "txBody") else { continue };
            let (x0, y0, x1, y1) = rect_of(c);
            let bp = body_props(c);
            if let Some(t) = ctx.layout_body(body, &lists, tx_layer(c), &bp, (x0, y0, x1, y1), ts) {
                ctx.draw_text(pm, &t, opts);
            }
        }
    }
}

fn ctx_fill(ctx: &Ctx, pm: &mut Pixmap, path: &Option<sk::Path>, fill: &Fill, r: sk::Rect, ts: Transform) {
    if let Some(p) = path {
        ctx.fill_path(pm, p, fill, r, ts, None);
    }
}
