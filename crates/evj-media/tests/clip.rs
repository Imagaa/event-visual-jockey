use evj_media::{ClipPlayer, DecoderKind, Frame, FrameData, Msg, open_clip};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the system decoder reports itself as.
#[cfg(windows)]
const NATIVE: DecoderKind = DecoderKind::MediaFoundation;
#[cfg(target_os = "macos")]
const NATIVE: DecoderKind = DecoderKind::AvFoundation;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn next_frame(p: &ClipPlayer) -> Frame {
    match p.frames.recv_timeout(Duration::from_secs(5)).expect("frame in time").expect("decode ok") {
        Msg::Frame(f) => f,
        Msg::End => panic!("unexpected end"),
    }
}

#[test]
fn hap_is_random_access_and_serves_requests() {
    let p = open_clip(&fixture("hap1_64x48.mov"), None, true).unwrap();
    assert_eq!(p.info.kind, DecoderKind::Hap);
    assert!(p.info.random_access);
    assert_eq!(p.info.frame_count, Some(3));
    assert!((p.info.duration - 0.1).abs() < 1e-6);
    p.request(2, true);
    let f = next_frame(&p);
    assert_eq!(f.index, 2);
    assert!(matches!(&f.data, FrameData::Bc { data, .. } if data.len() == 1536));
    // look-ahead wraps: 2 → 0 → 1
    assert_eq!(next_frame(&p).index, 0);
    assert_eq!(next_frame(&p).index, 1);
}

#[test]
fn hap_backwards_look_ahead() {
    let p = open_clip(&fixture("hap1_64x48.mov"), None, true).unwrap();
    p.request(1, false);
    assert_eq!(next_frame(&p).index, 1);
    assert_eq!(next_frame(&p).index, 0);
    assert_eq!(next_frame(&p).index, 2);
}

#[test]
fn nothing_is_decoded_before_a_request() {
    let p = open_clip(&fixture("hap1_64x48.mov"), None, true).unwrap();
    assert!(p.frames.recv_timeout(Duration::from_millis(100)).is_err());
}

#[test]
fn image_is_a_single_still_frame() {
    let p = open_clip(&fixture("red_64x36.png"), None, true).unwrap();
    assert_eq!(p.info.kind, DecoderKind::Image);
    assert_eq!((p.info.width, p.info.height), (64, 36));
    let f = next_frame(&p);
    assert!(matches!(&f.data, FrameData::Bgra { data } if data.len() == 64 * 36 * 4));
    assert!(p.frames.recv_timeout(Duration::from_millis(100)).is_err(), "only one frame");
}

#[test]
fn h264_is_sequential_with_duration_and_loops() {
    let p = open_clip(&fixture("h264_320x240.mp4"), None, true).unwrap();
    assert_eq!(p.info.kind, NATIVE);
    assert!(!p.info.random_access);
    assert!((p.info.duration - 1.0).abs() < 0.05, "duration {}", p.info.duration);
    let mut last = -1.0;
    for _ in 0..40 {
        let f = next_frame(&p); // > 30 → looped
        assert!(f.pts > last, "pts must keep increasing across loops: {} after {last}", f.pts);
        last = f.pts;
    }
}

#[test]
fn h264_once_ends() {
    let p = open_clip(&fixture("h264_320x240.mp4"), None, false).unwrap();
    let mut frames = 0;
    loop {
        match p.frames.recv_timeout(Duration::from_secs(5)).unwrap().unwrap() {
            Msg::Frame(_) => frames += 1,
            Msg::End => break,
        }
    }
    assert_eq!(frames, 30);
}

#[test]
fn bad_inputs_are_errors_not_panics() {
    assert!(open_clip(&fixture("garbage.mov"), None, true).is_err());
    assert!(open_clip(Path::new("C:/nope/missing.mp4"), None, true).is_err());
    assert!(open_clip(Path::new("C:/nope/missing.png"), None, true).is_err());
}

#[test]
fn dropping_player_stops_thread() {
    let p = open_clip(&fixture("h264_320x240.mp4"), None, true).unwrap();
    drop(p); // must return (thread joined) without hanging
}

#[cfg(all(windows, feature = "ffmpeg"))]
#[test]
fn prores_falls_back_to_ffmpeg() {
    let p = open_clip(&fixture("prores_320x240.mov"), None, true).unwrap();
    assert!(matches!(p.info.kind, DecoderKind::Ffmpeg | DecoderKind::MediaFoundation));
    assert!(matches!(next_frame(&p).data, FrameData::Bgra { .. } | FrameData::Gpu { .. }));
}

#[test]
fn clips_report_their_audio() {
    let v = open_clip(&fixture("av_320x240.mp4"), None, true).unwrap();
    assert!(v.info.has_audio);
    let silent = open_clip(&fixture("h264_320x240.mp4"), None, true).unwrap();
    assert!(!silent.info.has_audio);
}

#[test]
fn audio_files_open_as_audio_only_clips() {
    let a = open_clip(&fixture("tone_44k_mono.mp3"), None, true).unwrap();
    assert_eq!(a.info.kind, DecoderKind::Audio);
    assert!(a.info.has_audio);
    assert!((a.info.duration - 1.0).abs() < 0.1, "{}", a.info.duration);
    assert!(a.frames.recv_timeout(Duration::from_millis(100)).is_err(), "no video frames");
}

#[test]
fn sequential_clip_can_start_at_a_fraction() {
    use evj_media::{StartAt, open_clip_from};
    let p = open_clip_from(&fixture("h264_320x240.mp4"), None, false, StartAt::Fraction(0.5)).unwrap();
    let first = next_frame(&p);
    assert!(first.pts >= 0.4, "starts near the middle, got {}", first.pts);
    assert_eq!(StartAt::Fraction(0.25).secs(8.0), 2.0);
    assert_eq!(StartAt::Secs(3.0).secs(8.0), 3.0);
}

#[cfg(target_os = "macos")]
#[test]
fn prores_plays_through_avfoundation() {
    let p = open_clip(&fixture("prores_320x240.mov"), None, true).unwrap();
    assert_eq!(p.info.kind, DecoderKind::AvFoundation);
    assert!(matches!(next_frame(&p).data, FrameData::Bgra { ref data } if data.len() == 320 * 240 * 4));
}

/// The device clips decode for: the GPU on macOS, none on Windows (no D3D11 device in these tests).
#[cfg(target_os = "macos")]
fn device() -> Option<evj_media::DeviceHandle> {
    Some(std::sync::Arc::new(evj_gpu::Gpu::new(evj_gpu::GpuOptions::default()).expect("Metal device")))
}
#[cfg(windows)]
fn device() -> Option<evj_media::DeviceHandle> {
    None
}

#[test]
fn two_players_on_one_file() {
    // Two layers on the same file: independent decoders, same frames, no interference.
    let dir = std::env::temp_dir().join(format!("evj-two-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("clip.mp4");
    std::fs::copy(fixture("h264_320x240.mp4"), &file).unwrap();
    let (a, b) = (open_clip(&file, device(), false).unwrap(), open_clip(&file, device(), false).unwrap());
    let (mut pa, mut pb) = (Vec::new(), Vec::new());
    for _ in 0..30 {
        pa.push(next_frame(&a).pts);
        pb.push(next_frame(&b).pts);
    }
    assert_eq!(pa, pb);
    assert!(matches!(a.frames.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(), Msg::End));
    // The file goes away under a playing (looping) layer: frames or a clean error, never a crash.
    let c = open_clip(&file, device(), true).unwrap();
    next_frame(&c);
    drop((a, b));
    let _ = std::fs::remove_file(&file); // Windows refuses while the file is open: fine too
    for _ in 0..60 {
        match c.frames.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                eprintln!("deleted under the player: {e:#}");
                break;
            }
            Err(_) => break,
        }
    }
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn h264_with_a_device_stays_on_the_gpu() {
    let p = open_clip(&fixture("h264_320x240.mp4"), device(), false).unwrap();
    assert_eq!(p.info.kind, DecoderKind::AvFoundation);
    for _ in 0..30 {
        let f = next_frame(&p);
        let FrameData::Gpu { frame } = &f.data else { panic!("frame {} is not on the GPU", f.index) };
        assert_eq!((frame.width, frame.height), (320, 240));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn staged_hap_frames_arrive_without_copies() {
    // With a device, HAP frames are decoded on the decoder thread straight into staging slots;
    // the render side only records a buffer → texture copy (no Vec, no write_texture).
    use evj_gpu::{BcFormat, Texture};
    use evj_media::hap::HapReader;
    let gpu = device().unwrap();
    let mut p = open_clip(&fixture("hap1_64x48_30f.mov"), Some(gpu.clone()), true).unwrap();
    assert_eq!(p.info.kind, DecoderKind::Hap);
    let mut consumer = p.staging.take().expect("a HAP clip with a device has a staging consumer");
    let tex = Texture::new_bc(&gpu, BcFormat::Bc1, 64, 48).unwrap();
    let mut reader = HapReader::open(&fixture("hap1_64x48_30f.mov")).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut want = 0;
    p.request(want, true);
    while seen.len() < 20 {
        let f = next_frame(&p);
        let FrameData::Staged { slot, format } = f.data else { panic!("frame {} did not come through a staging slot", f.index) };
        assert_eq!(format, evj_media::hap::HapFormat::Bc1);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        consumer.copy(&mut enc, slot, &tex).unwrap();
        gpu.queue.submit([enc.finish()]);
        consumer.after_submit();
        let mut expect = Vec::new();
        reader.read_frame(f.index as usize, &mut expect).unwrap();
        assert_eq!(read_bc1(&gpu, &tex), expect, "frame {}", f.index);
        seen.insert(f.index);
        if f.index == want {
            want += 1;
            p.request(want, true);
        }
    }
}

/// The BC1 blocks of a 64×48 texture (16 blocks of 8 bytes per row, 12 rows), read back tight.
#[cfg(target_os = "macos")]
fn read_bc1(g: &evj_gpu::Gpu, tex: &evj_gpu::Texture) -> Vec<u8> {
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 12,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = g.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(12) } },
        tex.tex.size(),
    );
    g.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    g.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buf.slice(..).get_mapped_range();
    data.chunks(256).flat_map(|r| r[..128].to_vec()).collect()
}

#[test]
fn anim_package_with_video_plays_on_mac() {
    // A slide package whose embedded video (decoded without a device, CPU frames) starts at 0.2 s.
    use evj_pptx::anim::package::{LayerSpec, Manifest, VideoSpec, write};
    let dir = std::env::temp_dir().join(format!("evj-anim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(fixture("h264_320x240.mp4"), dir.join("clip.mp4")).unwrap();
    let mut px = evj_pptx::tiny_skia::Pixmap::new(2, 2).unwrap();
    px.fill(evj_pptx::tiny_skia::Color::from_rgba8(0, 0, 255, 255));
    let m = Manifest {
        format: evj_pptx::anim::package::FORMAT,
        width: 320,
        height: 240,
        fps: 30.0,
        duration: 1.0,
        steps: vec![],
        transition: None,
        layers: vec![LayerSpec {
            image: "bg.png".into(),
            x: 0,
            y: 0,
            anchor: [0.0, 0.0, 320.0, 240.0],
            tracks: vec![],
            video: Some(VideoSpec { file: "clip.mp4".into(), start: 0.2, duration: 0.8, rect: [0.0, 0.0, 320.0, 240.0] }),
        }],
    };
    let pkg = dir.join("slide.evjanim");
    write(&pkg, &m, &[("bg.png".into(), evj_pptx::pngio::encode(&px, true).unwrap())]).unwrap();
    let p = open_clip(&pkg, device(), false).unwrap();
    assert_eq!(p.info.kind, DecoderKind::Slides);
    let (mut before, mut during) = (None, None);
    // Frames until the package ends.
    while let Msg::Frame(f) = p.frames.recv_timeout(Duration::from_secs(10)).expect("frame in time").expect("decode ok") {
        let FrameData::Bgra { data } = f.data else { panic!("slides are CPU frames") };
        assert_eq!(data.len(), 320 * 240 * 4);
        if f.pts < 0.15 && before.is_none() {
            before = Some(data);
        } else if f.pts > 0.5 && during.is_none() {
            during = Some(data);
        }
    }
    let (before, during) = (before.unwrap(), during.unwrap());
    // The video (testsrc2: many colours) covers the slide once it plays.
    let colours = |d: &[u8]| d.chunks(4).map(|p| (p[0] / 32, p[1] / 32, p[2] / 32)).collect::<std::collections::HashSet<_>>().len();
    assert!(colours(&during) > 8 && colours(&during) > colours(&before), "video not composited: {} colours before, {} during", colours(&before), colours(&during));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(all(target_os = "macos", feature = "ffmpeg"))]
#[test]
fn dnxhd_falls_back_to_ffmpeg_on_mac() {
    // DNxHR: AVFoundation (without Apple's Pro Video Formats) cannot decode it; FFmpeg does.
    let p = open_clip(&fixture("dnxhr_256x128.mov"), device(), true).unwrap();
    assert_eq!(p.info.kind, DecoderKind::Ffmpeg);
    assert_eq!((p.info.width, p.info.height), (256, 128));
    assert!(matches!(next_frame(&p).data, FrameData::Bgra { ref data } if data.len() == 256 * 128 * 4));
}

#[cfg(all(target_os = "macos", feature = "ffmpeg"))]
#[test]
fn a_video_with_sound_the_os_cannot_decode_still_shows_its_picture() {
    // DNxHR + PCM: the sound must not make it an audio-only clip (blank layer).
    let p = open_clip(&fixture("dnxhr_audio_256x128.mov"), device(), true).unwrap();
    assert_eq!(p.info.kind, DecoderKind::Ffmpeg);
    assert!(p.info.has_audio, "its sound still plays");
    assert!(matches!(next_frame(&p).data, FrameData::Bgra { ref data } if data.len() == 256 * 128 * 4));
}

#[cfg(all(target_os = "macos", not(feature = "ffmpeg")))]
#[test]
fn a_video_with_sound_and_no_decoder_is_an_error_not_audio_only() {
    let err = open_clip(&fixture("dnxhr_audio_256x128.mov"), device(), true).err().expect("no decoder for the picture");
    assert!(format!("{err:#}").contains("video"), "{err:#}");
}

#[cfg(target_os = "macos")]
#[test]
fn hap_keeps_playing_when_every_staging_slot_is_held() {
    // The engine may keep several frames (cache, scrubbing): with all 5 slots held, later
    // frames still arrive (as plain BC data) instead of the layer freezing.
    let p = open_clip(&fixture("hap1_64x48_30f.mov"), device(), true).unwrap();
    let mut held = Vec::new();
    for i in 0..12u64 {
        p.request(i, true);
        let start = std::time::Instant::now();
        let f = loop {
            match p.frames.recv_timeout(std::time::Duration::from_secs(2)) {
                Ok(Ok(Msg::Frame(f))) if f.index == i => break f,
                Ok(Ok(_)) => {}
                other => panic!("frame {i}: {:?} after {:?}", other.map(|_| ()), start.elapsed()),
            }
        };
        held.push(f); // never dropped: its slot stays taken
    }
    let staged = held.iter().filter(|f| matches!(f.data, FrameData::Staged { .. })).count();
    let plain = held.iter().filter(|f| matches!(f.data, FrameData::Bc { .. })).count();
    assert!(staged <= evj_gpu::DEFAULT_SLOTS && plain >= 12 - evj_gpu::DEFAULT_SLOTS, "staged {staged}, plain {plain}");
}
