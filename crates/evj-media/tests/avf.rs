//! AVFoundation video: the macOS counterpart of `tests/mf.rs` (same names where they mean the same).
#![cfg(target_os = "macos")]
use evj_gpu::{Blitter, Gpu, GpuOptions, RenderTarget, Shade};
use evj_media::avf::{AvfVideo, VideoFrame};
use evj_media::{DeviceHandle, init_thread};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn gpu() -> DeviceHandle {
    Arc::new(Gpu::new(GpuOptions::default()).expect("Metal device for the tests"))
}

fn count_frames(v: &mut AvfVideo) -> (usize, usize) {
    let (mut gpu, mut cpu) = (0, 0);
    while let Some((f, _)) = v.next_frame().unwrap() {
        match f {
            VideoFrame::Gpu(_) => gpu += 1,
            VideoFrame::Cpu { data } => {
                assert_eq!(data.len(), 320 * 240 * 4);
                assert!(data.iter().any(|&b| b != 0), "blank frame");
                cpu += 1;
            }
        }
    }
    (gpu, cpu)
}

#[test]
fn decodes_h264_to_system_memory_and_rewinds() {
    init_thread().unwrap();
    let mut v = AvfVideo::open(&fixture("h264_320x240.mp4"), None).unwrap();
    assert_eq!((v.width, v.height), (320, 240));
    assert!((v.fps - 30.0).abs() < 0.1, "fps {}", v.fps);
    assert!((v.duration - 1.0).abs() < 0.05, "duration {}", v.duration);
    assert_eq!(count_frames(&mut v), (0, 30));
    v.rewind().unwrap();
    assert_eq!(count_frames(&mut v).1, 30);
}

#[test]
fn decodes_h264_with_hardware_device() {
    let g = gpu();
    let mut v = AvfVideo::open(&fixture("h264_320x240.mp4"), Some(&g)).unwrap();
    assert_eq!(count_frames(&mut v), (30, 0), "every frame stays on the GPU");
}

/// Row `y` of frame 0 as BGRA, produced by ffmpeg (tools/make-fixtures.sh).
fn reference_row(y: usize) -> Vec<u8> {
    let raw = std::fs::read(fixture("h264_320x240_f0.bgra")).unwrap();
    raw[y * 320 * 4..(y + 1) * 320 * 4].to_vec()
}

#[test]
fn cpu_frame_is_top_down() {
    let mut v = AvfVideo::open(&fixture("h264_320x240.mp4"), None).unwrap();
    let Some((VideoFrame::Cpu { data }, _)) = v.next_frame().unwrap() else { panic!("expected cpu frame") };
    let diff = |y: usize| -> i64 {
        let row = &data[y * 320 * 4..(y + 1) * 320 * 4];
        row.iter().zip(reference_row(y)).step_by(4).map(|(a, b)| (*a as i64 - b as i64).abs()).sum::<i64>() / 320
    };
    // Same rows should match closely; a vertically flipped image would not.
    assert!(diff(2) < 30 && diff(200) < 30, "rows differ: top {} bottom {}", diff(2), diff(200));
}

#[test]
fn garbage_is_error() {
    assert!(AvfVideo::open(&fixture("garbage.mov"), None).is_err());
    assert!(AvfVideo::open(&fixture("does_not_exist.mov"), None).is_err());
    assert!(AvfVideo::open(&fixture("red_64x36.png"), Some(&gpu())).is_err(), "a still image is not a video");
}

#[test]
fn hardware_frames_are_nv12_with_colour_matrix() {
    let g = gpu();
    let mut v = AvfVideo::open(&fixture("h264_320x240.mp4"), Some(&g)).unwrap();
    assert!(!v.bt709, "SD without a matrix tag defaults to BT.601");
    let Some((VideoFrame::Gpu(f), _)) = v.next_frame().unwrap() else { panic!("expected gpu frame") };
    assert_eq!(f.y.format(), wgpu::TextureFormat::R8Unorm);
    assert_eq!(f.uv.format(), wgpu::TextureFormat::Rg8Unorm);
    assert_eq!((f.y.width(), f.y.height(), f.uv.width(), f.uv.height()), (320, 240, 160, 120));
    assert_eq!((f.width, f.height), (320, 240));
    assert_eq!(f.bt709, v.bt709, "the decoder reports the matrix its frames carry");
    let t = f.texture();
    assert!(t.uv.is_some());
    assert_eq!(t.uv_scale, [1.0, 1.0]);
}

#[test]
fn gpu_frame_draws_like_the_reference() {
    // Zero-copy NV12 through evj-gpu's own NV12 shader matches ffmpeg's frame 0.
    let g = gpu();
    let mut v = AvfVideo::open(&fixture("h264_320x240.mp4"), Some(&g)).unwrap();
    let Some((VideoFrame::Gpu(f), _)) = v.next_frame().unwrap() else { panic!("expected gpu frame") };
    let rt = RenderTarget::new(&g, 320, 240).unwrap();
    let mut b = Blitter::new(&g).unwrap();
    let mut enc = g.device.create_command_encoder(&Default::default());
    b.draw(&g, &mut enc, &f.texture(), Shade::Nv12 { bt709: f.bt709 }, &rt.view, [0.0, 0.0, 320.0, 240.0], [0.0, 0.0, 1.0, 1.0], None);
    g.queue.submit([enc.finish()]);
    let got = rt.readback(&g).unwrap();
    drop(f); // only after the GPU is done with it (readback waits)
    let want: Vec<u8> = std::fs::read(fixture("h264_320x240_f0.bgra")).unwrap().chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let diff = got.iter().zip(&want).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / got.len() as f64;
    assert!(diff <= 3.0, "mean abs diff {diff}");
}

#[test]
fn seek_lands_near_target() {
    let g = gpu();
    for device in [None, Some(&g)] {
        let mut v = AvfVideo::open(&fixture("h264_320x240.mp4"), device).unwrap();
        v.seek(0.5).unwrap();
        let (_, pts) = v.next_frame().unwrap().unwrap();
        assert!((pts - 0.5).abs() <= 1.0 / 30.0 + 1e-3, "pts {pts} after seek(0.5)");
        while v.next_frame().unwrap().is_some() {}
        v.seek(0.0).unwrap();
        let (_, pts) = v.next_frame().unwrap().unwrap();
        assert!(pts.abs() < 1e-3, "back to frame 0, got pts {pts}");
    }
}

#[test]
fn hevc_10bit_is_handled() {
    // HEVC Main 10: frames (as 8-bit NV12 or BGRA) or a clear error — never a panic or an abort.
    let g = gpu();
    for device in [Some(&g), None] {
        match AvfVideo::open(&fixture("hevc10_64x64.mp4"), device) {
            Ok(mut v) => {
                assert_eq!((v.width, v.height), (64, 64));
                let mut n = 0;
                loop {
                    match v.next_frame() {
                        Ok(Some(_)) => n += 1,
                        Ok(None) => break,
                        Err(e) => {
                            assert!(!format!("{e:#}").is_empty());
                            break;
                        }
                    }
                }
                eprintln!("HEVC 10-bit (device: {}): {n} frames", device.is_some());
            }
            Err(e) => eprintln!("HEVC 10-bit (device: {}): clean error {e:#}", device.is_some()),
        }
    }
}

#[test]
fn hundred_seeks_do_not_leak() {
    let g = gpu();
    let mut v = AvfVideo::open(&fixture("h264_320x240.mp4"), Some(&g)).unwrap();
    let mut x = 12345u32;
    for _ in 0..100 {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let t = (x >> 8) as f64 / (1u32 << 24) as f64 * v.duration;
        v.seek(t).unwrap();
        assert!(v.next_frame().unwrap().is_some(), "a frame after seek({t:.3})");
    }
    // Every replaced AVAssetReader is gone (deallocated, not just dropped by us): only the current one lives.
    let start = std::time::Instant::now();
    while v.live_readers() > 1 && start.elapsed() < std::time::Duration::from_secs(3) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(v.live_readers(), 1);
}

#[test]
fn prores_decodes() {
    let g = gpu();
    let mut v = AvfVideo::open(&fixture("prores_320x240.mov"), Some(&g)).unwrap();
    assert_eq!((v.width, v.height), (320, 240));
    let (gpu, cpu) = count_frames(&mut v);
    assert_eq!(gpu + cpu, 5, "gpu {gpu} cpu {cpu}");
}

#[test]
fn prores_4444_alpha_keeps_its_alpha() {
    // NV12 has no alpha: a track with alpha comes as BGRA (CPU), even with a device.
    // Left half opaque, right half transparent.
    let g = gpu();
    let mut v = AvfVideo::open(&fixture("prores4444a_64x48.mov"), Some(&g)).unwrap();
    let Some((VideoFrame::Cpu { data }, _)) = v.next_frame().unwrap() else { panic!("alpha video must come as BGRA") };
    assert_eq!(data.len(), 64 * 48 * 4);
    let alpha = |x: usize, y: usize| data[(y * 64 + x) * 4 + 3];
    assert!(alpha(8, 24) > 250 && alpha(56, 24) < 5, "alpha left {} right {}", alpha(8, 24), alpha(56, 24));
}

#[test]
fn truncated_file_is_an_error_or_short() {
    // First 20 KB of a valid MP4: AVFoundation must refuse it or stop early, never abort.
    let data = std::fs::read(fixture("h264_320x240.mp4")).unwrap();
    let path = std::env::temp_dir().join(format!("evj-avf-truncated-{}.mp4", std::process::id()));
    std::fs::write(&path, &data[..20_000]).unwrap();
    if let Ok(mut v) = AvfVideo::open(&path, Some(&gpu())) {
        let mut n = 0;
        while let Ok(Some(_)) = v.next_frame() {
            n += 1;
            assert!(n <= 30);
        }
    }
    let _ = std::fs::remove_file(&path);
}
