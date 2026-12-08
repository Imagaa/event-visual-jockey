//! Audio decoding: any audio track (MP3, AAC, WAV, M4A, audio in MP4/MOV) → interleaved stereo
//! f32 at the output device's sample rate. The system decoder resamples and mixes down: Media
//! Foundation on Windows, AVFoundation on macOS. Slide packages are handled here, for both.
use anyhow::Result;
use std::path::Path;

#[cfg(target_os = "macos")]
mod avf;
#[cfg(target_os = "macos")]
use avf as imp;
#[cfg(windows)]
mod mf;
#[cfg(windows)]
use mf as imp;

pub const CHANNELS: usize = 2;

pub struct AudioDecoder {
    inner: imp::Reader,
    pub rate: u32,
    /// Seconds (0 when unknown).
    pub duration: f64,
    /// Slide packages: the video's sound starts this late in the slide…
    offset: f64,
    /// …so this much silence still comes first.
    lead: f64,
}

/// A slide package (`.evjanim`) sounds like its first embedded video, starting with it.
fn sound_source(path: &Path) -> (std::path::PathBuf, f64) {
    if evj_pptx::anim::package::is_package(path)
        && let Some((file, start)) = evj_pptx::anim::package::first_video(path)
    {
        return (file, start.max(0.0));
    }
    (path.to_path_buf(), 0.0)
}

/// True when `path` has an audio track the system decoder can read.
pub fn has_audio(path: &Path) -> bool {
    if evj_pptx::anim::package::is_package(path) && evj_pptx::anim::package::first_video(path).is_none() {
        return false;
    }
    let (path, _) = sound_source(path);
    imp::has_track(&path)
}

impl AudioDecoder {
    /// Opens the first audio track, decoded to stereo f32 at `rate` Hz.
    pub fn open(path: &Path, rate: u32) -> Result<AudioDecoder> {
        let (path, offset) = sound_source(path);
        let (inner, duration) = imp::Reader::open(&path, rate)?;
        Ok(AudioDecoder { inner, rate, duration: if duration > 0.0 { duration + offset } else { 0.0 }, offset, lead: offset })
    }

    /// Next block of interleaved stereo samples and its start time (seconds); None at the end.
    pub fn read(&mut self) -> Result<Option<(Vec<f32>, f64)>> {
        if self.lead > 0.0 {
            // Silence until the slide's video starts (0.1 s blocks).
            let secs = self.lead.min(0.1);
            let frames = ((secs * self.rate as f64).round() as usize).max(1);
            let at = self.offset - self.lead;
            self.lead -= secs;
            return Ok(Some((vec![0.0; frames * CHANNELS], at)));
        }
        Ok(self.inner.read()?.map(|(data, pts)| (data, pts + self.offset)))
    }

    pub fn seek(&mut self, secs: f64) -> Result<()> {
        self.lead = (self.offset - secs).max(0.0);
        self.inner.seek((secs - self.offset).max(0.0))
    }
}
