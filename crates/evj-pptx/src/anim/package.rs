//! The `.evjanim` animation package: a stored (uncompressed) zip with `anim.json` (timeline in
//! seconds, layer geometry) and PNG sprites. Resolution-dependent only in its sprites.
use super::timing::{Dir, TransKind};
use anyhow::{Context, Result, bail, ensure};
use resvg::tiny_skia::Pixmap;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;

pub const FORMAT: u32 = 1;
/// Most layers a package may have (the player refuses more).
pub const MAX_LAYERS: usize = 512;

/// Numeric behaviours (formulas already evaluated for the layer's geometry).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Beh {
    Set { at: f64, visible: bool },
    Fade { timing: super::timing::Timing, entering: bool },
    Wipe { timing: super::timing::Timing, dir: Dir, entering: bool },
    /// `attr` values as slide fractions (x, y, w, h) or opacity, keyed by progress 0..1.
    Anim { timing: super::timing::Timing, attr: super::timing::Attr, keys: Vec<(f64, f64)> },
    Scale { timing: super::timing::Timing, from: (f64, f64), to: (f64, f64) },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub initially_visible: bool,
    pub behaviors: Vec<Beh>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoSpec {
    /// File next to the package.
    pub file: String,
    pub start: f64,
    pub duration: f64,
    /// Target rectangle in pixels.
    pub rect: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSpec {
    /// Sprite file inside the package.
    pub image: String,
    /// Sprite position (pixels).
    pub x: i32,
    pub y: i32,
    /// Object box (pixels): centre for scaling, edges for wipes; `#ppt_*` base values come from it.
    pub anchor: [f64; 4],
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub video: Option<VideoSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitionSpec {
    pub kind: TransKind,
    pub dir: Dir,
    pub dur: f64,
    /// Previous slide's last frame inside the package (None = black).
    pub from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub steps: Vec<f64>,
    pub transition: Option<TransitionSpec>,
    pub layers: Vec<LayerSpec>,
}

/// Writes a package: manifest + named PNG blobs.
pub fn write(path: &Path, m: &Manifest, blobs: &[(String, Vec<u8>)]) -> Result<()> {
    let tmp = path.with_extension("evjanim.tmp");
    {
        let f = std::fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        let mut z = zip::ZipWriter::new(std::io::BufWriter::new(f));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(false);
        z.start_file("anim.json", opts)?;
        z.write_all(serde_json::to_string_pretty(m)?.as_bytes())?;
        for (name, data) in blobs {
            z.start_file(name.as_str(), opts)?;
            z.write_all(data)?;
        }
        z.finish()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// Reads only the manifest (cheap: no image decoding).
pub fn read_manifest(path: &Path) -> Result<Manifest> {
    let f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).context("not an EVJ animation package")?;
    let mut text = String::new();
    z.by_name("anim.json").context("anim.json missing")?.take(16 << 20).read_to_string(&mut text)?;
    let m: Manifest = serde_json::from_str(&text).context("bad anim.json")?;
    ensure!(m.format == FORMAT, "animation package format {} (expected {FORMAT})", m.format);
    Ok(m)
}

/// `.evjanim` files.
pub fn is_package(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("evjanim"))
}

/// The first embedded video of a package: its file (next to the package) and start time.
pub fn first_video(path: &Path) -> Option<(std::path::PathBuf, f64)> {
    let m = read_manifest(path).ok()?;
    let v = m.layers.iter().find_map(|l| l.video.as_ref())?;
    Some((path.parent()?.join(&v.file), v.start))
}

/// Reads the manifest and decodes every sprite.
pub fn read(path: &Path) -> Result<(Manifest, std::collections::HashMap<String, Pixmap>)> {
    let f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).context("not an EVJ animation package")?;
    let mut text = String::new();
    z.by_name("anim.json").context("anim.json missing")?.take(16 << 20).read_to_string(&mut text)?;
    let m: Manifest = serde_json::from_str(&text).context("bad anim.json")?;
    ensure!(m.format == FORMAT, "animation package format {} (expected {FORMAT})", m.format);
    ensure!((1..=16384).contains(&m.width) && (1..=16384).contains(&m.height), "bad package size");
    if m.layers.len() > MAX_LAYERS {
        bail!("too many layers");
    }
    let mut images = std::collections::HashMap::new();
    let names: Vec<String> = m.layers.iter().map(|l| l.image.clone()).chain(m.transition.iter().filter_map(|t| t.from.clone())).collect();
    for name in names {
        if images.contains_key(&name) {
            continue;
        }
        let mut buf = Vec::new();
        z.by_name(&name).with_context(|| format!("{name} missing"))?.take(512 << 20).read_to_end(&mut buf)?;
        images.insert(name, crate::pngio::decode(&buf)?);
    }
    Ok((m, images))
}
