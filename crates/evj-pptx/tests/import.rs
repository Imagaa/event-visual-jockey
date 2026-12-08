//! Whole-deck imports of the fixture decks: the deck.json contract, steps, notes, packages.
mod common;
use common::{fixture, opts, out_dir};
use evj_core::slides::SlideDeck;
use evj_pptx::anim::package;
use evj_pptx::anim::player::Player;
use evj_pptx::import::import;
use evj_pptx::tiny_skia::Pixmap;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn steps_close(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| close(*x, *y))
}

#[test]
fn text_deck_writes_images_notes_and_a_loadable_deck_json() {
    let out = out_dir("text");
    let d = import(&fixture("text.pptx"), &out, &opts(640, 360)).unwrap();
    assert_eq!(d.slides.len(), 7);
    assert_eq!((d.width, d.height), (640, 360));
    assert_eq!(d.slides[0].notes, "Catatan pembicara untuk slide pertama.\nBaris kedua.");
    assert_eq!(d.slides[1].notes, "Bullets: levels 0-2.");
    for s in &d.slides {
        assert!(s.video.is_none(), "no animations in this deck");
        assert_eq!(s.steps, vec![0.0]);
        let png = evj_pptx::pngio::decode(&std::fs::read(&s.image).unwrap()).unwrap();
        assert_eq!((png.width(), png.height()), (640, 360));
    }
    let back = SlideDeck::load(&out.join("deck.json")).unwrap();
    assert_eq!(back, d, "deck.json round-trips with relative paths");
    let json = std::fs::read_to_string(out.join("deck.json")).unwrap();
    assert!(json.contains("\"slide001.png\""), "paths stored relative: {json}");
}

#[test]
fn animation_deck_steps_match_the_click_structure() {
    let out = out_dir("anim");
    let d = import(&fixture("anim.pptx"), &out, &opts(480, 270)).unwrap();
    assert_eq!(d.slides.len(), 6);
    let want: [(&[f64], f64); 6] = [
        // fade 0.7 s; click: appear + fade (0.5 s) then fly in after 0.25 s (0.5 s).
        (&[0.0, 0.7], 2.25),
        // push 1 s; three clicks.
        (&[0.0, 1.0, 1.5, 2.0], 3.3),
        // wipe 0.8 s; four paragraph clicks.
        (&[0.0, 0.8, 1.3, 1.8, 2.3], 3.1),
        // vortex (→ fade) 1.5 s; auto fade in, then three clicks (spin with the 2nd).
        (&[0.0, 2.0, 4.0, 5.0], 6.3),
        // push 0.6 s only.
        (&[0.0], 0.9),
        // fade through black 1 s; one click, staggered fly-ins.
        (&[0.0, 1.0], 2.4),
    ];
    for (i, (s, (steps, end))) in d.slides.iter().zip(want).enumerate() {
        assert!(steps_close(&s.steps, steps), "slide {}: steps {:?}", i + 1, s.steps);
        assert!(close(s.end, end), "slide {}: end {}", i + 1, s.end);
        let pkg = s.video.as_ref().expect("animated slides get a package");
        assert_eq!(pkg.extension().unwrap(), "evjanim");
        let m = package::read_manifest(pkg).unwrap();
        assert!(steps_close(&m.steps, steps));
        let mut p = Player::open(pkg).unwrap();
        let mut frame = Pixmap::new(p.width(), p.height()).unwrap();
        for t in [0.0, end / 3.0, end, end + 5.0, 0.1] {
            p.render(t, &mut frame, &[]);
        }
    }
    // Transition source: slide 2 pushes slide 1's last frame away.
    let m2 = package::read_manifest(d.slides[1].video.as_ref().unwrap()).unwrap();
    assert_eq!(m2.transition.as_ref().unwrap().from.as_deref(), Some("from.png"));
    // Paragraph build: body + 4 paragraph sprites + title layer.
    let m3 = package::read_manifest(d.slides[2].video.as_ref().unwrap()).unwrap();
    assert!(m3.layers.iter().filter(|l| !l.tracks.is_empty()).count() >= 4, "{} layers", m3.layers.len());
}

#[test]
fn animated_objects_are_hidden_before_their_click_and_shown_after() {
    let out = out_dir("anim-visibility");
    let d = import(&fixture("anim.pptx"), &out, &opts(480, 270)).unwrap();
    let s = &d.slides[0];
    let mut p = Player::open(s.video.as_ref().unwrap()).unwrap();
    let mut before = Pixmap::new(p.width(), p.height()).unwrap();
    let mut after = before.clone();
    p.render(s.steps[1] - 0.01, &mut before, &[]);
    p.render(s.end, &mut after, &[]);
    // The blue "Appear" box sits around x≈0.12, y≈0.4 of the slide.
    let px = |f: &Pixmap| f.pixel((0.12 * 480.0) as u32, (0.42 * 270.0) as u32).unwrap();
    assert!(px(&before).red() > 200 && px(&before).blue() > 200, "white before the click: {:?}", px(&before));
    assert!(px(&after).blue() > 150 && px(&after).red() < 120, "blue after: {:?}", px(&after));
    // The final frame equals the static slide image (all objects in place).
    let still = evj_pptx::pngio::decode(&std::fs::read(&s.image).unwrap()).unwrap();
    let diff: f64 = still.data().iter().zip(after.data()).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / still.data().len() as f64;
    assert!(diff < 1.0, "end frame vs still image: mean diff {diff}");
}

#[test]
fn embedded_video_is_extracted_and_timed() {
    let out = out_dir("media");
    let d = import(&fixture("media.pptx"), &out, &opts(480, 270)).unwrap();
    assert_eq!(d.slides.len(), 1);
    let s = &d.slides[0];
    assert_eq!(s.steps, vec![0.0], "plays when the slide appears");
    let m = package::read_manifest(s.video.as_ref().unwrap()).unwrap();
    let v = m.layers.iter().find_map(|l| l.video.as_ref()).expect("video layer");
    assert!(out.join(&v.file).exists());
    assert!((v.duration - 2.0).abs() < 0.1, "30 frames at 15 fps: {}", v.duration);
    assert!(s.end >= v.duration, "the slide lasts as long as its video");
    assert_eq!(package::first_video(s.video.as_ref().unwrap()).unwrap().0, out.join(&v.file));
}

#[test]
fn hidden_slides_are_kept_like_the_powerpoint_importer_and_reported() {
    let out = out_dir("misc");
    let d = import(&fixture("misc.pptx"), &out, &opts(320, 180)).unwrap();
    assert_eq!(d.slides.len(), 3, "same slides as PowerPoint's export");
    let w = evj_core::slides::read_warnings(&out);
    assert!(w.iter().any(|w| w.contains("hidden")), "the operator learns which slides are hidden: {w:?}");
    let mut o = opts(320, 180);
    o.include_hidden = false;
    let out2 = out_dir("misc-no-hidden");
    assert_eq!(import(&fixture("misc.pptx"), &out2, &o).unwrap().slides.len(), 2);
}

#[test]
fn all_fixture_decks_import() {
    for (name, n) in [("shapes.pptx", 5), ("tables.pptx", 2), ("images.pptx", 2)] {
        let out = out_dir(name);
        let d = import(&fixture(name), &out, &opts(320, 180)).unwrap();
        assert_eq!(d.slides.len(), n, "{name}");
    }
}

#[test]
fn images_keep_the_slide_aspect() {
    // 16:9 slides into a 4:3 target: fitted, not stretched.
    let out = out_dir("aspect");
    let d = import(&fixture("tables.pptx"), &out, &opts(400, 300)).unwrap();
    let png = evj_pptx::pngio::decode(&std::fs::read(&d.slides[0].image).unwrap()).unwrap();
    assert_eq!((png.width(), png.height()), (400, 225));
    assert_eq!((d.width, d.height), (400, 300), "deck size = requested size, as the PDF importer does");
}
