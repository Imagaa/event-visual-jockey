use evj_media::audio::{AudioDecoder, has_audio};
use evj_media::init_thread;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn read_all(d: &mut AudioDecoder) -> Vec<f32> {
    let mut all = Vec::new();
    while let Some((chunk, _pts)) = d.read().unwrap() {
        all.extend(chunk);
    }
    all
}

#[test]
fn mp3_is_resampled_to_the_device_rate_in_stereo() {
    init_thread().unwrap();
    let mut d = AudioDecoder::open(&fixture("tone_44k_mono.mp3"), 48000).unwrap();
    assert_eq!(d.rate, 48000);
    assert!((d.duration - 1.0).abs() < 0.1, "duration {}", d.duration);
    let s = read_all(&mut d);
    let frames = s.len() / 2;
    assert!((frames as i64 - 48000).abs() < 3000, "{frames} frames");
    let peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak > 0.1 && peak < 0.15, "peak {peak} (ffmpeg sine = 1/8 amplitude)");
    // mono upmix: both channels carry the tone
    assert!(s.chunks(2).skip(1000).take(100).all(|f| (f[0] - f[1]).abs() < 1e-3));
}

#[test]
fn seek_and_rewind() {
    init_thread().unwrap();
    let mut d = AudioDecoder::open(&fixture("tone_44k_mono.mp3"), 48000).unwrap();
    d.seek(0.5).unwrap();
    let rest = read_all(&mut d).len() / 2;
    assert!(rest > 18000 && rest < 30000, "{rest} frames after seeking to 0.5 s");
    d.seek(0.0).unwrap();
    assert!(read_all(&mut d).len() / 2 > 44000);
}

#[test]
fn video_files_with_and_without_audio() {
    init_thread().unwrap();
    assert!(has_audio(&fixture("av_320x240.mp4")));
    assert!(!has_audio(&fixture("h264_320x240.mp4")));
    assert!(!has_audio(&fixture("garbage.mov")));
    let mut d = AudioDecoder::open(&fixture("av_320x240.mp4"), 44100).unwrap();
    assert_eq!(d.rate, 44100);
    assert!(read_all(&mut d).len() / 2 > 40000);
}

#[test]
fn missing_file_is_error() {
    init_thread().unwrap();
    assert!(AudioDecoder::open(Path::new("C:/nope/a.mp3"), 48000).is_err());
    assert!(AudioDecoder::open(&fixture("garbage.mov"), 48000).is_err());
    assert!(AudioDecoder::open(&fixture("h264_320x240.mp4"), 48000).is_err(), "video without sound");
}

#[test]
fn odd_layouts_become_stereo_at_the_asked_rate() {
    init_thread().unwrap();
    // Mono 22.05 kHz and 5.1 at 48 kHz (AAC): always interleaved stereo at the asked rate.
    for (name, secs) in [("tone_22k_mono.m4a", 1.0), ("tone_48k_51.m4a", 0.98)] {
        assert!(has_audio(&fixture(name)), "{name}");
        let mut d = AudioDecoder::open(&fixture(name), 48000).unwrap();
        assert_eq!(d.rate, 48000, "{name}");
        assert!((d.duration - secs).abs() < 0.03, "{name}: duration {}", d.duration);
        let s = read_all(&mut d);
        assert_eq!(s.len() % 2, 0, "{name}: whole stereo frames");
        let frames = s.len() / 2;
        assert!((frames as f64 / 48000.0 - secs).abs() <= 0.02 + 1e-9, "{name}: {frames} frames for {secs} s");
        for ch in 0..2 {
            let peak = s.iter().skip(ch).step_by(2).fold(0f32, |m, v| m.max(v.abs()));
            assert!(peak > 0.02 && peak <= 1.0, "{name}: channel {ch} peak {peak}");
        }
    }
}

/// A slide package next to `video` whose sound (the video) starts `start` s into the slide.
fn package_with_video(dir: &Path, video: &str, start: f64) -> PathBuf {
    use evj_pptx::anim::package::{LayerSpec, Manifest, VideoSpec, write};
    std::fs::create_dir_all(dir).unwrap();
    std::fs::copy(fixture(video), dir.join("clip.mp4")).unwrap();
    let mut px = evj_pptx::tiny_skia::Pixmap::new(2, 2).unwrap();
    px.fill(evj_pptx::tiny_skia::Color::from_rgba8(0, 0, 255, 255));
    let png = evj_pptx::pngio::encode(&px, true).unwrap();
    let m = Manifest {
        format: evj_pptx::anim::package::FORMAT,
        width: 320,
        height: 240,
        fps: 30.0,
        duration: start + 1.0,
        steps: vec![],
        transition: None,
        layers: vec![LayerSpec {
            image: "bg.png".into(),
            x: 0,
            y: 0,
            anchor: [0.0, 0.0, 320.0, 240.0],
            tracks: vec![],
            video: Some(VideoSpec { file: "clip.mp4".into(), start, duration: 1.0, rect: [0.0, 0.0, 320.0, 240.0] }),
        }],
    };
    let path = dir.join("slide.evjanim");
    write(&path, &m, &[("bg.png".into(), png)]).unwrap();
    path
}

#[test]
fn slide_package_sound_starts_late() {
    init_thread().unwrap();
    let dir = std::env::temp_dir().join(format!("evj-audio-pkg-{}", std::process::id()));
    let pkg = package_with_video(&dir, "av_320x240.mp4", 1.0);
    assert!(has_audio(&pkg));
    let mut d = AudioDecoder::open(&pkg, 48000).unwrap();
    assert!((d.duration - 2.0).abs() < 0.1, "duration {}", d.duration);
    let (mut silent, mut first_sound) = (Vec::new(), None);
    while let Some((chunk, pts)) = d.read().unwrap() {
        if pts < 1.0 - 1e-6 {
            silent.extend(chunk);
        } else if first_sound.is_none() {
            first_sound = Some(pts);
        }
    }
    assert_eq!(silent.len(), 48000 * 2, "one second of silence first");
    assert!(silent.iter().all(|v| *v == 0.0));
    let at = first_sound.expect("the video's sound follows");
    assert!((at - 1.0).abs() < 0.05, "sound starts at {at}");
    // Seeking into the silence and past it.
    d.seek(0.5).unwrap();
    let (chunk, pts) = d.read().unwrap().unwrap();
    assert!((pts - 0.5).abs() < 1e-6 && chunk.iter().all(|v| *v == 0.0));
    d.seek(1.5).unwrap();
    let (_, pts) = d.read().unwrap().unwrap();
    assert!((pts - 1.5).abs() < 0.05, "pts {pts} after seek(1.5)");
    let _ = std::fs::remove_dir_all(&dir);
}
