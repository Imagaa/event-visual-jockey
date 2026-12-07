//! `p:timing` → a flat timeline in seconds: clicks become pauses (EVJ steps), every effect
//! gets absolute begin times, transitions come first. Mirrors what the PowerPoint path's
//! `Timeline` does through COM, but from the XML (PowerPoint pre-computes the offsets there).
use crate::xml::{self, N};
use serde::{Deserialize, Serialize};

/// Effects whose motion we reproduce; other entrance / exit effects fall back to a fade.
pub const SUPPORTED: &[i64] = &[1, 2, 10, 22, 23, 42, 47, 53];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Class {
    Entr,
    Exit,
    Emph,
    Path,
    Media,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub spid: u32,
    /// Paragraph range (inclusive) of a text build.
    pub paras: Option<(u32, u32)>,
    /// The shape's background only (`p:bg`).
    pub bg: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Attr {
    X,
    Y,
    W,
    H,
    Opacity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timing {
    pub t0: f64,
    /// One cycle.
    pub dur: f64,
    pub repeat: f64,
    pub auto_rev: bool,
    pub accel: f64,
    pub decel: f64,
    /// Keeps its end value (fill="hold"/"freeze").
    pub hold: bool,
}

impl Timing {
    pub fn end(&self) -> f64 {
        self.t0 + self.dur * self.repeat * if self.auto_rev { 2.0 } else { 1.0 }
    }

    /// Progress 0..1 at `t` (eased), None before the start / after the end without hold.
    pub fn progress(&self, t: f64) -> Option<f64> {
        if t < self.t0 {
            return None;
        }
        if self.dur <= 0.0 {
            return Some(1.0);
        }
        let end = self.end();
        if t >= end {
            if !self.hold {
                return None;
            }
            return Some(if self.auto_rev { 0.0 } else { 1.0 });
        }
        let cycle = if self.auto_rev { self.dur * 2.0 } else { self.dur };
        let local = (t - self.t0) % cycle;
        let mut p = (local / self.dur).min(2.0);
        if self.auto_rev && p > 1.0 {
            p = 2.0 - p;
        }
        Some(ease(p.clamp(0.0, 1.0), self.accel, self.decel))
    }
}

/// SMIL accelerate / decelerate.
pub fn ease(p: f64, a: f64, d: f64) -> f64 {
    let (a, d) = (a.clamp(0.0, 1.0), d.clamp(0.0, 1.0));
    if a + d <= 0.0 || a + d > 1.0 + 1e-9 {
        return p;
    }
    let r = 1.0 / (1.0 - a / 2.0 - d / 2.0);
    if p < a {
        r * p * p / (2.0 * a)
    } else if p <= 1.0 - d {
        r * (p - a / 2.0)
    } else {
        1.0 - r * (1.0 - p) * (1.0 - p) / (2.0 * d)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Num(f64),
    Formula(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Behavior {
    Set { at: f64, visible: bool },
    Fade { timing: Timing, entering: bool },
    Wipe { timing: Timing, dir: Dir, entering: bool },
    Anim { timing: Timing, attr: Attr, keys: Vec<(f64, Value)> },
    Scale { timing: Timing, from: (f64, f64), to: (f64, f64) },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub target: Target,
    pub class: Class,
    pub preset: i64,
    pub subtype: i64,
    pub start: f64,
    pub end: f64,
    pub behaviors: Vec<Behavior>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransKind {
    Fade,
    FadeThroughBlack,
    Push,
    Wipe,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransKind,
    /// Direction the new slide moves (push) / the edge moves (wipe).
    pub dir: Dir,
    pub dur: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaPlay {
    pub spid: u32,
    pub start: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub transition: Option<Transition>,
    /// Start of every click step; step 0 = the slide appears.
    pub steps: Vec<f64>,
    /// Last effect end (seconds), without the tail.
    pub last: f64,
    pub effects: Vec<Effect>,
    pub media: Vec<MediaPlay>,
}

impl Timeline {
    pub fn animated(&self) -> bool {
        self.transition.as_ref().is_some_and(|t| t.dur > 0.0) || !self.effects.is_empty() || !self.media.is_empty()
    }
}

fn ms(v: Option<&str>) -> Option<f64> {
    let v = v?;
    if v == "indefinite" {
        return None;
    }
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).map(|x| (x / 1000.0).clamp(0.0, 3600.0))
}

/// The first `cond delay` of a cTn (seconds); indefinite / missing = 0.
fn delay_of(ctn: N) -> f64 {
    xml::child(ctn, "stCondLst").and_then(|l| xml::children(l, "cond").find_map(|c| ms(xml::attr(c, "delay")))).unwrap_or(0.0)
}

fn waits_for_click(ctn: N) -> bool {
    let Some(l) = xml::child(ctn, "stCondLst") else { return false };
    let conds: Vec<N> = xml::children(l, "cond").collect();
    let indefinite = conds.iter().any(|c| xml::attr(*c, "delay") == Some("indefinite") && xml::attr(*c, "evt").is_none());
    let auto = conds.iter().any(|c| xml::attr(*c, "evt") == Some("onBegin") || (xml::attr(*c, "evt").is_none() && ms(xml::attr(*c, "delay")).is_some()));
    indefinite && !auto
}

fn timing_of(ctn: N, start: f64) -> Timing {
    let rep = match xml::attr(ctn, "repeatCount") {
        Some("indefinite") => 1.0,
        Some(v) => v.parse::<f64>().ok().filter(|x| x.is_finite()).map_or(1.0, |x| (x / 1000.0).clamp(0.001, 100.0)),
        None => 1.0,
    };
    let fill = xml::attr(ctn, "fill");
    Timing {
        t0: start + delay_of(ctn),
        dur: ms(xml::attr(ctn, "dur")).unwrap_or(0.0),
        repeat: rep,
        auto_rev: xml::boola(ctn, "autoRev").unwrap_or(false),
        accel: xml::pcta(ctn, "accel").unwrap_or(0.0),
        decel: xml::pcta(ctn, "decel").unwrap_or(0.0),
        hold: !matches!(fill, Some("remove")),
    }
}

fn target_of(bhvr: N) -> Option<Target> {
    let sp = xml::path(bhvr, &["tgtEl", "spTgt"])?;
    let spid = xml::attr(sp, "spid")?.parse().ok()?;
    let paras = xml::path(sp, &["txEl", "pRg"]).and_then(|r| Some((xml::i64a(r, "st")?.clamp(0, 100_000) as u32, xml::i64a(r, "end")?.clamp(0, 100_000) as u32)));
    Some(Target { spid, paras, bg: xml::child(sp, "bg").is_some() })
}

fn value_of(v: N) -> Option<Value> {
    let c = xml::kids(v).into_iter().next()?;
    let s = xml::attr(c, "val")?;
    match xml::name(c) {
        "fltVal" | "intVal" => s.parse().ok().filter(|x: &f64| x.is_finite()).map(Value::Num),
        "strVal" => Some(match s.trim().parse::<f64>() {
            Ok(x) if x.is_finite() => Value::Num(x),
            _ => Value::Formula(s.to_string()),
        }),
        _ => None,
    }
}

fn attr_names(bhvr: N) -> Vec<String> {
    xml::child(bhvr, "attrNameLst").map(|l| xml::children(l, "attrName").filter_map(|a| a.text().map(|t| t.trim().to_string())).collect()).unwrap_or_default()
}

fn filter_dir(f: &str) -> Option<Dir> {
    let f = f.trim();
    let inner = f.strip_prefix("wipe(")?.strip_suffix(')')?;
    Some(match inner {
        "up" => Dir::Up,
        "down" => Dir::Down,
        "left" => Dir::Left,
        _ => Dir::Right,
    })
}

/// Behaviours of one effect; their target (first found).
fn behaviors(effect_ctn: N, start: f64) -> (Vec<Behavior>, Option<Target>, f64, Vec<String>) {
    let mut out = Vec::new();
    let mut target = None;
    let mut end = start;
    let mut cmds = Vec::new();
    let Some(list) = xml::child(effect_ctn, "childTnLst") else { return (out, None, end, cmds) };
    let effect_accel = (xml::pcta(effect_ctn, "accel").unwrap_or(0.0), xml::pcta(effect_ctn, "decel").unwrap_or(0.0));
    for b in xml::kids(list) {
        let Some(bh) = xml::child(b, "cBhvr").or_else(|| xml::child(b, "cMediaNode")) else { continue };
        let Some(ctn) = xml::child(bh, "cTn") else { continue };
        let mut tm = timing_of(ctn, start);
        if tm.accel == 0.0 && tm.decel == 0.0 {
            (tm.accel, tm.decel) = effect_accel;
        }
        end = end.max(tm.end());
        if target.is_none() {
            target = target_of(bh);
        }
        let attrs = attr_names(bh);
        match xml::name(b) {
            "set" => {
                if attrs.iter().any(|a| a == "style.visibility") {
                    let v = xml::path(b, &["to", "strVal"]).and_then(|s| xml::attr(s, "val")).unwrap_or("visible");
                    out.push(Behavior::Set { at: tm.t0, visible: v != "hidden" });
                }
            }
            "animEffect" => {
                let entering = xml::attr(b, "transition") != Some("out");
                let filter = xml::attr(b, "filter").unwrap_or("fade");
                match filter_dir(filter) {
                    Some(dir) => out.push(Behavior::Wipe { timing: tm, dir, entering }),
                    None => out.push(Behavior::Fade { timing: tm, entering }),
                }
            }
            "anim" => {
                let attr = match attrs.first().map(String::as_str) {
                    Some("ppt_x") => Attr::X,
                    Some("ppt_y") => Attr::Y,
                    Some("ppt_w") => Attr::W,
                    Some("ppt_h") => Attr::H,
                    Some("style.opacity") => Attr::Opacity,
                    _ => continue,
                };
                let mut keys: Vec<(f64, Value)> = xml::child(b, "tavLst")
                    .map(|l| xml::children(l, "tav").filter_map(|t| Some((xml::pcta(t, "tm").unwrap_or(0.0).clamp(0.0, 1.0), value_of(xml::child(t, "val")?)?))).collect())
                    .unwrap_or_default();
                if keys.is_empty() {
                    let base = match attr {
                        Attr::X => "#ppt_x",
                        Attr::Y => "#ppt_y",
                        Attr::W => "#ppt_w",
                        Attr::H => "#ppt_h",
                        Attr::Opacity => "1",
                    };
                    let v = |k: &str| xml::attr(b, k).map(|s| s.parse::<f64>().map(Value::Num).unwrap_or_else(|_| Value::Formula(s.to_string())));
                    let from = v("from").unwrap_or(Value::Formula(base.to_string()));
                    let to = v("to").or_else(|| v("by").map(|by| match by {
                        Value::Num(n) => Value::Formula(format!("{base}+{n}")),
                        Value::Formula(f) => Value::Formula(format!("{base}+({f})")),
                    }));
                    if let Some(to) = to {
                        keys = vec![(0.0, from), (1.0, to)];
                    }
                }
                keys.sort_by(|a, b| a.0.total_cmp(&b.0));
                if keys.len() >= 2 {
                    out.push(Behavior::Anim { timing: tm, attr, keys });
                }
            }
            "animScale" => {
                let pt = |k: &str| xml::child(b, k).map(|p| (xml::pcta(p, "x").unwrap_or(1.0), xml::pcta(p, "y").unwrap_or(1.0)));
                let from = pt("from").unwrap_or((1.0, 1.0));
                let to = pt("to").or_else(|| pt("by").map(|(x, y)| (from.0 * x, from.1 * y))).unwrap_or(from);
                out.push(Behavior::Scale { timing: tm, from, to });
            }
            "cmd" => {
                if let Some(c) = xml::attr(b, "cmd") {
                    cmds.push(c.to_string());
                }
            }
            _ => {}
        }
    }
    (out, target, end, cmds)
}

/// Default transition speeds (seconds).
fn speed(s: Option<&str>) -> f64 {
    match s {
        Some("slow") => 1.0,
        Some("med") => 0.75,
        _ => 0.5,
    }
}

pub fn parse_transition(slide: N) -> Option<Transition> {
    let tr = xml::child(slide, "transition")?;
    let dur = tr.attributes().find(|a| a.name() == "dur").and_then(|a| a.value().parse::<f64>().ok()).map(|v| v / 1000.0).unwrap_or_else(|| speed(xml::attr(tr, "spd"))).clamp(0.0, 60.0);
    let kind_el = xml::kids(tr).into_iter().find(|c| !matches!(xml::name(*c), "sndAc" | "extLst"));
    let Some(k) = kind_el else {
        return None;
    };
    let dir = |d: Option<&str>| match d {
        Some("u") => Dir::Up,
        Some("d") => Dir::Down,
        Some("r") => Dir::Right,
        _ => Dir::Left,
    };
    let (kind, d) = match xml::name(k) {
        "fade" if xml::boola(k, "thruBlk").unwrap_or(false) => (TransKind::FadeThroughBlack, Dir::Left),
        "fade" => (TransKind::Fade, Dir::Left),
        "push" => (TransKind::Push, dir(xml::attr(k, "dir"))),
        "wipe" => (TransKind::Wipe, dir(xml::attr(k, "dir"))),
        "cut" => (TransKind::Cut, Dir::Left),
        _ => (TransKind::Fade, Dir::Left),
    };
    if kind == TransKind::Cut {
        return Some(Transition { kind, dir: d, dur: 0.0 });
    }
    Some(Transition { kind, dir: d, dur })
}

/// Parses a slide's transition and main (and interactive) sequences.
pub fn parse(slide: N) -> Timeline {
    let mut tl = Timeline { transition: parse_transition(slide), steps: vec![0.0], ..Default::default() };
    let start0 = tl.transition.as_ref().map_or(0.0, |t| t.dur);
    let mut prev_end = start0;
    tl.last = start0;
    let Some(root) = xml::path(slide, &["timing", "tnLst"]) else { return tl };
    // tmRoot → sequences.
    let seqs: Vec<N> = root.descendants().filter(|d| d.is_element() && d.tag_name().name() == "seq").collect();
    let mut groups: Vec<N> = Vec::new();
    for want in ["mainSeq", "interactiveSeq"] {
        for s in &seqs {
            if xml::child(*s, "cTn").and_then(|c| xml::attr(c, "nodeType")) == Some(want) {
                if let Some(list) = xml::path(*s, &["cTn", "childTnLst"]) {
                    groups.extend(xml::children(list, "par"));
                }
            }
        }
    }
    for (gi, g) in groups.iter().take(2000).enumerate() {
        let Some(gctn) = xml::child(*g, "cTn") else { continue };
        let click = gi > 0 || waits_for_click(gctn);
        if click {
            tl.steps.push(prev_end);
        }
        let group_start = prev_end + if click { 0.0 } else { delay_of(gctn) };
        let mut group_end = group_start;
        let Some(subs) = xml::child(gctn, "childTnLst") else { continue };
        for sub in xml::children(subs, "par") {
            let Some(sctn) = xml::child(sub, "cTn") else { continue };
            let sub_start = group_start + delay_of(sctn);
            group_end = group_end.max(sub_start);
            let Some(effs) = xml::child(sctn, "childTnLst") else { continue };
            for e in xml::children(effs, "par") {
                let Some(ectn) = xml::child(e, "cTn") else { continue };
                let start = sub_start + delay_of(ectn);
                let (bs, target, end, cmds) = behaviors(ectn, start);
                let end = end.max(start + ms(xml::attr(ectn, "dur")).unwrap_or(0.0));
                group_end = group_end.max(end);
                let class = match xml::attr(ectn, "presetClass") {
                    Some("entr") => Class::Entr,
                    Some("exit") => Class::Exit,
                    Some("emph") => Class::Emph,
                    Some("path") => Class::Path,
                    Some("mediacall") => Class::Media,
                    _ => Class::Other,
                };
                let Some(target) = target else { continue };
                if class == Class::Media || cmds.iter().any(|c| c.starts_with("playFrom") || c == "play" || c.starts_with("togglePause")) {
                    if cmds.iter().any(|c| c.starts_with("playFrom") || c == "play" || c.starts_with("togglePause")) {
                        tl.media.push(MediaPlay { spid: target.spid, start });
                    }
                    continue;
                }
                let preset = xml::i64a(ectn, "presetID").unwrap_or(0);
                let subtype = xml::i64a(ectn, "presetSubtype").unwrap_or(0);
                let mut behaviors = bs;
                if matches!(class, Class::Entr | Class::Exit) && !SUPPORTED.contains(&preset) {
                    // Fallback: a fade over the effect's length.
                    let dur = (end - start).max(0.25);
                    let timing = Timing { t0: start, dur, repeat: 1.0, auto_rev: false, accel: 0.0, decel: 0.0, hold: true };
                    let entering = class == Class::Entr;
                    behaviors = if entering {
                        vec![Behavior::Set { at: start, visible: true }, Behavior::Fade { timing, entering }]
                    } else {
                        vec![Behavior::Fade { timing: timing.clone(), entering }, Behavior::Set { at: start + dur, visible: false }]
                    };
                } else if matches!(class, Class::Emph | Class::Path | Class::Other) {
                    behaviors.clear();
                }
                tl.effects.push(Effect { target, class, preset, subtype, start, end, behaviors });
            }
        }
        prev_end = prev_end.max(group_end);
    }
    // A slide's timeline is at most an hour (hostile repeat counts / delays).
    tl.last = prev_end.min(3600.0);
    tl.steps.retain(|s| *s <= 3600.0);
    tl
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

    fn set(id: u32, spid: u32) -> String {
        format!(r#"<p:set><p:cBhvr><p:cTn id="{id}" dur="1" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set>"#)
    }

    fn fade(id: u32, spid: u32, dur: u32) -> String {
        format!(r#"<p:animEffect transition="in" filter="fade"><p:cBhvr><p:cTn id="{id}" dur="{dur}"/><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl></p:cBhvr></p:animEffect>"#)
    }

    fn effect(preset: u32, node: &str, delay: u32, inner: String) -> String {
        format!(r#"<p:par><p:cTn id="9" presetID="{preset}" presetClass="entr" presetSubtype="0" fill="hold" nodeType="{node}"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst><p:childTnLst>{inner}</p:childTnLst></p:cTn></p:par>"#)
    }

    fn group(click: bool, subs: &[(u32, String)]) -> String {
        let cond = if click { r#"<p:cond delay="indefinite"/>"# } else { r#"<p:cond delay="indefinite"/><p:cond evt="onBegin" delay="0"><p:tn val="2"/></p:cond>"# };
        let s: String = subs.iter().map(|(d, e)| format!(r#"<p:par><p:cTn id="5" fill="hold"><p:stCondLst><p:cond delay="{d}"/></p:stCondLst><p:childTnLst>{e}</p:childTnLst></p:cTn></p:par>"#)).collect();
        format!(r#"<p:par><p:cTn id="4" fill="hold"><p:stCondLst>{cond}</p:stCondLst><p:childTnLst>{s}</p:childTnLst></p:cTn></p:par>"#)
    }

    fn slide(groups: &[String], transition: &str) -> String {
        format!(
            r#"<p:sld {NS}><p:cSld/>{transition}<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>{}</p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing></p:sld>"#,
            groups.concat()
        )
    }

    fn parse_str(x: &str) -> Timeline {
        let d = roxmltree::Document::parse(x).unwrap();
        parse(d.root_element())
    }

    #[test]
    fn clicks_with_and_after() {
        // Click 1: appear A + (with) fade B 0.5 s, then (after, +0.25 s) fade C 0.5 s. Click 2: fade D.
        let g1 = group(true, &[(0, effect(1, "clickEffect", 0, set(10, 2)) + &effect(10, "withEffect", 0, set(11, 3) + &fade(12, 3, 500))), (500, effect(10, "afterEffect", 250, set(13, 4) + &fade(14, 4, 500)))]);
        let g2 = group(true, &[(0, effect(10, "clickEffect", 0, set(15, 5) + &fade(16, 5, 1000)))]);
        let tl = parse_str(&slide(&[g1, g2], ""));
        assert_eq!(tl.steps, vec![0.0, 0.0, 1.25]);
        let starts: Vec<f64> = tl.effects.iter().map(|e| e.start).collect();
        assert_eq!(starts, vec![0.0, 0.0, 0.75, 1.25]);
        assert!((tl.last - 2.25).abs() < 1e-9);
        assert_eq!(tl.effects[1].target.spid, 3);
    }

    #[test]
    fn auto_first_group_and_transition_offset() {
        let g1 = group(false, &[(0, effect(10, "afterEffect", 0, set(10, 2) + &fade(11, 2, 500)))]);
        let g2 = group(true, &[(0, effect(1, "clickEffect", 0, set(12, 3)))]);
        let tr = r#"<p:transition spd="fast"><p:fade/></p:transition>"#;
        let tl = parse_str(&slide(&[g1, g2], tr));
        assert_eq!(tl.transition.as_ref().unwrap().kind, TransKind::Fade);
        assert_eq!(tl.steps, vec![0.0, 1.0], "auto group runs after the 0.5 s transition, no click");
        assert_eq!(tl.effects[0].start, 0.5);
    }

    #[test]
    fn unsupported_entrance_becomes_a_fade() {
        let bounce = r##"<p:anim calcmode="lin" valueType="num"><p:cBhvr><p:cTn id="20" dur="1000" fill="hold"/><p:tgtEl><p:spTgt spid="2"/></p:tgtEl><p:attrNameLst><p:attrName>ppt_y</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="#ppt_y-1"/></p:val></p:tav><p:tav tm="100000"><p:val><p:strVal val="#ppt_y"/></p:val></p:tav></p:tavLst></p:anim>"##;
        let g = group(true, &[(0, effect(26, "clickEffect", 0, set(10, 2) + bounce))]);
        let tl = parse_str(&slide(&[g], ""));
        let e = &tl.effects[0];
        assert!(matches!(e.behaviors[1], Behavior::Fade { entering: true, .. }));
        assert_eq!(e.behaviors.len(), 2);
    }

    #[test]
    fn paragraph_targets_and_fly_in_keys() {
        let fly = r##"<p:anim calcmode="lin" valueType="num"><p:cBhvr additive="base"><p:cTn id="7" dur="500" fill="hold"/><p:tgtEl><p:spTgt spid="3"><p:txEl><p:pRg st="2" end="2"/></p:txEl></p:spTgt></p:tgtEl><p:attrNameLst><p:attrName>ppt_y</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="1+#ppt_h/2"/></p:val></p:tav><p:tav tm="100000"><p:val><p:strVal val="#ppt_y"/></p:val></p:tav></p:tavLst></p:anim>"##;
        let g = group(true, &[(0, effect(2, "clickEffect", 0, fly.to_string()))]);
        let tl = parse_str(&slide(&[g], ""));
        let e = &tl.effects[0];
        assert_eq!(e.target.paras, Some((2, 2)));
        match &e.behaviors[0] {
            Behavior::Anim { attr, keys, .. } => {
                assert_eq!(*attr, Attr::Y);
                assert_eq!(keys[0].1, Value::Formula("1+#ppt_h/2".into()));
            }
            b => panic!("{b:?}"),
        }
    }

    #[test]
    fn transitions() {
        let p = |x: &str| {
            let s = format!(r#"<p:sld {NS} xmlns:p14="urn:p14">{x}</p:sld>"#);
            let d = roxmltree::Document::parse(&s).unwrap();
            parse_transition(d.root_element())
        };
        let t = p(r#"<p:transition spd="slow" p14:dur="2000"><p:push dir="u"/></p:transition>"#).unwrap();
        assert_eq!((t.kind, t.dir, t.dur), (TransKind::Push, Dir::Up, 2.0));
        let t = p(r#"<p:transition spd="med"><p:wipe/></p:transition>"#).unwrap();
        assert_eq!((t.kind, t.dur), (TransKind::Wipe, 0.75));
        assert_eq!(p(r#"<p:transition><p:fade thruBlk="1"/></p:transition>"#).unwrap().kind, TransKind::FadeThroughBlack);
        assert_eq!(p(r#"<p:transition><p:randomBar/></p:transition>"#).unwrap().kind, TransKind::Fade);
        assert!(p("").is_none());
    }

    #[test]
    fn easing_and_repeat() {
        assert!((ease(0.5, 0.0, 0.0) - 0.5).abs() < 1e-12);
        assert!(ease(0.25, 0.0, 1.0) > 0.25, "decelerate starts fast");
        assert!((ease(1.0, 0.3, 0.3) - 1.0).abs() < 1e-9);
        let t = Timing { t0: 1.0, dur: 1.0, repeat: 2.0, auto_rev: false, accel: 0.0, decel: 0.0, hold: true };
        assert_eq!(t.progress(0.5), None);
        assert!((t.progress(1.5).unwrap() - 0.5).abs() < 1e-9);
        assert!((t.progress(2.5).unwrap() - 0.5).abs() < 1e-9, "second cycle");
        assert_eq!(t.progress(5.0), Some(1.0), "held");
    }

    #[test]
    fn junk_timing_does_not_panic() {
        for x in [r#"<p:sld xmlns:p="urn:p"><p:timing/></p:sld>"#, r#"<p:sld xmlns:p="urn:p"><p:timing><p:tnLst><p:par><p:cTn><p:childTnLst><p:seq><p:cTn nodeType="mainSeq"><p:childTnLst><p:par/><p:par><p:cTn dur="x"/></p:par></p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing></p:sld>"#] {
            let _ = parse_str(x);
        }
    }
}
