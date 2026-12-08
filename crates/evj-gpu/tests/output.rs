mod common;
use evj_gpu::{GpuTimer, Retry, acquire_policy};
use wgpu::CurrentSurfaceTexture as S;

#[test]
fn acquire_policy_reconfigures_lost_and_outdated() {
    assert_eq!(acquire_policy(&S::Lost), Retry::Reconfigure);
    assert_eq!(acquire_policy(&S::Outdated), Retry::Reconfigure);
    assert_eq!(acquire_policy(&S::Timeout), Retry::Skip);
    assert_eq!(acquire_policy(&S::Occluded), Retry::Skip);
    // wgpu 29 has no OutOfMemory here; a validation error while acquiring is the fatal case.
    assert_eq!(acquire_policy(&S::Validation), Retry::Fatal);
}

#[test]
fn timer_is_optional() {
    let g = common::gpu();
    let timer = GpuTimer::new(&g);
    assert_eq!(timer.is_none(), !g.has_timestamps());
    // Where the GPU has timestamps, a few frames give a frame time.
    if let Some(mut t) = timer {
        let rt = evj_gpu::RenderTarget::new(&g, 64, 64).unwrap();
        for _ in 0..8 {
            let mut enc = g.device.create_command_encoder(&Default::default());
            if t.begin(&mut enc) {
                enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &rt.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::RED), store: wgpu::StoreOp::Store },
                    })],
                    ..Default::default()
                });
                t.mark(&mut enc);
                t.end(&mut enc);
            }
            g.queue.submit([enc.finish()]);
            let _ = g.device.poll(wgpu::PollType::wait_indefinitely());
        }
        let ms = t.last_ms.expect("a measured frame");
        assert!((0.0..1000.0).contains(&ms), "{ms}");
        assert_eq!(t.last_marks.len(), 2);
    }
}

/// A real Metal surface without a window: a bare CAMetalLayer.
#[cfg(target_os = "macos")]
#[test]
fn a_metal_layer_surface_presents_and_resizes() {
    use evj_gpu::{Blitter, OutputSurface, Shade, Texture};
    use objc2_quartz_core::CAMetalLayer;
    let g = common::gpu();
    let layer = CAMetalLayer::new();
    let ptr = objc2::rc::Retained::as_ptr(&layer) as *mut std::ffi::c_void;
    let surface = unsafe { g.instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(ptr)) }.unwrap();
    let mut out = OutputSurface::from_surface(&g, surface, 64, 32).unwrap();
    assert!(matches!(out.format(), wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm), "{:?}", out.format());
    assert_eq!(out.size(), (64, 32));

    let red = Texture::new_rgba(&g, 2, 2).unwrap();
    red.upload(&g, &[255, 0, 0, 255].repeat(4), 8).unwrap();
    let mut blit = Blitter::new(&g).unwrap();
    for (w, h) in [(64, 32), (128, 48)] {
        out.resize(&g, w, h);
        let frame = out.acquire(&g).expect("a drawable");
        assert_eq!((frame.texture.width(), frame.texture.height()), (w, h));
        let view = frame.texture.create_view(&Default::default());
        let mut enc = g.device.create_command_encoder(&Default::default());
        blit.begin_frame();
        blit.draw(&g, &mut enc, &red, Shade::Rgba, &view, [0.0, 0.0, w as f32, h as f32], [0.0, 0.0, 1.0, 1.0], None);
        g.queue.submit([enc.finish()]);
        frame.present();
    }
    // Minimised windows report 0×0: the old size is kept.
    out.resize(&g, 0, 0);
    assert_eq!(out.size(), (128, 48));
    assert_eq!(out.last_status(), Retry::Present);
}
