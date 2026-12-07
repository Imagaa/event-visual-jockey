#![allow(dead_code)]
use evj_pptx::import::Options;
use std::path::PathBuf;

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

/// A fresh temporary folder for one test.
pub fn out_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("evj-pptx-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Small, reproducible imports: bundled fonts only.
pub fn opts(w: u32, h: u32) -> Options {
    let mut o = Options::new(w, h);
    o.system_fonts = false;
    o.fps = 30.0;
    o
}
