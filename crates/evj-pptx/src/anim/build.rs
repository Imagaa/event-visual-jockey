//! Turns a slide + its timeline into an animation package: static runs of shapes flattened
//! into layers, every animated object (or text paragraph of a build) its own cropped sprite,
//! behaviours evaluated to numbers for the sprite's geometry.
use super::expr::{self, Vars};
use super::package::{Beh, LayerSpec, MAX_LAYERS, Manifest, TransitionSpec, Track, VideoSpec};
use super::timing::{Behavior, Class, Effect, Timeline, Value};
use crate::render::{Ctx, Item, Opts};
use crate::xml;
use anyhow::{Result, bail};
use resvg::tiny_skia::{self as sk, Pixmap, Transform};
use std::collections::HashMap;

/// A video shape of the slide: its part, the file name it gets next to the package, length.
#[derive(Debug, Clone)]
pub struct VideoItem {
    pub spid: u32,
    pub part: String,
    pub file: String,
    pub duration: f64,
}

pub struct Built {
    pub manifest: Manifest,
    pub sprites: Vec<Pixmap>,
}

/// Tight bounding box of painted pixels → (x, y, sprite).
fn crop(pm: Pixmap) -> (i32, i32, Pixmap) {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let data = pm.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for y in 0..h {
        let row = &data[y * w * 4..(y + 1) * w * 4];
        let mut first = None;
        let mut last = 0;
        for x in 0..w {
            if row[x * 4 + 3] != 0 {
                if first.is_none() {
                    first = Some(x);
                }
                last = x;
            }
        }
        if let Some(f) = first {
            x0 = x0.min(f);
            x1 = x1.max(last + 1);
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return (0, 0, Pixmap::new(1, 1).unwrap_or(pm));
    }
    match sk::IntRect::from_ltrb(x0 as i32, y0 as i32, x1 as i32, y1 as i32).and_then(|r| pm.clone_rect(r)) {
        Some(c) => (x0 as i32, y0 as i32, c),
        None => (0, 0, pm),
    }
}

fn aabb(ts: Transform, r: (f64, f64, f64, f64)) -> [f64; 4] {
    let mut pts = [sk::Point::from_xy(r.0 as f32, r.1 as f32), sk::Point::from_xy(r.2 as f32, r.1 as f32), sk::Point::from_xy(r.0 as f32, r.3 as f32), sk::Point::from_xy(r.2 as f32, r.3 as f32)];
    ts.map_points(&mut pts);
    let xs = pts.iter().map(|p| p.x as f64);
    let ys = pts.iter().map(|p| p.y as f64);
    let (x0, x1) = (xs.clone().fold(f64::INFINITY, f64::min), xs.fold(f64::NEG_INFINITY, f64::max));
    let (y0, y1) = (ys.clone().fold(f64::INFINITY, f64::min), ys.fold(f64::NEG_INFINITY, f64::max));
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

fn value(v: &Value, vars: &Vars) -> f64 {
    match v {
        Value::Num(n) => *n,
        Value::Formula(f) => expr::eval(f, vars).unwrap_or(match f.as_str() {
            s if s.contains("ppt_x") => vars.x,
            s if s.contains("ppt_y") => vars.y,
            s if s.contains("ppt_w") => vars.w,
            s if s.contains("ppt_h") => vars.h,
            _ => 0.0,
        }),
    }
}

/// Numeric behaviours for an object whose box is `anchor` (pixels) on a `size` slide.
fn convert(effects: &[&Effect], anchor: [f64; 4], size: (f64, f64)) -> Track {
    let (w, h) = size;
    let base = Vars { x: (anchor[0] + anchor[2] / 2.0) / w, y: (anchor[1] + anchor[3] / 2.0) / h, w: anchor[2] / w, h: anchor[3] / h, t: 0.0 };
    let mut sorted: Vec<&&Effect> = effects.iter().collect();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start));
    let initially_visible = sorted.iter().find(|e| matches!(e.class, Class::Entr | Class::Exit)).is_none_or(|e| e.class != Class::Entr);
    let mut behaviors = Vec::new();
    for e in sorted {
        for b in &e.behaviors {
            behaviors.push(match b {
                Behavior::Set { at, visible } => Beh::Set { at: *at, visible: *visible },
                Behavior::Fade { timing, entering } => Beh::Fade { timing: timing.clone(), entering: *entering },
                Behavior::Wipe { timing, dir, entering } => Beh::Wipe { timing: timing.clone(), dir: *dir, entering: *entering },
                Behavior::Scale { timing, from, to } => Beh::Scale { timing: timing.clone(), from: *from, to: *to },
                Behavior::Anim { timing, attr, keys } => {
                    let keys = keys.iter().map(|(tm, v)| (*tm, value(v, &Vars { t: *tm, ..base }))).collect();
                    Beh::Anim { timing: timing.clone(), attr: *attr, keys }
                }
            });
        }
    }
    Track { initially_visible, behaviors }
}

fn all_ids(n: crate::xml::N) -> Vec<u32> {
    n.descendants().filter(|d| d.is_element() && d.tag_name().name() == "cNvPr").filter_map(|d| xml::attr(d, "id")?.parse().ok()).collect()
}

/// Builds the package contents. `from` = the previous slide's last frame (transition source).
/// Fails (before drawing anything) when the slide would need more than [`MAX_LAYERS`] layers.
pub fn build(ctx: &Ctx, tl: &Timeline, videos: &[VideoItem], fps: f64, has_from: bool) -> Result<Built> {
    let (w, h) = (ctx.width, ctx.height);
    let size = (w as f64, h as f64);
    let items: Vec<Item> = ctx.items();
    // Animation target id → item (nested ids map to their top-level item).
    let mut owner: HashMap<u32, usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        if it.level != crate::render::Level::Slide {
            continue;
        }
        for id in all_ids(it.node) {
            owner.entry(id).or_insert(i);
        }
    }
    let mut whole: HashMap<usize, Vec<&Effect>> = HashMap::new();
    type ParaEffects<'e> = Vec<((u32, u32), &'e Effect)>;
    let mut paras: HashMap<usize, ParaEffects> = HashMap::new();
    for e in &tl.effects {
        let Some(&i) = owner.get(&e.target.spid) else { continue };
        match e.target.paras {
            Some(r) if !e.target.bg => paras.entry(i).or_default().push((r, e)),
            _ => whole.entry(i).or_default().push(e),
        }
    }
    let video_of: HashMap<usize, &VideoItem> = videos.iter().filter_map(|v| owner.get(&v.spid).map(|i| (*i, v))).collect();
    // Upper bound of the layers below: one per animated object (plus one per animated
    // paragraph group), one per run of static objects before it, and the trailing run.
    let mut planned = 0usize;
    let mut run = true; // the background starts the first static run
    for i in 0..items.len() {
        let animated = whole.contains_key(&i) || paras.contains_key(&i) || video_of.contains_key(&i);
        if !animated {
            run = true;
            continue;
        }
        planned += usize::from(run) + 1;
        run = false;
        if let Some(list) = paras.get(&i) {
            let mut ranges: Vec<(u32, u32)> = list.iter().map(|(r, _)| *r).collect();
            ranges.sort_unstable();
            ranges.dedup();
            planned += ranges.len();
        }
    }
    planned += usize::from(run);
    if planned > MAX_LAYERS {
        let objects = items.iter().enumerate().filter(|(i, _)| whole.contains_key(i) || paras.contains_key(i) || video_of.contains_key(i)).count();
        bail!("{objects} animated objects need {planned} layers, more than EVJ can animate ({MAX_LAYERS})");
    }
    let starts: HashMap<u32, f64> = tl.media.iter().map(|m| (m.spid, m.start)).collect();
    let dev = ctx.device();
    let mut layers: Vec<LayerSpec> = Vec::new();
    let mut sprites: Vec<Pixmap> = Vec::new();
    let full = [0.0, 0.0, size.0, size.1];
    let mut stat = Pixmap::new(w, h).expect("slide size");
    ctx.background(&mut stat);
    let mut dirty = true;
    let flush = |stat: &mut Pixmap, dirty: &mut bool, layers: &mut Vec<LayerSpec>, sprites: &mut Vec<Pixmap>| {
        if !*dirty {
            return;
        }
        let pm = std::mem::replace(stat, Pixmap::new(w, h).expect("slide size"));
        let (x, y, sp) = if layers.is_empty() { (0, 0, pm) } else { crop(pm) };
        if sp.width() > 1 || sp.height() > 1 || layers.is_empty() {
            layers.push(LayerSpec { image: format!("layer{:03}.png", layers.len()), x, y, anchor: full, tracks: vec![], video: None });
            sprites.push(sp);
        }
        *dirty = false;
    };
    for (i, it) in items.iter().enumerate() {
        let animated = whole.contains_key(&i) || paras.contains_key(&i) || video_of.contains_key(&i);
        if !animated {
            ctx.draw_item(&mut stat, it, &Opts::all());
            dirty = true;
            continue;
        }
        flush(&mut stat, &mut dirty, &mut layers, &mut sprites);
        let anchor = ctx.item_box(it).map_or(full, |(x, ts)| aabb(dev.pre_concat(ts), (0.0, 0.0, x.w, x.h)));
        let whole_track = whole.get(&i).map(|e| convert(e, anchor, size));
        let push = |opts: Opts, anchor: [f64; 4], tracks: Vec<Track>, video: Option<VideoSpec>, layers: &mut Vec<LayerSpec>, sprites: &mut Vec<Pixmap>| {
            let Some(mut pm) = Pixmap::new(w, h) else { return };
            ctx.draw_item(&mut pm, it, &opts);
            let (x, y, sp) = crop(pm);
            layers.push(LayerSpec { image: format!("layer{:03}.png", layers.len()), x, y, anchor, tracks, video });
            sprites.push(sp);
        };
        let video = video_of.get(&i).map(|v| VideoSpec { file: v.file.clone(), start: starts.get(&v.spid).copied().unwrap_or(tl.transition.as_ref().map_or(0.0, |t| t.dur)), duration: v.duration, rect: anchor });
        match paras.get(&i) {
            Some(list) => {
                let text = ctx.item_text(it);
                let n = text.as_ref().map_or(0, |t| t.laid.paras.len());
                // Group effects by paragraph range.
                let mut groups: Vec<((u32, u32), Vec<&Effect>)> = Vec::new();
                for (r, e) in list {
                    match groups.iter_mut().find(|(g, _)| g == r) {
                        Some((_, v)) => v.push(e),
                        None => groups.push((*r, vec![e])),
                    }
                }
                let animated_paras: Vec<usize> = groups.iter().flat_map(|((a, b), _)| (*a as usize)..=(*b as usize)).collect();
                let rest: Vec<usize> = (0..n).filter(|p| !animated_paras.contains(p)).collect();
                push(Opts { paras: Some(rest), ..Default::default() }, anchor, whole_track.iter().cloned().collect(), video, &mut layers, &mut sprites);
                for ((a, b), effects) in groups {
                    let ps: Vec<usize> = (a as usize..=b as usize).filter(|p| *p < n).collect();
                    // The paragraph's line box on the slide.
                    let pa = text
                        .as_ref()
                        .and_then(|t| {
                            let bs: Vec<_> = ps.iter().filter_map(|p| t.laid.paras.get(*p)).map(|p| p.bounds()).collect();
                            let x0 = bs.iter().map(|b| b.0).fold(f64::INFINITY, f64::min);
                            let y0 = bs.iter().map(|b| b.1).fold(f64::INFINITY, f64::min);
                            let x1 = bs.iter().map(|b| b.2).fold(f64::NEG_INFINITY, f64::max);
                            let y1 = bs.iter().map(|b| b.3).fold(f64::NEG_INFINITY, f64::max);
                            (x1 > x0 && y1 > y0).then(|| aabb(dev.pre_concat(t.ts), (x0, y0, x1, y1)))
                        })
                        .unwrap_or(anchor);
                    let mut tracks: Vec<Track> = whole_track.iter().cloned().collect();
                    tracks.push(convert(&effects, pa, size));
                    push(Opts { paras: Some(ps), no_body: true, ..Default::default() }, pa, tracks, None, &mut layers, &mut sprites);
                }
            }
            None => push(Opts::all(), anchor, whole_track.into_iter().collect(), video, &mut layers, &mut sprites),
        }
    }
    flush(&mut stat, &mut dirty, &mut layers, &mut sprites);
    let video_end = layers.iter().filter_map(|l| l.video.as_ref()).map(|v| v.start + v.duration).fold(0.0, f64::max);
    let duration = tl.last.max(video_end) + 0.3;
    let transition = tl.transition.as_ref().filter(|t| t.dur > 0.0).map(|t| TransitionSpec { kind: t.kind, dir: t.dir, dur: t.dur, from: has_from.then(|| "from.png".to_string()) });
    debug_assert!(layers.len() <= planned, "layer plan {planned} < {}", layers.len());
    Ok(Built { manifest: Manifest { format: super::package::FORMAT, width: w, height: h, fps, duration, steps: tl.steps.clone(), transition, layers }, sprites })
}
