//! `bench`: the player runs for a fixed time after a warm-up, then writes a report with the same
//! keys as `evj --bench` (adapter, fps, p99, dropped, outputs, cpu, gpu frame, upload, ui).
use crate::stats::Stats;
use crate::upload::Upload;

/// Keys shared with `evj --bench`, so the numbers line up with docs/m0-results.md.
#[cfg(test)]
pub const EVJ_KEYS: [&str; 9] = ["adapter", "fps", "p99", "dropped", "outputs", "cpu", "gpu frame", "upload", "ui"];

pub struct Report {
    pub adapter: String,
    pub secs: f64,
    pub stats: Stats,
    /// GPU time of the output blits + UI submit (submit to idle), next to `stats.gpu_ms` (composition).
    pub gpu_out_ms: f64,
    pub cpu: f64,
    pub upload: Upload,
    pub acquire_ms: f64,
    pub frames: u64,
    /// Frame intervals left out because they contain the GPU-sampling stall.
    pub excluded: u64,
    /// One preformatted line per output window / layer.
    pub outputs: Vec<String>,
    pub layers: Vec<String>,
    /// Reasons the numbers cannot be trusted (e.g. an output that never presented).
    pub warnings: Vec<String>,
}

pub fn format(r: &Report, sample_every: u64) -> String {
    let s = &r.stats;
    let gpu = match s.gpu_ms {
        Some(g) => format!(
            "{:.2} ms ({g:.2} composition + {:.2} outputs/UI; submit to idle, sampled every {sample_every} frames, no timestamp queries)",
            g + r.gpu_out_ms,
            r.gpu_out_ms
        ),
        None => "n/a".into(),
    };
    let mut out = format!(
        "EVJ M0 Mac bench ({:.0} s after {:.0} s warm-up)\nadapter: {}\nfps: {:.1}\np99: {:.2} ms\ndropped: {}\noutputs: {}\ncpu: {:.1} %\ngpu frame: {gpu}\nupload: {:.2} ms ({})\nui: {:.2} ms\nacquire wait: {:.2} ms\nframes: {} (+{} GPU-sampling intervals excluded)\n",
        r.secs,
        crate::app::WARMUP,
        r.adapter,
        s.fps,
        s.p99_ms,
        s.dropped,
        r.outputs.len(),
        r.cpu,
        s.upload_ms,
        match r.upload {
            Upload::Write => "write",
            Upload::Staging => "staging",
        },
        s.ui_ms,
        r.acquire_ms,
        r.frames,
        r.excluded,
    );
    for (i, o) in r.outputs.iter().enumerate() {
        out += &format!("output {}: {o}\n", i + 1);
    }
    for (i, l) in r.layers.iter().enumerate() {
        out += &format!("layer {}: {l}\n", i + 1);
    }
    for w in &r.warnings {
        out += &format!("INVALID: {w}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_evj_keys() {
        let r = Report {
            adapter: "Intel(R) Iris(TM) Plus Graphics 640".into(),
            secs: 15.0,
            stats: Stats { fps: 59.9, p99_ms: 17.2, dropped: 3, upload_ms: 0.8, gpu_ms: Some(4.0), ui_ms: 0.5 },
            gpu_out_ms: 2.0,
            cpu: 31.0,
            upload: Upload::Staging,
            acquire_ms: 12.0,
            frames: 900,
            excluded: 30,
            outputs: vec!["1920x1080 px".into(), "1920x1080 px".into()],
            layers: vec!["bench_hap1.mov".into()],
            warnings: vec![],
        };
        let text = format(&r, 30);
        for key in EVJ_KEYS {
            assert!(text.lines().any(|l| l.starts_with(&format!("{key}: "))), "missing {key:?} in\n{text}");
        }
        assert!(text.contains("fps: 59.9\n"));
        assert!(text.contains("p99: 17.20 ms\n"));
        assert!(text.contains("outputs: 2\n"));
        assert!(text.contains("gpu frame: 6.00 ms"));
        assert!(text.contains("upload: 0.80 ms (staging)\n"));
        assert!(text.contains("layer 1: bench_hap1.mov\n"));
        assert!(!text.contains("INVALID"));
    }

    #[test]
    fn report_flags_outputs_that_never_presented() {
        let r = Report {
            adapter: "x".into(),
            secs: 15.0,
            stats: Stats::default(),
            gpu_out_ms: 0.0,
            cpu: 0.0,
            upload: Upload::Write,
            acquire_ms: 0.0,
            frames: 0,
            excluded: 0,
            outputs: vec![],
            layers: vec![],
            warnings: vec!["output 1 never presented".into()],
        };
        assert!(format(&r, 30).ends_with("INVALID: output 1 never presented\n"));
    }
}
