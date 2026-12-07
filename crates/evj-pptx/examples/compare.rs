//! Fidelity scores: reference slide images (e.g. PowerPoint's export) against EVJ's.
//!
//! cargo run --release -p evj-pptx --example compare -- <reference_dir> <evj_dir> <out_dir>
//!
//! Pairs `slideNNN.png` by name, scales EVJ's image to the reference size if they differ, and
//! writes per slide: mean absolute error (0–255), PSNR (dB), share of pixels off by more than 32,
//! and SSIM (8×8 windows on luminance, 1.0 = identical); plus `slideNNN-diff.png`
//! (reference | EVJ | differences in red over the reference) and report.md / report.csv.
use image::{GrayImage, RgbImage, imageops};
use std::fmt::Write as _;
use std::path::Path;

struct Score {
    mae: f64,
    psnr: f64,
    off: f64,
    ssim: f64,
}

fn luma(img: &RgbImage) -> GrayImage {
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y).0;
        image::Luma([((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8])
    })
}

fn ssim(a: &GrayImage, b: &GrayImage) -> f64 {
    let (c1, c2) = ((0.01f64 * 255.0).powi(2), (0.03f64 * 255.0).powi(2));
    let (w, h) = (a.width(), a.height());
    let (mut sum, mut n) = (0.0, 0usize);
    for by in (0..h.saturating_sub(7)).step_by(8) {
        for bx in (0..w.saturating_sub(7)).step_by(8) {
            let (mut ma, mut mb) = (0.0, 0.0);
            let px: Vec<(f64, f64)> = (0..64).map(|i| (a.get_pixel(bx + i % 8, by + i / 8).0[0] as f64, b.get_pixel(bx + i % 8, by + i / 8).0[0] as f64)).collect();
            for (x, y) in &px {
                ma += x;
                mb += y;
            }
            ma /= 64.0;
            mb /= 64.0;
            let (mut va, mut vb, mut cov) = (0.0, 0.0, 0.0);
            for (x, y) in &px {
                va += (x - ma).powi(2);
                vb += (y - mb).powi(2);
                cov += (x - ma) * (y - mb);
            }
            va /= 63.0;
            vb /= 63.0;
            cov /= 63.0;
            sum += ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            n += 1;
        }
    }
    if n == 0 { 1.0 } else { sum / n as f64 }
}

fn score(r: &RgbImage, e: &RgbImage) -> (Score, RgbImage) {
    let (w, h) = (r.width(), r.height());
    let (mut abs, mut sq, mut off) = (0u64, 0f64, 0usize);
    let mut diff = RgbImage::new(w, h);
    for (x, y, p) in r.enumerate_pixels() {
        let q = e.get_pixel(x, y);
        let d: Vec<i32> = (0..3).map(|k| p.0[k] as i32 - q.0[k] as i32).collect();
        let m = d.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
        abs += d.iter().map(|v| v.unsigned_abs() as u64).sum::<u64>();
        sq += d.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        off += (m > 32) as usize;
        let g = ((p.0[0] as u32 + p.0[1] as u32 + p.0[2] as u32) / 3 / 2 + 64) as u8;
        let red = (m * 4).min(255) as u8;
        diff.put_pixel(x, y, image::Rgb([g.max(red), g.saturating_sub(red / 2), g.saturating_sub(red / 2)]));
    }
    let n = (w * h) as f64;
    let mse = sq / (n * 3.0);
    let psnr = if mse <= 0.0 { 99.0 } else { 10.0 * (255.0f64 * 255.0 / mse).log10() };
    // SSIM on a ≤960-wide copy (speed).
    let k = (960.0 / w as f64).min(1.0);
    let (sw, sh) = (((w as f64 * k) as u32).max(8), ((h as f64 * k) as u32).max(8));
    let (la, lb) = (luma(&imageops::resize(r, sw, sh, imageops::FilterType::Triangle)), luma(&imageops::resize(e, sw, sh, imageops::FilterType::Triangle)));
    (Score { mae: abs as f64 / (n * 3.0), psnr, off: off as f64 / n, ssim: ssim(&la, &lb) }, diff)
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [refd, evjd, outd] = &args[..] else {
        eprintln!("usage: compare <reference_dir> <evj_dir> <out_dir>");
        std::process::exit(2);
    };
    let (refd, evjd, outd) = (Path::new(refd), Path::new(evjd), Path::new(outd));
    std::fs::create_dir_all(outd)?;
    let mut names: Vec<String> = std::fs::read_dir(refd)?.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.starts_with("slide") && n.ends_with(".png")).collect();
    names.sort();
    let mut md = String::from("| slide | MAE (0-255) | PSNR dB | pixels off >32 | SSIM |\n|---|---|---|---|---|\n");
    let mut csv = String::from("slide,mae,psnr,off_share,ssim\n");
    let mut all = Vec::new();
    for name in &names {
        let r = image::open(refd.join(name))?.to_rgb8();
        let Ok(e) = image::open(evjd.join(name)) else {
            let _ = writeln!(md, "| {name} | missing in EVJ output | | | |");
            continue;
        };
        let mut e = e.to_rgb8();
        if e.dimensions() != r.dimensions() {
            e = imageops::resize(&e, r.width(), r.height(), imageops::FilterType::CatmullRom);
        }
        let (s, diff) = score(&r, &e);
        let mut side = RgbImage::new(r.width() * 3, r.height());
        imageops::overlay(&mut side, &r, 0, 0);
        imageops::overlay(&mut side, &e, r.width() as i64, 0);
        imageops::overlay(&mut side, &diff, 2 * r.width() as i64, 0);
        let stem = name.trim_end_matches(".png");
        side.save(outd.join(format!("{stem}-diff.png")))?;
        let _ = writeln!(md, "| {stem} | {:.2} | {:.1} | {:.2}% | {:.4} |", s.mae, s.psnr, s.off * 100.0, s.ssim);
        let _ = writeln!(csv, "{stem},{:.4},{:.3},{:.6},{:.5}", s.mae, s.psnr, s.off, s.ssim);
        println!("{stem}: MAE {:.2}  PSNR {:.1} dB  off {:.2}%  SSIM {:.4}", s.mae, s.psnr, s.off * 100.0, s.ssim);
        all.push(s);
    }
    if !all.is_empty() {
        let n = all.len() as f64;
        let avg = |f: &dyn Fn(&Score) -> f64| all.iter().map(f).sum::<f64>() / n;
        let worst = all.iter().map(|s| s.ssim).fold(1.0, f64::min);
        let _ = writeln!(md, "\n**Mean** over {} slides: MAE {:.2}, PSNR {:.1} dB, pixels off {:.2}%, SSIM {:.4} (worst {:.4}).", all.len(), avg(&|s| s.mae), avg(&|s| s.psnr), avg(&|s| s.off) * 100.0, avg(&|s| s.ssim), worst);
    }
    std::fs::write(outd.join("report.md"), md)?;
    std::fs::write(outd.join("report.csv"), csv)?;
    println!("report: {}", outd.join("report.md").display());
    Ok(())
}
