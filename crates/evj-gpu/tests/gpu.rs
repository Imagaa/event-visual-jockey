mod common;
use evj_gpu::display_adapters;
use std::time::{Duration, Instant};

#[test]
fn device_has_bc_and_a_name() {
    let g = common::gpu();
    assert!(g.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC));
    assert!(!g.adapter_name().is_empty());
    assert!(!g.lost());
    // Timestamps are optional: whatever the adapter offers, the device either has them or not.
    assert_eq!(g.has_timestamps(), g.device.features().contains(wgpu::Features::TIMESTAMP_QUERY));
}

#[test]
fn adapters_are_listed() {
    let list = display_adapters();
    assert!(!list.is_empty());
    assert!(list.iter().all(|(name, backend)| !name.is_empty() && !backend.is_empty()), "{list:?}");
}

#[test]
fn a_destroyed_device_reports_lost() {
    let g = common::gpu();
    g.device.destroy();
    let _ = g.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(1)) });
    let start = Instant::now();
    while !g.lost() && start.elapsed() < Duration::from_secs(2) {
        let _ = g.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(g.lost(), "device-lost callback did not fire within 2 s");
}

/// Counts wgpu errors no error scope caught (they would otherwise go to Gpu's handler).
fn count_errors(g: &evj_gpu::Gpu) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = n.clone();
    g.device.on_uncaptured_error(std::sync::Arc::new(move |e: wgpu::Error| {
        eprintln!("uncaptured wgpu error: {e}");
        c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    n
}

fn destroy_and_wait(g: &evj_gpu::Gpu) {
    g.device.destroy();
    let start = Instant::now();
    while !g.lost() && start.elapsed() < Duration::from_secs(2) {
        let _ = g.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(g.lost());
}

#[test]
fn a_full_frame_after_device_loss_does_not_panic() {
    use evj_gpu::{Compositor, RenderTarget, Shade, StagingRing, Texture};
    let g = common::gpu();
    let src = Texture::new_rgba(&g, 4, 4).unwrap();
    let mut comp = Compositor::new(&g, 4, 4).unwrap();
    let mut ring = StagingRing::new(&g, 64, 2);
    let (mut producer, _consumer) = StagingRing::new(&g, 64, 2).split();
    destroy_and_wait(&g);
    assert!(producer.slot().is_none(), "a decoder gets no slot of a lost device");
    // New resources: errors, not panics.
    assert!(Texture::new_rgba(&g, 4, 4).is_err());
    assert!(RenderTarget::new(&g, 4, 4).is_err());
    assert!(ring.write(&[0u8; 8]).is_none(), "nothing is written into a lost device's buffers");
    // A frame with the old resources: wgpu errors are reported, never a panic.
    let mut enc = g.device.create_command_encoder(&Default::default());
    comp.begin(&mut enc);
    comp.layer(&g, &mut enc, &src, Shade::Rgba, [0.0, 0.0, 4.0, 4.0], 0, 1.0);
    comp.layer(&g, &mut enc, &src, Shade::Rgba, [0.0, 0.0, 4.0, 4.0], 4, 0.5);
    g.queue.submit([enc.finish()]);
    assert!(comp.output().readback(&g).is_err());
}

#[test]
fn reading_the_texture_a_draw_writes_is_skipped_not_an_error() {
    use evj_gpu::{Blitter, Compositor, RenderTarget, Shade};
    let g = common::gpu();
    let errors = count_errors(&g);
    let rt = RenderTarget::new(&g, 4, 4).unwrap();
    let mut blit = Blitter::new(&g).unwrap();
    let mut comp = Compositor::new(&g, 4, 4).unwrap();
    let other = RenderTarget::new(&g, 4, 4).unwrap();
    let mut enc = g.device.create_command_encoder(&Default::default());
    blit.draw(&g, &mut enc, &rt.as_texture(), Shade::Rgba, &rt.view, [0.0, 0.0, 4.0, 4.0], [0.0, 0.0, 1.0, 1.0], None);
    comp.begin(&mut enc);
    let first = comp.output().as_texture();
    comp.blend(&g, &mut enc, &other.as_texture(), 0, 1.0);
    // `first` is now the target the next blend writes: reading it there is a hazard.
    comp.blend(&g, &mut enc, &first, 0, 1.0);
    g.queue.submit([enc.finish()]);
    let _ = g.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(5)) });
    assert_eq!(errors.load(std::sync::atomic::Ordering::SeqCst), 0);
}
