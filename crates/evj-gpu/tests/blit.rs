mod common;
use evj_gpu::{BcFormat, Blitter, FixedBlend, Gpu, RenderTarget, Shade, StagingRing, Texture, UniformRing};

const ALL: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

fn encoder(g: &Gpu) -> wgpu::CommandEncoder {
    g.device.create_command_encoder(&Default::default())
}

fn clear(enc: &mut wgpu::CommandEncoder, rt: &RenderTarget, c: wgpu::Color) {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("test clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &rt.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(c), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
}

fn blit(g: &Gpu, tex: &Texture, shade: Shade, w: u32, h: u32) -> Vec<u8> {
    let rt = RenderTarget::new(g, w, h).unwrap();
    let mut b = Blitter::new(g).unwrap();
    let mut enc = encoder(g);
    b.draw(g, &mut enc, tex, shade, &rt.view, [0.0, 0.0, w as f32, h as f32], ALL, None);
    g.queue.submit([enc.finish()]);
    rt.readback(g).unwrap()
}

fn blit_one_block(format: BcFormat, block: &[u8], shade: Shade) -> Vec<u8> {
    let g = common::gpu();
    let tex = Texture::new_bc(&g, format, 4, 4).unwrap();
    tex.upload(&g, block, block.len() as u32).unwrap();
    blit(&g, &tex, shade, 4, 4)
}

#[test]
fn bc1_red_block_renders_red() {
    // color0 = 0xF800 (red), color1 = 0, all indices 0
    let px = blit_one_block(BcFormat::Bc1, &[0x00, 0xF8, 0, 0, 0, 0, 0, 0], Shade::Rgba);
    assert!(px.chunks(4).all(|p| p == [255, 0, 0, 255]), "{px:?}");
}

#[test]
fn ycocg_block_converts_to_rgb() {
    // alpha (=Y) block: a0=200, a1=0, indices 0 → Y = 200/255
    // color block: color0 = R 16/31 (Co), G 32/63 (Cg), B 0 (scale) ; indices 0
    let c0: u16 = (16 << 11) | (32 << 5);
    let mut block = vec![200, 0, 0, 0, 0, 0, 0, 0];
    block.extend_from_slice(&c0.to_le_bytes());
    block.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let px = blit_one_block(BcFormat::Bc3, &block, Shade::YCoCg);

    let off = 128.0 / 255.0;
    let (co, cg, y) = (16.0 / 31.0 - off, 32.0 / 63.0 - off, 200.0 / 255.0);
    let want = [y + co - cg, y + cg, y - co - cg].map(|v: f64| (v * 255.0).round() as i32);
    for p in px.chunks(4) {
        for c in 0..3 {
            assert!((p[c] as i32 - want[c]).abs() <= 3, "{p:?} vs {want:?}");
        }
        assert_eq!(p[3], 255);
    }
}

fn nv12_pixel(bt709: bool) -> Vec<u8> {
    let g = common::gpu();
    let tex = Texture::new_nv12(&g, 4, 4).unwrap();
    // 4x4 luma rows (Y=180) followed by 2 rows of interleaved chroma (Cb=90, Cr=200), row pitch 4.
    let mut data = vec![180u8; 16];
    data.extend_from_slice(&[90, 200, 90, 200, 90, 200, 90, 200]);
    tex.upload(&g, &data, 4).unwrap();
    blit(&g, &tex, Shade::Nv12 { bt709 }, 4, 4)
}

fn expect_yuv(px: &[u8], (kr_cr, kg_cb, kg_cr, kb_cb): (f64, f64, f64, f64)) {
    // limited range: Y 16..235, C 16..240
    let (y, cb, cr) = ((180.0 - 16.0) / 219.0, (90.0 - 128.0) / 224.0, (200.0 - 128.0) / 224.0);
    let want = [y + kr_cr * cr, y - kg_cb * cb - kg_cr * cr, y + kb_cb * cb].map(|v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
    for p in px.chunks(4) {
        for c in 0..3 {
            assert!((p[c] as i32 - want[c]).abs() <= 2, "{p:?} vs {want:?}");
        }
        assert_eq!(p[3], 255);
    }
}

#[test]
fn nv12_bt709_limited_range() {
    expect_yuv(&nv12_pixel(true), (1.5748, 0.1873, 0.4681, 1.8556));
}

#[test]
fn nv12_bt601_limited_range() {
    expect_yuv(&nv12_pixel(false), (1.402, 0.344136, 0.714136, 1.772));
}

/// 4x1 source: red, green, blue, white.
fn rgbw(g: &Gpu) -> Texture {
    let tex = Texture::new_rgba(g, 4, 1).unwrap();
    tex.upload(g, &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255], 16).unwrap();
    tex
}

#[test]
fn draw_region_crops_the_source() {
    let g = common::gpu();
    let tex = rgbw(&g);
    let rt = RenderTarget::new(&g, 4, 2).unwrap();
    let mut b = Blitter::new(&g).unwrap();
    let mut enc = encoder(&g);
    // right half of the source (blue, white) stretched over the whole target
    b.draw(&g, &mut enc, &tex, Shade::Rgba, &rt.view, [0.0, 0.0, 4.0, 2.0], [0.5, 0.0, 0.5, 1.0], None);
    g.queue.submit([enc.finish()]);
    let px = rt.readback(&g).unwrap();
    let at = |x: usize| &px[x * 4..x * 4 + 3];
    assert!(at(0)[2] > 150 && at(0)[0] < 60, "left = blue {:?}", at(0));
    assert!(at(3).iter().all(|&c| c > 200), "right = white {:?}", at(3));
}

#[test]
fn viewports_beyond_the_target_are_clipped_not_refused() {
    let g = common::gpu();
    let tex = rgbw(&g);
    let rt = RenderTarget::new(&g, 8, 4).unwrap();
    let mut b = Blitter::new(&g).unwrap();
    let mut enc = encoder(&g);
    // Huge (far beyond wgpu's viewport limits), entirely outside, zero-sized: no validation error.
    b.draw(&g, &mut enc, &tex, Shade::Rgba, &rt.view, [-1e6, 0.0, 2e6 + 8.0, 4.0], [0.5, 0.0, 1e-9, 1.0], None);
    b.draw(&g, &mut enc, &tex, Shade::Rgba, &rt.view, [100.0, 0.0, 8.0, 4.0], ALL, None);
    b.draw(&g, &mut enc, &tex, Shade::Rgba, &rt.view, [0.0, 0.0, 0.0, 4.0], ALL, None);
    // 16 px wide, starting 4 px left of the target: pixels 0..8 show source u 0.25..0.75 (green, blue).
    b.draw(&g, &mut enc, &tex, Shade::Rgba, &rt.view, [-4.0, -2.0, 16.0, 8.0], ALL, None);
    g.queue.submit([enc.finish()]);
    let px = rt.readback(&g).unwrap();
    let at = |x: usize, y: usize| &px[(y * 8 + x) * 4..(y * 8 + x) * 4 + 3];
    assert!(at(2, 1)[1] > 200 && at(2, 1)[2] < 60, "x=2 green: {:?}", at(2, 1));
    assert!(at(5, 2)[2] > 200 && at(5, 2)[1] < 60, "x=5 blue: {:?}", at(5, 2));
}

#[test]
fn staging_upload_draws_like_write_texture() {
    let g = common::gpu();
    // 8x8 = 2x2 blocks: red, green / blue, black
    let block = |c: u16| {
        let mut b = c.to_le_bytes().to_vec();
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        b
    };
    let data: Vec<u8> = [0xF800u16, 0x07E0, 0x001F, 0x0000].iter().flat_map(|&c| block(c)).collect();
    let written = Texture::new_bc(&g, BcFormat::Bc1, 8, 8).unwrap();
    written.upload(&g, &data, 16).unwrap();
    let staged = Texture::new_bc(&g, BcFormat::Bc1, 8, 8).unwrap();
    let mut ring = StagingRing::new(&g, data.len() as u64, 2);
    let slot = ring.write(&data).unwrap();
    let mut enc = encoder(&g);
    ring.copy_to(&mut enc, slot, &staged, 16).unwrap();
    g.queue.submit([enc.finish()]);
    ring.after_submit();

    let px = blit(&g, &staged, Shade::Rgba, 8, 8);
    assert_eq!(px, blit(&g, &written, Shade::Rgba, 8, 8));
    let at = |x: usize, y: usize| px[(y * 8 + x) * 4..(y * 8 + x) * 4 + 3].to_vec();
    assert_eq!(at(1, 1), vec![255, 0, 0]);
    assert_eq!(at(6, 1), vec![0, 255, 0]);
    assert_eq!(at(1, 6), vec![0, 0, 255]);
}

fn red(g: &Gpu) -> Texture {
    let t = Texture::new_rgba(g, 2, 2).unwrap();
    t.upload(g, &[255, 0, 0, 255].repeat(4), 8).unwrap();
    t
}

#[test]
fn draws_in_one_encoder_keep_their_own_params() {
    let g = common::gpu();
    let src = red(&g);
    let rt = RenderTarget::new(&g, 8, 4).unwrap();
    let mut b = Blitter::new(&g).unwrap();
    let mut enc = encoder(&g);
    clear(&mut enc, &rt, wgpu::Color::BLACK);
    b.draw(&g, &mut enc, &src, Shade::Rgba, &rt.view, [0.0, 0.0, 4.0, 4.0], ALL, Some((FixedBlend::Alpha, 1.0)));
    b.draw(&g, &mut enc, &src, Shade::Rgba, &rt.view, [4.0, 0.0, 4.0, 4.0], ALL, Some((FixedBlend::Alpha, 0.5)));
    g.queue.submit([enc.finish()]);
    let px = rt.readback(&g).unwrap();
    let at = |x: usize, y: usize| &px[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4];
    for y in 0..4 {
        for (x, want) in [(1, 255), (6, 128)] {
            let p = at(x, y);
            assert!((p[0] as i32 - want).abs() <= 2 && p[1] <= 2 && p[2] <= 2, "({x},{y}) = {p:?}, want red {want}");
            assert_eq!(p[3], 255, "composition alpha is kept");
        }
    }
}

#[test]
fn many_draws_outgrow_the_uniform_ring() {
    // 300 one-pixel draws in one encoder, each with its own opacity: more than the ring's
    // first allocation, so it has to grow without disturbing the draws already recorded.
    let g = common::gpu();
    let white = Texture::new_rgba(&g, 1, 1).unwrap();
    white.upload(&g, &[255; 4], 4).unwrap();
    let (w, h) = (100u32, 3u32);
    let rt = RenderTarget::new(&g, w, h).unwrap();
    let mut b = Blitter::new(&g).unwrap();
    let mut enc = encoder(&g);
    clear(&mut enc, &rt, wgpu::Color::BLACK);
    for i in 0..w * h {
        let (x, y) = (i % w, i / w);
        let opacity = (i % 100) as f32 / 99.0;
        b.draw(&g, &mut enc, &white, Shade::Rgba, &rt.view, [x as f32, y as f32, 1.0, 1.0], ALL, Some((FixedBlend::Alpha, opacity)));
    }
    g.queue.submit([enc.finish()]);
    let px = rt.readback(&g).unwrap();
    for i in 0..(w * h) as usize {
        let want = ((i % 100) as f64 / 99.0 * 255.0).round() as i32;
        assert!((px[i * 4] as i32 - want).abs() <= 2, "draw {i}: {} want {want}", px[i * 4]);
    }
}

#[test]
fn uniform_ring_offsets_are_aligned_and_distinct() {
    let g = common::gpu();
    let mut ring = UniformRing::new(&g, 2);
    let align = g.device.limits().min_uniform_buffer_offset_alignment;
    let offs: Vec<u32> = (0..5).map(|i| ring.push(&g, &[i as u8; 16])).collect();
    assert!(offs.iter().all(|o| o % align == 0), "{offs:?}");
    // every push of a frame has its own slot, also across the growth
    for (i, a) in offs.iter().enumerate() {
        assert!(offs[i + 1..].iter().all(|b| b != a), "{offs:?}");
    }
    assert!(ring.capacity() >= 5, "grew to {}", ring.capacity());
    ring.reset();
    assert_eq!(ring.push(&g, &[0; 16]), 0);
}
