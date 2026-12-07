//! Developer CLI: import a deck like EVJ does and write previews for human review.
//!
//! cargo run --release -p evj-pptx --example render -- deck.pptx out_dir [options]
//!   --size WxH          import size (default 1920x1080)
//!   --fps N             animation package frame rate (default 60)
//!   --gif-width N       preview GIF width (default 640; 0 = no GIFs)
//!   --frames N          also write N evenly spaced full-size PNG frames per animated slide
//!   --no-system-fonts   bundled fonts only (reproducible output)
//!
//! Writes out_dir/deck.json, slideNNN.png, slideNNN.evjanim (+ extracted videos) and
//! out_dir/preview/: slideNNN.gif (whole slide timeline, click pauses shown as holds),
//! frames, and timing.txt with import and render_frame times.
use evj_pptx::anim::player::Player;
use evj_pptx::import::{Options, import};
use resvg::tiny_skia::Pixmap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn arg<T: std::str::FromStr>(args: &[String], name: &str) -> Option<T> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok())
}

fn downscale(pm: &Pixmap, w: u32) -> Option<image::RgbaImage> {
    let img = image::RgbaImage::from_raw(pm.width(), pm.height(), pm.data().to_vec())?;
    let h = (pm.height() as f64 * w as f64 / pm.width() as f64).round().max(1.0) as u32;
    Some(image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle))
}

fn write_gif(path: &Path, frames: &[(image::RgbaImage, u16)]) -> anyhow::Result<()> {
    let Some((first, _)) = frames.first() else { return Ok(()) };
    let f = std::fs::File::create(path)?;
    let mut enc = gif::Encoder::new(std::io::BufWriter::new(f), first.width() as u16, first.height() as u16, &[])?;
    enc.set_repeat(gif::Repeat::Infinite)?;
    for (img, delay_cs) in frames {
        let mut rgba = img.as_raw().clone();
        let mut fr = gif::Frame::from_rgba_speed(img.width() as u16, img.height() as u16, &mut rgba, 10);
        fr.delay = *delay_cs;
        enc.write_frame(&fr)?;
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: render <deck.pptx> <out_dir> [--size 1920x1080] [--fps 30] [--gif-width 640] [--frames N] [--no-system-fonts]");
        std::process::exit(2);
    }
    let (input, out) = (PathBuf::from(&args[0]), PathBuf::from(&args[1]));
    let (w, h) = args
        .iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.split_once('x'))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        .unwrap_or((1920u32, 1080u32));
    let fps: f64 = arg(&args, "--fps").unwrap_or(60.0);
    let gif_w: u32 = arg(&args, "--gif-width").unwrap_or(640);
    let nframes: usize = arg(&args, "--frames").unwrap_or(0);
    let mut opts = Options::new(w, h);
    opts.fps = fps;
    opts.system_fonts = !args.iter().any(|a| a == "--no-system-fonts");
    let t0 = Instant::now();
    let last = std::rc::Rc::new(std::cell::Cell::new(Instant::now()));
    let per_slide = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    {
        let (last, per_slide) = (last.clone(), per_slide.clone());
        opts.progress = Some(Box::new(move |done, total| {
            let dt = last.get().elapsed();
            last.set(Instant::now());
            per_slide.borrow_mut().push(dt);
            eprintln!("slide {done}/{total} in {dt:.2?}");
        }));
    }
    let deck = import(&input, &out, &opts)?;
    let total = t0.elapsed();
    let prev = out.join("preview");
    std::fs::create_dir_all(&prev)?;
    let mut report = String::new();
    report += &format!("deck: {}\nsize: {w}x{h}, fps {fps}\nslides: {}\nimport total: {total:.2?}\n", input.display(), deck.slides.len());
    for (i, d) in per_slide.borrow().iter().enumerate() {
        report += &format!("  slide {:3}: import {:.0} ms\n", i + 1, d.as_secs_f64() * 1000.0);
    }
    for (i, s) in deck.slides.iter().enumerate() {
        let Some(pkg) = &s.video else { continue };
        let t = Instant::now();
        let mut player = Player::open(pkg)?;
        let open = t.elapsed();
        let (pw, ph) = (player.width(), player.height());
        let mut frame = Pixmap::new(pw, ph).unwrap();
        // render_frame timing over the whole timeline at the package frame rate.
        let n = ((s.end * fps).ceil() as usize).max(1);
        let mut times = Vec::with_capacity(n);
        let mut gif_frames = Vec::new();
        let gif_every = (fps / 15.0).round().max(1.0) as usize;
        for k in 0..n {
            let tt = k as f64 / fps;
            let t1 = Instant::now();
            player.render(tt, &mut frame, &[]);
            times.push(t1.elapsed().as_secs_f64() * 1000.0);
            if gif_w > 0 && k % gif_every == 0 {
                if let Some(small) = downscale(&frame, gif_w) {
                    // Hold one second at every click boundary so the steps are visible.
                    let at_step = s.steps.iter().skip(1).any(|st| (st - tt).abs() < 0.5 / fps * gif_every as f64);
                    gif_frames.push((small, if at_step { 100 } else { (100.0 * gif_every as f64 / fps).round() as u16 }));
                }
            }
        }
        if gif_w > 0 {
            write_gif(&prev.join(format!("slide{:03}.gif", i + 1)), &gif_frames)?;
        }
        // Contact sheet: 12 moments of the slide's timeline, 4 per row.
        {
            let (cols, rows, tw) = (4u32, 3u32, 480u32);
            let th = (ph as f64 * tw as f64 / pw as f64).round() as u32;
            let mut sheet = image::RgbaImage::from_pixel(cols * (tw + 8) + 8, rows * (th + 8) + 8, image::Rgba([40, 40, 40, 255]));
            for k in 0..cols * rows {
                let tt = s.end * k as f64 / (cols * rows - 1) as f64;
                player.render(tt, &mut frame, &[]);
                if let Some(small) = downscale(&frame, tw) {
                    image::imageops::overlay(&mut sheet, &small, (8 + (k % cols) * (tw + 8)) as i64, (8 + (k / cols) * (th + 8)) as i64);
                }
            }
            sheet.save(prev.join(format!("slide{:03}-sheet.png", i + 1)))?;
        }
        if nframes > 0 {
            let dir = prev.join(format!("slide{:03}", i + 1));
            std::fs::create_dir_all(&dir)?;
            for k in 0..nframes {
                let tt = s.end * k as f64 / (nframes.max(2) - 1) as f64;
                player.render(tt, &mut frame, &[]);
                evj_pptx::pngio::save(&frame, &dir.join(format!("t{:06.3}.png", tt)), true)?;
            }
        }
        times.sort_by(|a, b| a.total_cmp(b));
        let avg = times.iter().sum::<f64>() / times.len() as f64;
        let p95 = times[(times.len() * 95 / 100).min(times.len() - 1)];
        report += &format!(
            "  slide {:3}: package {} layers, open {:.0} ms, render_frame {}x{} avg {:.2} ms, p95 {:.2} ms, max {:.2} ms ({} frames), steps {:?}, end {:.2}s\n",
            i + 1,
            player.manifest.layers.len(),
            open.as_secs_f64() * 1000.0,
            pw,
            ph,
            avg,
            p95,
            times.last().copied().unwrap_or(0.0),
            times.len(),
            s.steps,
            s.end
        );
    }
    std::fs::File::create(prev.join("timing.txt"))?.write_all(report.as_bytes())?;
    print!("{report}");
    Ok(())
}
