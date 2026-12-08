//! Audio tracks through AVFoundation (filled in by the AVFoundation audio task).
use anyhow::{Result, bail};
use std::path::Path;

pub(super) struct Reader;

pub(super) fn has_track(_path: &Path) -> bool {
    false
}

impl Reader {
    pub(super) fn open(path: &Path, _rate: u32) -> Result<(Reader, f64)> {
        bail!("{}: AVFoundation audio not implemented yet", path.display())
    }
    pub(super) fn read(&mut self) -> Result<Option<(Vec<f32>, f64)>> {
        Ok(None)
    }
    pub(super) fn seek(&mut self, _secs: f64) -> Result<()> {
        Ok(())
    }
}
