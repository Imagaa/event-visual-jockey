//! Text: fonts, style inheritance, PowerPoint-style layout and glyph drawing.
pub mod draw;
pub mod embedded;
pub mod fonts;
pub mod layout;
pub mod props;

#[cfg(test)]
mod tests {
    use super::fonts::{FontOptions, FontStore, default_font_dirs};
    use super::layout::*;
    use super::props::Spacing;

    fn fonts() -> FontStore {
        FontStore::new(&FontOptions { dirs: default_font_dirs(), system: false })
    }

    fn style(size: f64) -> RunStyle {
        RunStyle { size, latin: "Calibri".into(), ..Default::default() }
    }

    fn para(text: &str, size: f64) -> InPara {
        InPara {
            runs: vec![InRun { text: text.into(), style: style(size) }],
            end_style: style(size),
            align: Align::Left,
            mar_l: 0.0,
            mar_r: 0.0,
            indent: 0.0,
            line_spacing: Spacing::Pct(1.0),
            space_before: Spacing::Pts(0.0),
            space_after: Spacing::Pts(0.0),
            bullet: None,
            def_tab: 914_400.0,
            tabs: vec![],
        }
    }

    fn frame(w_in: f64) -> Frame {
        Frame { width: w_in * 914_400.0, height: 5.0 * 914_400.0, wrap: true, anchor: 0, ln_reduction: 0.0 }
    }

    const PT: f64 = EMU_PER_PT;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn single_line_height_is_win_ascent_plus_descent() {
        let l = layout(&fonts(), &frame(5.0), &[para("Hello", 18.0)]);
        let line = &l.paras[0].lines[0];
        // Calibri: (1950 + 550) / 2048 × 18 pt.
        assert!(close(line.height, 18.0 * 2500.0 / 2048.0 * PT, 1.0), "{}", line.height / PT);
        assert!(close(line.baseline, 18.0 * 1950.0 / 2048.0 * PT, 1.0));
        assert!(close(l.height, line.height, 1.0));
    }

    #[test]
    fn percentage_spacing_adds_space_above() {
        let mut p = para("Hello", 20.0);
        p.line_spacing = Spacing::Pct(1.5);
        let l = layout(&fonts(), &frame(5.0), &[p]);
        let line = &l.paras[0].lines[0];
        let single = 20.0 * 2500.0 / 2048.0 * PT;
        assert!(close(line.height, 1.5 * single, 1.0));
        assert!(close(line.baseline, 1.5 * single - 20.0 * 550.0 / 2048.0 * PT, 1.0), "descent stays at the bottom");
    }

    #[test]
    fn exact_spacing_and_autofit_reduction() {
        let mut p = para("Hello", 20.0);
        p.line_spacing = Spacing::Pts(30.0);
        let l = layout(&fonts(), &frame(5.0), &[p]);
        assert!(close(l.paras[0].lines[0].height, 30.0 * PT, 0.5));
        let mut f = frame(5.0);
        f.ln_reduction = 0.2;
        let l = layout(&fonts(), &f, &[para("Hello", 20.0)]);
        assert!(close(l.paras[0].lines[0].height, 0.8 * 20.0 * 2500.0 / 2048.0 * PT, 1.0));
    }

    #[test]
    fn wraps_at_spaces_and_breaks_long_words() {
        let f = fonts();
        let l = layout(&f, &frame(1.0), &[para("aaa bbb ccc ddd eee fff ggg", 18.0)]);
        assert!(l.paras[0].lines.len() >= 2);
        for line in &l.paras[0].lines {
            assert!(line.x1 <= 914_400.0 + 1.0, "line ink {} beyond the box", line.x1);
        }
        let long = layout(&f, &frame(1.0), &[para("Supercalifragilisticexpialidocious", 18.0)]);
        assert!(long.paras[0].lines.len() >= 3, "a long word breaks by characters");
        let one = layout(&f, &Frame { wrap: false, ..frame(1.0) }, &[para("aaa bbb ccc ddd eee fff ggg", 18.0)]);
        assert_eq!(one.paras[0].lines.len(), 1, "no wrap");
    }

    #[test]
    fn line_breaks_and_empty_paragraphs() {
        let f = fonts();
        let l = layout(&f, &frame(5.0), &[para("one\ntwo", 18.0), para("", 18.0), para("x\n", 18.0)]);
        assert_eq!(l.paras[0].lines.len(), 2);
        assert_eq!(l.paras[1].lines.len(), 1);
        assert!(l.paras[1].lines[0].height > 0.0, "empty paragraph keeps its height");
        assert_eq!(l.paras[2].lines.len(), 2, "trailing break opens a line");
    }

    #[test]
    fn alignment() {
        let f = fonts();
        let mut c = para("Hi", 18.0);
        c.align = Align::Center;
        let mut r = para("Hi", 18.0);
        r.align = Align::Right;
        let l = layout(&f, &frame(4.0), &[para("Hi", 18.0), c, r]);
        let w = l.paras[0].lines[0].x1 - l.paras[0].lines[0].x0;
        assert!(close(l.paras[0].lines[0].x0, 0.0, 1.0));
        assert!(close(l.paras[1].lines[0].x0, (4.0 * 914_400.0 - w) / 2.0, 2.0));
        assert!(close(l.paras[2].lines[0].x1, 4.0 * 914_400.0, 2.0));
    }

    #[test]
    fn justify_fills_all_but_the_last_line() {
        let mut p = para("aaa bbb ccc ddd eee fff ggg hhh iii jjj kkk lll", 18.0);
        p.align = Align::Justify;
        let l = layout(&fonts(), &frame(1.5), &[p]);
        let lines = &l.paras[0].lines;
        assert!(lines.len() >= 3);
        for line in &lines[..lines.len() - 1] {
            assert!(close(line.x1, 1.5 * 914_400.0, 2.0), "justified line ends at the margin");
        }
        assert!(lines.last().unwrap().x1 < 1.5 * 914_400.0 - 1000.0);
    }

    #[test]
    fn space_before_is_ignored_on_the_first_paragraph() {
        let mut a = para("A", 18.0);
        a.space_before = Spacing::Pts(12.0);
        let mut b = para("B", 18.0);
        b.space_before = Spacing::Pts(12.0);
        let l = layout(&fonts(), &frame(4.0), &[a, b]);
        assert!(close(l.paras[0].top, 0.0, 0.5));
        let h = 18.0 * 2500.0 / 2048.0 * PT;
        assert!(close(l.paras[1].top, h + 12.0 * PT, 1.0));
    }

    #[test]
    fn hanging_bullet() {
        let mut p = para("Item", 18.0);
        p.mar_l = 342_900.0;
        p.indent = -342_900.0;
        p.bullet = Some(InBullet { text: "•".into(), style: RunStyle { latin: "Arial".into(), ..style(18.0) } });
        let l = layout(&fonts(), &frame(4.0), &[p]);
        let line = &l.paras[0].lines[0];
        let xs: Vec<f64> = line.glyphs.iter().map(|g| g.x).collect();
        let bullet_x = xs.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(close(bullet_x, 0.0, 1.0), "bullet at marL+indent");
        let text_x = line.glyphs.iter().filter(|g| g.face.family != "Liberation Sans").map(|g| g.x).fold(f64::INFINITY, f64::min);
        assert!(close(text_x, 342_900.0, 1.0), "text at marL: {text_x}");
    }

    #[test]
    fn anchors() {
        let f = fonts();
        let mut fr = frame(4.0);
        fr.anchor = 2;
        let l = layout(&f, &fr, &[para("x", 18.0)]);
        assert!(close(l.paras[0].bottom, fr.height, 1.0));
        fr.anchor = 1;
        let l = layout(&f, &fr, &[para("x", 18.0)]);
        assert!(close(l.paras[0].top + l.paras[0].bottom, fr.height, 1.0));
    }

    #[test]
    fn kerning_and_spacing_change_advances() {
        let f = fonts();
        let w = |kern: bool, spc: f64| {
            let mut p = para("AVAVAV", 40.0);
            p.runs[0].style.kern = kern;
            p.runs[0].style.spacing = spc;
            let l = layout(&f, &frame(10.0), &[p]);
            l.paras[0].lines[0].x1
        };
        assert!(w(true, 0.0) < w(false, 0.0), "AV kerns tighter");
        assert!(close(w(false, 2.0) - w(false, 0.0), 6.0 * 2.0 * PT, 1.0));
    }

    #[test]
    fn missing_glyphs_use_a_fallback_font_without_panicking() {
        let l = layout(&fonts(), &frame(5.0), &[para("日本語 مرحبا ✔", 18.0)]);
        assert_eq!(l.paras.len(), 1);
    }
}

