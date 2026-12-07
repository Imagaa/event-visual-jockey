//! Glyph drawing: outlines from the font, filled (and optionally stroked) with caller paints,
//! synthetic bold / italic, underline / strike lines, highlights; metafile text.
use super::fonts::FontStore;
use super::layout::{Laid, LineOut};
use resvg::tiny_skia::{self as sk, FillRule, Paint, Pixmap, Stroke, Transform};

/// How a run is filled and stroked; shaders are in text-area coordinates.
pub struct TextPaints<'p> {
    pub fills: Vec<Option<Paint<'p>>>,
    pub outlines: Vec<(Paint<'p>, Stroke)>,
}

/// Glyph (font units, y up) → text-area units.
fn glyph_local(g: &super::layout::Glyph) -> Transform {
    let k = (g.size / g.face.upem) as f32;
    let mut t = Transform::from_translate(g.x as f32, g.y as f32).pre_scale(k, -k);
    if g.fake_italic {
        // ~12° oblique, in font space (y up).
        t = t.pre_concat(Transform::from_row(1.0, 0.0, 0.21, 1.0, 0.0, 0.0));
    }
    t
}

fn draw_line(pm: &mut Pixmap, line: &LineOut, ts: Transform, paints: &TextPaints, clip: Option<&sk::Mask>) {
    for &(x0, y0, x1, y1, c) in &line.highlights {
        if let Some(r) = sk::Rect::from_ltrb(x0 as f32, y0 as f32, x1 as f32, y1 as f32) {
            let mut p = Paint::default();
            p.set_color(c.skia());
            pm.fill_rect(r, &p, ts, clip);
        }
    }
    for g in &line.glyphs {
        let Some(path) = g.face.outline(g.gid) else { continue };
        let local = glyph_local(g);
        let gts = ts.pre_concat(local);
        if let Some(Some(paint)) = paints.fills.get(g.paint) {
            if matches!(paint.shader, sk::Shader::SolidColor(_)) {
                pm.fill_path(&path, paint, FillRule::Winding, gts, clip);
                if g.fake_bold {
                    let st = Stroke { width: (g.face.upem / 28.0) as f32, line_join: sk::LineJoin::Round, ..Default::default() };
                    pm.stroke_path(&path, paint, &st, gts, clip);
                }
            } else if let Some(p2) = (*path).clone().transform(local) {
                // Gradients span the text area: draw the glyph in text-area space.
                pm.fill_path(&p2, paint, FillRule::Winding, ts, clip);
                if g.fake_bold {
                    let st = Stroke { width: (g.size / 28.0) as f32, line_join: sk::LineJoin::Round, ..Default::default() };
                    pm.stroke_path(&p2, paint, &st, ts, clip);
                }
            }
        }
        if let Some((paint, stroke)) = g.outline.and_then(|i| paints.outlines.get(i)) {
            // Stroke width is in text units: divide out the glyph scale.
            let k = (g.size / g.face.upem) as f32;
            let st = Stroke { width: stroke.width / k.max(1e-6), ..stroke.clone() };
            pm.stroke_path(&path, paint, &st, gts, clip);
        }
    }
    for d in &line.decos {
        if let (Some(Some(paint)), Some(r)) = (paints.fills.get(d.paint), sk::Rect::from_ltrb(d.x0 as f32, (d.y - d.thickness / 2.0) as f32, d.x1 as f32, (d.y + d.thickness / 2.0) as f32)) {
            pm.fill_rect(r, paint, ts, clip);
        }
    }
}

/// Draws laid-out text; `only` = draw just these paragraphs (animation builds).
pub fn draw(pm: &mut Pixmap, laid: &Laid, ts: Transform, paints: &TextPaints, only: Option<&[usize]>, clip: Option<&sk::Mask>) {
    for (pi, p) in laid.paras.iter().enumerate() {
        if only.is_some_and(|o| !o.contains(&pi)) {
            continue;
        }
        for line in &p.lines {
            draw_line(pm, line, ts, paints, clip);
        }
    }
}

/// Metafile text through the same fonts and shaping.
pub struct MetaText<'f> {
    pub fonts: &'f FontStore,
}

impl crate::metafile::TextPainter for MetaText<'_> {
    fn paint(&self, pm: &mut Pixmap, text: &str, font: &crate::metafile::Font, size: f32, color: crate::metafile::Col, x: f32, y: f32, angle: f32, align: u32, ts: Transform, clip: Option<&sk::Mask>) {
        use super::layout::*;
        let style = RunStyle { size: size as f64 / EMU_PER_PT, bold: font.weight >= 600, italic: font.italic, underline: font.underline, strike: font.strike, latin: font.face.clone(), ..Default::default() };
        let para = InPara {
            runs: vec![InRun { text: text.replace(['\n', '\r'], " "), style: style.clone() }],
            end_style: style,
            align: Align::Left,
            mar_l: 0.0,
            mar_r: 0.0,
            indent: 0.0,
            line_spacing: super::props::Spacing::Pct(1.0),
            space_before: super::props::Spacing::Pts(0.0),
            space_after: super::props::Spacing::Pts(0.0),
            bullet: None,
            def_tab: 914_400.0,
            tabs: vec![],
        };
        let frame = Frame { width: 1e12, height: 1e12, wrap: false, anchor: 0, ln_reduction: 0.0 };
        let laid = layout(self.fonts, &frame, &[para]);
        let Some(line) = laid.paras.first().and_then(|p| p.lines.first()) else { return };
        // Sizes were in device units ("EMU" here); align: TA_CENTER 6, TA_RIGHT 2, TA_BASELINE 24, TA_BOTTOM 8.
        let width = line.x1 - line.x0.min(0.0);
        let dx = match align & 6 {
            6 => -width / 2.0,
            2 => -width,
            _ => 0.0,
        };
        let asc = line.baseline - line.top;
        let desc = line.top + line.height - line.baseline;
        let dy = match align & 24 {
            24 => -line.baseline,
            8 => -line.baseline - desc,
            _ => -line.baseline + asc,
        };
        let mut paint = Paint::default();
        paint.set_color_rgba8(color.0, color.1, color.2, 255);
        paint.anti_alias = true;
        let paints = TextPaints { fills: vec![Some(paint)], outlines: vec![] };
        let t = ts.pre_translate(x, y).pre_rotate(angle).pre_translate(dx as f32, dy as f32);
        draw(pm, &laid, t, &paints, None, clip);
    }
}
