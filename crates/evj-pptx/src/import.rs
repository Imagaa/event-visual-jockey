//! PPTX → EVJ slide deck folder: `slideNNN.png` (built slide), `slideNNN.evjanim` (animations,
//! transition, embedded video), extracted videos, speaker notes and `deck.json` — the same
//! contract as the PowerPoint importer, so the grid, clicker and presenter view work unchanged.
use crate::anim::{self, build, package, player::Player, timing};
use crate::deck::Deck;
use crate::media::Media;
use crate::opc::{Limits, Package};
use crate::render::{Ctx, Level};
use crate::text::fonts::{FontOptions, FontStore, default_font_dirs};
use crate::xml::{self, Docs};
use anyhow::{Context, Result, bail, ensure};
use evj_core::slides::{Slide, SlideDeck};
use resvg::tiny_skia::Pixmap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Options {
    pub width: u32,
    pub height: u32,
    /// Animation package frame rate.
    pub fps: f64,
    pub font_dirs: Vec<PathBuf>,
    pub system_fonts: bool,
    /// Hidden slides are kept by default, like PowerPoint's export (and reported).
    pub include_hidden: bool,
    /// The whole import stops with an error after this long.
    pub time_limit: Duration,
    pub limits: Limits,
    /// Called with (slide done, slide count).
    pub progress: Option<Box<dyn Fn(usize, usize)>>,
}

impl Options {
    pub fn new(width: u32, height: u32) -> Options {
        Options { width, height, fps: 60.0, font_dirs: default_font_dirs(), system_fonts: true, include_hidden: true, time_limit: Duration::from_secs(20 * 60), limits: Limits::default(), progress: None }
    }
}

/// Largest size with the slide's aspect that fits `w`×`h`.
pub fn fit(slide: (f64, f64), w: u32, h: u32) -> (u32, u32) {
    let k = (w as f64 / slide.0).min(h as f64 / slide.1);
    (((slide.0 * k).round() as u32).max(1), ((slide.1 * k).round() as u32).max(1))
}

/// Video shapes of a slide (embedded media only; linked files cannot travel with the show).
fn videos(ctx: &Ctx, deck: &Deck, out: &Path, n: usize, warnings: &mut Vec<String>) -> Vec<build::VideoItem> {
    let mut v = Vec::new();
    for it in ctx.items().into_iter().filter(|i| i.level == Level::Slide) {
        for pic in it.node.descendants().filter(|d| d.is_element() && d.tag_name().name() == "pic") {
            let Some(nv) = xml::path(pic, &["nvPicPr", "nvPr"]) else { continue };
            let media = nv.descendants().find(|d| d.is_element() && d.tag_name().name() == "media").and_then(|m| xml::attr_ns(m, "embed"));
            let link = xml::child(nv, "videoFile").and_then(|f| xml::attr_ns(f, "link"));
            let Some(part) = media.or(link).and_then(|id| deck.rel_target(&it.part, id)) else { continue };
            let Some(spid) = crate::render::shape_id(pic) else { continue };
            let ext = Path::new(&part).extension().and_then(|e| e.to_str()).unwrap_or("mp4").to_ascii_lowercase();
            let ext = if ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.len() <= 5 { ext } else { "mp4".into() };
            let file = format!("slide{:03}-media{}.{ext}", n, v.len() + 1);
            if let Err(e) = deck.pkg.copy_to(&part, &out.join(&file)) {
                warnings.push(format!("Slide {n}: a video ({part}) cannot be extracted and is not played ({e:#})"));
                continue;
            }
            // Unknown length (not MP4/MOV): the slide still shows its poster frame.
            let duration = anim::media_duration_file(&out.join(&file)).unwrap_or(0.0);
            v.push(build::VideoItem { spid, part, file, duration });
        }
    }
    v
}

struct SlideOut {
    slide: Slide,
    /// Things the operator should know about this slide.
    warnings: Vec<String>,
    /// Last frame (transition source for the next slide).
    end_frame: Pixmap,
}

#[allow(clippy::too_many_arguments)]
fn import_slide(deck: &Deck, i: usize, n: usize, fonts: &FontStore, media: &Media, size: (u32, u32), out: &Path, fps: f64, prev: Option<&Pixmap>) -> Result<SlideOut> {
    let ctx = Ctx::new(deck, i, fonts, media, size.0, size.1).context("slide cannot be read")?;
    let image = out.join(format!("slide{n:03}.png"));
    let still = ctx.render().context("out of memory")?;
    crate::pngio::save(&still, &image, true)?;
    let notes = deck.notes(&deck.slides[i]);
    let mut warnings = Vec::new();
    let charts = ctx.root.descendants().filter(|d| d.is_element() && d.tag_name().name() == "graphicData" && xml::attr(*d, "uri").is_some_and(|u| u.ends_with("/chart") || u.ends_with("/chartex"))).count();
    if charts > 0 {
        warnings.push(format!("Slide {n}: {charts} chart(s) not shown — EVJ's engine does not draw charts (import the presentation as PDF, or use PowerPoint)"));
    }
    let mut tl = timing::parse(ctx.root);
    let vids = videos(&ctx, deck, out, n, &mut warnings);
    for v in &vids {
        if !tl.media.iter().any(|m| m.spid == v.spid) {
            // No play command ("when clicked on"): EVJ plays it when the slide appears.
            tl.media.push(timing::MediaPlay { spid: v.spid, start: tl.transition.as_ref().map_or(0.0, |t| t.dur) });
        }
    }
    if !tl.animated() && vids.is_empty() {
        return Ok(SlideOut { slide: Slide { image, video: None, steps: vec![0.0], end: 0.0, notes }, warnings, end_frame: still });
    }
    // Embedded video plays at its own rate (≤ 30 fps); drawing it twice as often only costs CPU.
    let fps = if vids.is_empty() { fps } else { fps.min(30.0) };
    let built = match build::build(&ctx, &tl, &vids, fps, prev.is_some()) {
        Ok(b) => b,
        Err(e) => {
            warnings.push(format!("Slide {n}: shown without animations or video — {e:#}"));
            return Ok(SlideOut { slide: Slide { image, video: None, steps: vec![0.0], end: 0.0, notes }, warnings, end_frame: still });
        }
    };
    let mut blobs = Vec::with_capacity(built.sprites.len() + 1);
    for (l, sp) in built.manifest.layers.iter().zip(&built.sprites) {
        blobs.push((l.image.clone(), crate::pngio::encode(sp, false)?));
    }
    if let Some(p) = prev {
        blobs.push(("from.png".to_string(), crate::pngio::encode(p, true)?));
    }
    let pkg = out.join(format!("slide{n:03}.evjanim"));
    package::write(&pkg, &built.manifest, &blobs)?;
    let (steps, end) = (built.manifest.steps.clone(), built.manifest.duration);
    let mut player = Player::new(built.manifest, built.sprites, prev.cloned());
    let mut end_frame = Pixmap::new(size.0, size.1).context("out of memory")?;
    player.render(end, &mut end_frame, &[]);
    Ok(SlideOut { slide: Slide { image, video: Some(pkg), steps, end, notes }, warnings, end_frame })
}

/// Imports `input` into `out_dir` and writes `deck.json`.
pub fn import(input: &Path, out_dir: &Path, opts: &Options) -> Result<SlideDeck> {
    let started = Instant::now();
    let input = std::path::absolute(input)?;
    ensure!(input.exists(), "{} not found", input.display());
    std::fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;
    let out = std::path::absolute(out_dir)?;
    let pkg = Package::open(&input, opts.limits)?;
    let docs = Docs::parse(&pkg);
    let deck = Deck::open(&pkg, &docs)?;
    let mut warnings: Vec<String> = deck.unreadable.iter().map(|p| format!("A slide ({p}) cannot be read and is left out of the deck")).collect();
    let mut fonts = FontStore::new(&FontOptions { dirs: opts.font_dirs.clone(), system: opts.system_fonts });
    for ef in &deck.embedded_fonts {
        if let Ok(b) = pkg.bytes(&ef.part)
            && !fonts.add_embedded(&ef.family, b) {
                warnings.push(format!("Embedded font {} cannot be read; a substitute font is used", ef.family));
            }
    }
    let size = fit(deck.size, opts.width.clamp(16, 8192), opts.height.clamp(16, 8192));
    let media = Media::for_output(size.0, size.1);
    let chosen: Vec<usize> = (0..deck.slides.len()).filter(|i| opts.include_hidden || !deck.slides[*i].hidden).collect();
    let hidden: Vec<String> = chosen.iter().enumerate().filter(|(_, i)| deck.slides[**i].hidden).map(|(k, _)| (k + 1).to_string()).collect();
    if !hidden.is_empty() {
        warnings.push(format!("Slide(s) {} are hidden in PowerPoint; EVJ keeps them in the deck like the PowerPoint importer — skip them with the grid / clicker if needed", hidden.join(", ")));
    }
    ensure!(!chosen.is_empty(), "the presentation has no slides");
    let mut slides = Vec::with_capacity(chosen.len());
    let mut prev: Option<Pixmap> = None;
    for (k, &i) in chosen.iter().enumerate() {
        if started.elapsed() > opts.time_limit {
            bail!("the import took too long and was stopped after {} of {} slides", k, chosen.len());
        }
        let n = k + 1;
        let r = catch_unwind(AssertUnwindSafe(|| import_slide(&deck, i, n, &fonts, &media, size, &out, opts.fps, prev.as_ref())));
        let so = match r {
            Ok(Ok(s)) => s,
            other => {
                let why = match other {
                    Ok(Err(e)) => format!("{e:#}"),
                    _ => "internal error".to_string(),
                };
                warnings.push(format!("Slide {n} could not be drawn ({why}); a blank white slide stands in"));
                let mut pm = Pixmap::new(size.0, size.1).context("out of memory")?;
                pm.fill(resvg::tiny_skia::Color::WHITE);
                let image = out.join(format!("slide{n:03}.png"));
                crate::pngio::save(&pm, &image, true)?;
                SlideOut { slide: Slide { image, video: None, steps: vec![0.0], end: 0.0, notes: deck.notes(&deck.slides[i]) }, warnings: Vec::new(), end_frame: pm }
            }
        };
        prev = Some(so.end_frame);
        warnings.extend(so.warnings);
        slides.push(so.slide);
        if let Some(p) = &opts.progress {
            p(k + 1, chosen.len());
        }
    }
    let title = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let deck_out = SlideDeck { title, source: input.clone(), width: opts.width, height: opts.height, slides };
    deck_out.save(&out)?;
    for w in &warnings {
        eprintln!("evj-pptx: {w}");
    }
    evj_core::slides::write_warnings(&out, &warnings)?;
    Ok(deck_out)
}
