//! Effect & transition library: built-ins compiled into the exe plus user folders (`*.wgsl`),
//! hot-reloaded. The WGSL counterpart of `evj-engine/src/fx.rs`.
use crate::{FxProgram, Gpu};
use evj_core::effect::{EffectMeta, Kind, build_wgsl, check_wgsl_names, parse_meta, wgsl_prelude_lines};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

macro_rules! builtin {
    ($($file:literal),* $(,)?) => { &[$(($file, include_str!(concat!("../../../effects/", $file)))),*] };
}

/// The same list as `evj-engine`'s, as `.wgsl`.
const BUILTIN: &[(&str, &str)] = builtin!(
    "transform.wgsl",
    "brightness_contrast.wgsl",
    "hue_shift.wgsl",
    "colorize.wgsl",
    "invert.wgsl",
    "blur.wgsl",
    "kaleidoscope.wgsl",
    "mirror.wgsl",
    "rgb_shift.wgsl",
    "pixelate.wgsl",
    "posterize.wgsl",
    "edge.wgsl",
    "strobe.wgsl",
    "wave.wgsl",
    "feedback.wgsl",
    "vignette.wgsl",
    "chroma_key.wgsl",
    "test_pattern.wgsl",
    "pointer.wgsl",
    "transitions/crossfade.wgsl",
    "transitions/dip_to_black.wgsl",
    "transitions/flash.wgsl",
    "transitions/wipe.wgsl",
    "transitions/slide.wgsl",
    "transitions/zoom.wgsl",
    "transitions/dissolve.wgsl",
    "transitions/luma_fade.wgsl",
    "transitions/blur_fade.wgsl",
    "transitions/pixelate.wgsl",
    "transitions/radial.wgsl",
    "transitions/additive.wgsl",
);

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Builtin,
    File { path: PathBuf, modified: Option<SystemTime> },
}

pub struct Entry {
    pub meta: EffectMeta,
    /// None when the shader failed to compile (see `error`).
    pub program: Option<FxProgram>,
    pub error: Option<String>,
    pub source: Source,
}

/// What the UI needs to know about an effect.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectInfo {
    pub meta: EffectMeta,
    pub builtin: bool,
    pub error: Option<String>,
}

pub struct Library {
    pub entries: Vec<Entry>,
    folders: Vec<PathBuf>,
    /// Bumped whenever the list changes.
    pub version: u64,
}

fn load(gpu: &Gpu, src: &str, file: &str, source: Source) -> Entry {
    match parse_meta(src).and_then(|m| check_wgsl_names(&m).map(|()| m)) {
        Ok(meta) => {
            let (program, error) = match FxProgram::compile(gpu, &build_wgsl(&meta, src), wgsl_prelude_lines(&meta), file) {
                Ok(p) => (Some(p), None),
                Err(e) => (None, Some(format!("{e:#}"))),
            };
            Entry { meta, program, error, source }
        }
        Err(e) => {
            let name = Path::new(file).file_stem().map_or(file.to_string(), |s| s.to_string_lossy().into_owned());
            let meta = EffectMeta { name, params: Vec::new(), feedback: false, kind: Kind::Effect, hidden: false };
            Entry { meta, program: None, error: Some(format!("{e:#}")), source }
        }
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl Library {
    pub fn new(gpu: &Gpu, folders: Vec<PathBuf>) -> Library {
        let entries = BUILTIN.iter().map(|(file, src)| load(gpu, src, file, Source::Builtin)).collect();
        let mut lib = Library { entries, folders, version: 0 };
        lib.rescan(gpu);
        lib
    }

    /// Picks up new, changed and deleted `.wgsl` files in the user folders; true when the list changed.
    pub fn reload_changed(&mut self, gpu: &Gpu) -> bool {
        let before = self.version;
        self.rescan(gpu);
        self.version != before
    }

    /// Picks up new, changed and deleted `.wgsl` files in the user folders (bumps `version`).
    pub fn rescan(&mut self, gpu: &Gpu) {
        let mut files: Vec<PathBuf> = self
            .folders
            .iter()
            .flat_map(|f| std::fs::read_dir(f).into_iter().flatten().flatten())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wgsl")))
            .collect();
        files.sort();
        let before = self.entries.len();
        let mut changed = false;
        self.entries.retain(|e| match &e.source {
            Source::File { path, .. } => {
                let keep = files.contains(path);
                changed |= !keep;
                keep
            }
            Source::Builtin => true,
        });
        for path in files {
            let m = modified(&path);
            let known = self.entries.iter().position(|e| matches!(&e.source, Source::File { path: p, .. } if *p == path));
            if let Some(i) = known {
                if matches!(&self.entries[i].source, Source::File { modified, .. } if *modified == m) {
                    continue;
                }
                self.entries.remove(i);
            }
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let entry = match std::fs::read_to_string(&path) {
                Ok(src) => load(gpu, &src, &file, Source::File { path: path.clone(), modified: m }),
                Err(e) => load(gpu, "", &file, Source::File { path: path.clone(), modified: m }).with_error(format!("cannot read: {e}")),
            };
            // A user file overrides a built-in of the same name and kind.
            self.entries.retain(|e| !(e.source == Source::Builtin && e.meta.name == entry.meta.name && e.meta.kind == entry.meta.kind));
            self.entries.push(entry);
            changed = true;
        }
        if changed || self.entries.len() != before {
            self.version += 1;
        }
    }

    /// An effect (not a transition) by name.
    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.find_kind(name, Kind::Effect)
    }

    pub fn find_transition(&self, name: &str) -> Option<&Entry> {
        self.find_kind(name, Kind::Transition)
    }

    fn find_kind(&self, name: &str, kind: Kind) -> Option<&Entry> {
        self.entries.iter().rev().find(|e| e.meta.name == name && e.meta.kind == kind)
    }

    pub fn transitions(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.meta.kind == Kind::Transition)
    }

    pub fn infos(&self) -> Vec<EffectInfo> {
        let mut v: Vec<EffectInfo> = self
            .entries
            .iter()
            .map(|e| EffectInfo { meta: e.meta.clone(), builtin: e.source == Source::Builtin, error: e.error.clone() })
            .collect();
        v.sort_by(|a, b| a.meta.name.cmp(&b.meta.name));
        v
    }
}

impl Entry {
    fn with_error(mut self, e: String) -> Entry {
        self.error = Some(e);
        self.program = None;
        self
    }
}
