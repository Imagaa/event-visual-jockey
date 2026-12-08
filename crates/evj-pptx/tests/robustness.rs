//! Broken, truncated and hostile files: imports end in a clean error or a degraded deck —
//! never a panic, hang or unbounded allocation.
mod common;
use common::{fixture, opts, out_dir};
use evj_pptx::import::{Options, import};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

type Outcome = (anyhow::Result<evj_core::slides::SlideDeck>, Duration);

fn run(bytes: &[u8], tag: &str, o: &Options) -> Outcome {
    let dir = out_dir(tag);
    let input = dir.join("input.pptx");
    std::fs::write(&input, bytes).unwrap();
    let t = Instant::now();
    let r = import(&input, &dir.join("out"), o);
    (r, t.elapsed())
}

/// Rebuilds a fixture with some parts replaced (`None` = removed) or added.
type Edit<'a> = &'a dyn Fn(&str, Vec<u8>) -> Option<Vec<u8>>;

fn rezip(name: &str, edit: Edit, extra: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut src = zip::ZipArchive::new(std::fs::File::open(fixture(name)).unwrap()).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for i in 0..src.len() {
        let mut f = src.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        if let Some(d) = edit(&name, data) {
            out.start_file(name, o).unwrap();
            out.write_all(&d).unwrap();
        }
    }
    for (n, d) in extra {
        out.start_file(*n, o).unwrap();
        out.write_all(d).unwrap();
    }
    out.finish().unwrap().into_inner()
}

#[test]
fn not_presentations_are_clear_errors() {
    let o = opts(160, 90);
    let (r, _) = run(b"definitely not a zip", "junk", &o);
    assert!(format!("{:#}", r.unwrap_err()).contains("not a PowerPoint file"));
    let empty = zip::ZipWriter::new(std::io::Cursor::new(Vec::new())).finish().unwrap().into_inner();
    let (r, _) = run(&empty, "empty-zip", &o);
    assert!(r.is_err());
    let no_pres = rezip("text.pptx", &|n, d| (n != "ppt/presentation.xml").then_some(d), &[]);
    let (r, _) = run(&no_pres, "no-pres", &o);
    assert!(r.is_err());
    let no_slides = rezip("text.pptx", &|n, d| (!n.starts_with("ppt/slides/")).then_some(d), &[]);
    let (r, _) = run(&no_slides, "no-slides", &o);
    assert!(format!("{:#}", r.unwrap_err()).contains("no slides"));
}

#[test]
fn truncated_files_fail_cleanly() {
    let o = opts(160, 90);
    for name in ["text.pptx", "anim.pptx", "images.pptx"] {
        let b = std::fs::read(fixture(name)).unwrap();
        for frac in [0.02, 0.3, 0.6, 0.9, 0.999] {
            let cut = ((b.len() as f64 * frac) as usize).max(1);
            let (r, t) = run(&b[..cut], &format!("cut-{name}-{frac}"), &o);
            assert!(r.is_err(), "{name} cut at {frac}: zip directory gone");
            assert!(t < Duration::from_secs(20));
        }
    }
}

#[test]
fn random_corruption_never_panics() {
    let o = opts(160, 90);
    let mut seed: u64 = 0x5EED_1234;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let names = ["text.pptx", "shapes.pptx", "anim.pptx", "tables.pptx", "images.pptx", "misc.pptx"];
    let mut ok = 0;
    for round in 0..24 {
        let name = names[round % names.len()];
        // Corrupt the uncompressed XML (where parsers live), not the zip CRCs: one part per
        // round (every other round a slide, else any part, presentation.xml included).
        let flips = 3 + (next() % 40) as usize;
        let pick = next();
        let parts: Vec<String> = {
            let z = zip::ZipArchive::new(std::fs::File::open(fixture(name)).unwrap()).unwrap();
            z.file_names().filter_map(|n| n.ok().map(|n| n.to_string())).filter(|n| n.ends_with(".xml") && (round % 2 == 1 || n.starts_with("ppt/slides/slide"))).collect()
        };
        let victim = parts[(pick % parts.len() as u64) as usize].clone();
        let bytes = rezip(
            name,
            &|n, mut d| {
                if n == victim && !d.is_empty() {
                    let mut s = (n.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ round as u64;
                    for _ in 0..flips {
                        s ^= s << 13;
                        s ^= s >> 7;
                        s ^= s << 17;
                        let i = (s % d.len() as u64) as usize;
                        d[i] = b"<>/\"=0x& "[(s >> 32) as usize % 9];
                    }
                }
                Some(d)
            },
            &[],
        );
        let (r, t) = run(&bytes, &format!("fuzz-{round}"), &o);
        ok += r.is_ok() as usize;
        assert!(t < Duration::from_secs(30), "round {round} took {t:?}");
    }
    assert!(ok > 0, "some corrupted decks still import (damaged slides drop out)");
}

#[test]
fn hostile_xml_degrades_gracefully() {
    let o = opts(160, 90);
    let ns = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    // Slide 1: thousands of nested groups. Slide 2: broken XML. Slide 3: an absurd shape list,
    // giant coordinates, timing with huge repeats. Slide 4: an entity-expansion attempt.
    let mut nested = String::new();
    for _ in 0..3000 {
        nested.push_str(r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="9" name="g"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="100" cy="100"/><a:chOff x="0" y="0"/><a:chExt cx="100" cy="100"/></a:xfrm></p:grpSpPr>"#);
    }
    nested.push_str(r#"<p:sp><p:nvSpPr><p:cNvPr id="10" name="s"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:prstGeom prst="rect"/></p:spPr></p:sp>"#);
    for _ in 0..3000 {
        nested.push_str("</p:grpSp>");
    }
    let slide = |tree: &str, extra: &str| format!(r#"<?xml version="1.0"?><p:sld {ns}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{tree}</p:spTree></p:cSld>{extra}</p:sld>"#).into_bytes();
    let mut many = String::new();
    for i in 0..3000 {
        many.push_str(&format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="s"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm rot="99999999999"><a:off x="-99999999999999" y="1e300"/><a:ext cx="99999999999999" cy="-5"/></a:xfrm><a:prstGeom prst="star32"><a:avLst><a:gd name="adj" fmla="val 99999999"/></a:avLst></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:rPr sz="999999999"/><a:t>x</a:t></a:r></a:p></p:txBody></p:sp>"#, i + 2));
    }
    let timing = r#"<p:timing><p:tnLst><p:par><p:cTn id="1" nodeType="tmRoot"><p:childTnLst><p:seq><p:cTn id="2" nodeType="mainSeq"><p:childTnLst><p:par><p:cTn id="3"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="4"><p:childTnLst><p:par><p:cTn id="5" presetID="10" presetClass="entr" repeatCount="999999999" dur="99999999"><p:childTnLst><p:animEffect transition="in" filter="fade"><p:cBhvr><p:cTn id="6" dur="99999999" repeatCount="9999999"/><p:tgtEl><p:spTgt spid="2"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#;
    let bomb = br#"<?xml version="1.0"?><!DOCTYPE l [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">]><p:sld>&b;</p:sld>"#.to_vec();
    let s1 = slide(&nested, "");
    let s3 = slide(&many, timing);
    let bytes = rezip(
        "text.pptx",
        &|n, d| {
            Some(match n {
                "ppt/slides/slide1.xml" => s1.clone(),
                "ppt/slides/slide2.xml" => b"<p:sld><unclosed".to_vec(),
                "ppt/slides/slide3.xml" => s3.clone(),
                "ppt/slides/slide4.xml" => bomb.clone(),
                _ => d,
            })
        },
        &[],
    );
    let (r, t) = run(&bytes, "hostile", &o);
    let d = r.unwrap();
    assert_eq!(d.slides.len(), 5, "the two unreadable slides drop out, the others import");
    assert!(d.slides.iter().all(|s| s.end <= 3600.5), "timelines are capped");
    assert!(t < Duration::from_secs(60), "took {t:?}");
}

#[test]
fn zip_bombs_are_capped() {
    // A 100 MB slide part compresses to a few hundred KB: over the XML limit, so it is skipped.
    let big: Vec<u8> = std::iter::repeat_n(b' ', 100 << 20).collect();
    let bytes = rezip("text.pptx", &|n, d| Some(if n == "ppt/slides/slide2.xml" { big.clone() } else { d }), &[]);
    assert!(bytes.len() < 2 << 20);
    let (r, _) = run(&bytes, "bomb-xml", &opts(160, 90));
    assert_eq!(r.unwrap().slides.len(), 6);
    // Pictures beyond the media limit are left out, not decoded.
    let mut o = opts(160, 90);
    o.limits.max_media_bytes = 1 << 20;
    let zeros = vec![0u8; 8 << 20];
    let bytes = rezip("images.pptx", &|n, d| Some(if n.starts_with("ppt/media/image") { zeros.clone() } else { d }), &[]);
    let (r, _) = run(&bytes, "bomb-media", &o);
    assert_eq!(r.unwrap().slides.len(), 2);
}

#[test]
fn time_limit_stops_long_imports() {
    let mut o = opts(160, 90);
    o.time_limit = Duration::ZERO;
    let (r, _) = run(&std::fs::read(fixture("text.pptx")).unwrap(), "time", &o);
    assert!(format!("{:#}", r.unwrap_err()).contains("took too long"));
}

const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

/// A slide with `n` small shapes; every other one appears on its own click.
fn many_animated_objects(n: u32) -> Vec<u8> {
    let mut tree = String::new();
    let mut clicks = String::new();
    let mut id = 100;
    for i in 0..n {
        let spid = i + 2;
        let (x, y) = ((i % 40) as i64 * 300_000, (i / 40) as i64 * 300_000);
        tree.push_str(&format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{spid}" name="s{spid}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="200000" cy="200000"/></a:xfrm><a:prstGeom prst="rect"/><a:solidFill><a:srgbClr val="3366CC"/></a:solidFill></p:spPr></p:sp>"#));
        if i % 2 == 1 {
            continue;
        }
        let (a, b, c, d) = (id, id + 1, id + 2, id + 3);
        id += 4;
        clicks.push_str(&format!(r#"<p:par><p:cTn id="{a}" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="{b}" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="{c}" presetID="1" presetClass="entr" presetSubtype="0" fill="hold" nodeType="clickEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:set><p:cBhvr><p:cTn id="{d}" dur="1" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par>"#));
    }
    let timing = format!(r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>{clicks}</p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#);
    format!(r#"<?xml version="1.0"?><p:sld {NS}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{tree}</p:spTree></p:cSld>{timing}</p:sld>"#).into_bytes()
}

#[test]
fn every_written_animation_package_can_be_played() {
    let o = opts(320, 180);
    let huge = many_animated_objects(600);
    let small = many_animated_objects(20);
    let bytes = rezip(
        "text.pptx",
        &|n, d| {
            Some(match n {
                "ppt/slides/slide1.xml" => huge.clone(),
                "ppt/slides/slide2.xml" => small.clone(),
                _ => d,
            })
        },
        &[],
    );
    let (r, _) = run(&bytes, "many-layers", &o);
    let deck = r.unwrap();
    for (k, s) in deck.slides.iter().enumerate() {
        if let Some(v) = &s.video {
            evj_pptx::anim::player::Player::open(v).unwrap_or_else(|e| panic!("slide {} package does not open: {e:#}", k + 1));
        }
    }
    assert!(deck.slides[1].video.is_some(), "a modest slide keeps its animations");
    assert!(deck.slides[1].steps.len() > 1);
    let out = std::env::temp_dir().join(format!("evj-pptx-{}-many-layers", std::process::id())).join("out");
    let warnings = evj_core::slides::read_warnings(&out);
    assert!(warnings.iter().any(|w| w.contains("Slide 1")), "the operator is told about slide 1: {warnings:?}");
}

#[test]
fn a_slide_that_cannot_be_drawn_is_reported() {
    let o = opts(160, 90);
    let bytes = rezip("text.pptx", &|n, d| Some(if n == "ppt/slides/slide2.xml" { b"<p:sld><unclosed".to_vec() } else { d }), &[]);
    let (r, _) = run(&bytes, "warn-broken", &o);
    r.unwrap();
    let out = std::env::temp_dir().join(format!("evj-pptx-{}-warn-broken", std::process::id())).join("out");
    let warnings = evj_core::slides::read_warnings(&out);
    assert!(!warnings.is_empty(), "a dropped or blank slide is reported");
    // A clean import leaves no stale warnings behind.
    let (r, _) = run(&std::fs::read(fixture("text.pptx")).unwrap(), "warn-broken", &o);
    r.unwrap();
    assert!(evj_core::slides::read_warnings(&out).is_empty());
}
