//! Golden images: every fixture slide and a few animation moments, rendered at 480×270 with
//! the bundled fonts only, compared with `tests/golden/*.png`.
//! `EVJ_UPDATE_GOLDEN=1 cargo test -p evj-pptx --test golden` rewrites the references.
mod common;
use common::{fixture, opts, out_dir};
use evj_pptx::anim::player::Player;
use evj_pptx::import::import;
use evj_pptx::pngio;
use evj_pptx::tiny_skia::Pixmap;
use std::path::{Path, PathBuf};

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden")
}

/// (mean absolute difference per channel, share of pixels off by more than 48).
fn compare(a: &Pixmap, b: &Pixmap) -> (f64, f64) {
    if a.width() != b.width() || a.height() != b.height() {
        return (255.0, 1.0);
    }
    let mut sum = 0u64;
    let mut bad = 0usize;
    for (p, q) in a.data().as_chunks::<4>().0.iter().zip(b.data().as_chunks::<4>().0) {
        let d = (0..3).map(|k| (p[k] as i32 - q[k] as i32).unsigned_abs()).max().unwrap_or(0);
        sum += (0..3).map(|k| (p[k] as i32 - q[k] as i32).unsigned_abs() as u64).sum::<u64>();
        bad += (d > 48) as usize;
    }
    let n = (a.width() * a.height()) as f64;
    (sum as f64 / (n * 3.0), bad as f64 / n)
}

fn check(name: &str, img: &Pixmap, failures: &mut Vec<String>) {
    let path = golden_dir().join(format!("{name}.png"));
    if std::env::var_os("EVJ_UPDATE_GOLDEN").is_some() || !path.exists() {
        std::fs::create_dir_all(golden_dir()).unwrap();
        pngio::save(img, &path, true).unwrap();
        return;
    }
    let want = pngio::decode(&std::fs::read(&path).unwrap()).unwrap();
    let (mean, bad) = compare(img, &want);
    // Antialiasing and float rounding differ a little between CPUs: allow small noise.
    if mean > 0.8 || bad > 0.004 {
        let got = std::env::temp_dir().join(format!("evj-golden-{name}.png"));
        pngio::save(img, &got, true).unwrap();
        failures.push(format!("{name}: mean diff {mean:.2}, {:.2}% pixels off (got {})", bad * 100.0, got.display()));
    }
}

fn load(p: &Path) -> Pixmap {
    pngio::decode(&std::fs::read(p).unwrap()).unwrap()
}

#[test]
fn fixture_slides_match_their_golden_images() {
    let mut failures = Vec::new();
    for deck in ["text", "shapes", "tables", "images", "anim", "media", "misc"] {
        let out = out_dir(&format!("golden-{deck}"));
        let d = import(&fixture(&format!("{deck}.pptx")), &out, &opts(480, 270)).unwrap();
        for (i, s) in d.slides.iter().enumerate() {
            check(&format!("{deck}-{:02}", i + 1), &load(&s.image), &mut failures);
            // Animated slides: the middle of every click step.
            if let Some(pkg) = &s.video {
                let mut p = Player::open(pkg).unwrap();
                let mut frame = Pixmap::new(p.width(), p.height()).unwrap();
                let bounds: Vec<f64> = s.steps.iter().copied().chain(std::iter::once(s.end)).collect();
                for (k, w) in bounds.windows(2).enumerate() {
                    let t = (w[0] + w[1]) / 2.0;
                    p.render(t, &mut frame, &[]);
                    check(&format!("{deck}-{:02}-step{k}", i + 1), &frame, &mut failures);
                }
            }
        }
    }
    assert!(failures.is_empty(), "golden mismatches:\n{}", failures.join("\n"));
}
