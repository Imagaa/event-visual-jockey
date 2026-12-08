mod common;
use evj_gpu::{BcFormat, DEFAULT_SLOTS, Gpu, RenderTarget, StagingRing, Texture, staging_pitch};

#[test]
fn padded_bc_texture_reports_visible_uv() {
    let g = common::gpu();
    let t = Texture::new_bc(&g, BcFormat::Bc1, 66, 50).unwrap();
    assert_eq!((t.width, t.height), (66, 50));
    assert_eq!((t.tex.width(), t.tex.height()), (68, 52), "allocated size padded to whole 4×4 blocks");
    assert!((t.uv_scale[0] - 66.0 / 68.0).abs() < 1e-6 && (t.uv_scale[1] - 50.0 / 52.0).abs() < 1e-6, "{:?}", t.uv_scale);
}

#[test]
fn odd_and_tiny_sizes() {
    let g = common::gpu();
    // A HAP frame that is not a multiple of 4.
    let t = Texture::new_bc(&g, BcFormat::Bc3, 1918, 1078).unwrap();
    assert!((t.uv_scale[0] - 1918.0 / 1920.0).abs() < 1e-6 && (t.uv_scale[1] - 1078.0 / 1080.0).abs() < 1e-6, "{:?}", t.uv_scale);
    let one = Texture::new_rgba(&g, 1, 1).unwrap();
    assert_eq!(one.uv_scale, [1.0, 1.0]);
    RenderTarget::new(&g, 1, 1).unwrap();

    // Empty or larger than the device allows: an error, never a wgpu validation panic.
    let limit = g.max_texture_size();
    assert!(Texture::new_rgba(&g, 0, 4).is_err());
    assert!(Texture::new_rgba(&g, 4, 0).is_err());
    assert!(Texture::new_rgba(&g, limit + 1, 4).is_err());
    assert!(Texture::new_bc(&g, BcFormat::Bc1, limit + 1, 4).is_err());
    assert!(Texture::new_bc(&g, BcFormat::Bc1, 0, 0).is_err());
    assert!(Texture::new_nv12(&g, 4, limit + 1).is_err());
    assert!(RenderTarget::new(&g, 0, 1).is_err());
    assert!(RenderTarget::new(&g, 16385.max(limit + 1), 1).is_err());
}

#[test]
fn upload_with_too_little_data_is_an_error() {
    let g = common::gpu();
    let t = Texture::new_rgba(&g, 4, 4).unwrap();
    assert!(t.upload(&g, &[0u8; 63], 16).is_err(), "one byte short");
    assert!(t.upload(&g, &[0u8; 64], 12).is_err(), "pitch below one row of pixels");
    t.upload(&g, &[0u8; 64], 16).unwrap();
    let bc = Texture::new_bc(&g, BcFormat::Bc1, 8, 8).unwrap();
    assert!(bc.upload(&g, &[0u8; 24], 16).is_err(), "2×2 blocks need 32 bytes");
    bc.upload(&g, &[0u8; 32], 16).unwrap();
    // NV12 with an odd width: the chroma rows (3 pairs = 6 bytes) do not fit a 5-byte pitch.
    let nv = Texture::new_nv12(&g, 5, 3).unwrap();
    assert!(nv.upload(&g, &[0u8; 5 * 3 + 5 * 2], 5).is_err());
    nv.upload(&g, &[0u8; 6 * 3 + 6 * 2], 6).unwrap();
}

fn pattern(w: u32, h: u32) -> Vec<u8> {
    (0..w * h).flat_map(|i| {
        let v = i as u8;
        [v, v ^ 0x55, v.wrapping_add(7), 255 - v]
    }).collect()
}

#[test]
fn readback_unaligned_widths_is_tight() {
    let g = common::gpu();
    for w in [1u32, 66, 1919] {
        let h = 3;
        let rt = RenderTarget::new(&g, w, h).unwrap();
        let px = pattern(w, h);
        g.queue.write_texture(
            rt.tex.as_image_copy(),
            &px,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let back = rt.readback(&g).unwrap();
        assert_eq!(back.len(), (w * h * 4) as usize, "width {w}");
        assert!(back == px, "width {w}: rows come back shifted or padded");
    }
}

#[test]
fn nv12_planes_have_half_size_uv() {
    let g = common::gpu();
    let t = Texture::new_nv12(&g, 5, 3).unwrap();
    assert_eq!((t.width, t.height), (5, 3));
    assert_eq!((t.tex.width(), t.tex.height(), t.tex.format()), (5, 3, wgpu::TextureFormat::R8Unorm));
    let (uv, _) = t.uv.as_ref().expect("NV12 has a chroma plane");
    assert_eq!((uv.width(), uv.height(), uv.format()), (3, 2, wgpu::TextureFormat::Rg8Unorm));
}

/// The 8 bytes of the single BC1 block of `tex`, read back through a buffer.
fn read_block(g: &Gpu, tex: &Texture) -> Vec<u8> {
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test read"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = g.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(1) } },
        wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
    );
    g.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    g.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    buf.slice(..8).get_mapped_range().to_vec()
}

#[test]
fn staging_ring_delivers_bytes_and_reuses_slots() {
    let g = common::gpu();
    let tex = Texture::new_bc(&g, BcFormat::Bc1, 4, 4).unwrap();
    let mut ring = StagingRing::new(&g, 8, 5);
    let mut used = Vec::new();
    for frame in 0..7u8 {
        let block = [frame, 0xF8 ^ frame, 1, 2, frame.wrapping_mul(31), 4, 5, frame];
        let slot = ring.write(&block).unwrap_or_else(|| panic!("frame {frame}: no free slot"));
        used.push(slot);
        let mut enc = g.device.create_command_encoder(&Default::default());
        ring.copy_to(&mut enc, slot, &tex, 8).unwrap();
        g.queue.submit([enc.finish()]);
        ring.after_submit();
        assert_eq!(read_block(&g, &tex), block, "frame {frame}");
    }
    assert!(used.iter().any(|s| used.iter().filter(|t| *t == s).count() > 1), "slots are reused: {used:?}");

    // Five frames in flight and never handed back: the sixth has nowhere to go.
    let mut ring = StagingRing::new(&g, 8, 5);
    let mut enc = g.device.create_command_encoder(&Default::default());
    for i in 0..5 {
        let slot = ring.write(&[i; 8]).expect("free slot");
        ring.copy_to(&mut enc, slot, &tex, 8).unwrap();
    }
    g.queue.submit([enc.finish()]);
    g.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(ring.write(&[9; 8]).is_none(), "all five slots are still with the GPU");
    ring.after_submit();
    g.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(ring.write(&[9; 8]).is_some(), "mapped again after the submit");
    assert!(ring.write(&[0; 9]).is_none(), "larger than a slot");
}

#[test]
fn staging_ring_repitches_unaligned_rows() {
    // 100×8 BC1: 25 blocks × 8 bytes = 200 bytes per block row (not a multiple of 256).
    let g = common::gpu();
    let tex = Texture::new_bc(&g, BcFormat::Bc1, 100, 8).unwrap();
    let data: Vec<u8> = (0..400u32).map(|i| (i * 7 % 251) as u8).collect();
    let mut ring = StagingRing::new(&g, data.len() as u64, 2);
    let slot = ring.write(&data).unwrap();
    let mut enc = g.device.create_command_encoder(&Default::default());
    ring.copy_to(&mut enc, slot, &tex, 200).unwrap();
    g.queue.submit([enc.finish()]);
    // Read both block rows back (pitch 256).
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 512,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = g.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(2) } },
        wgpu::Extent3d { width: 100, height: 8, depth_or_array_layers: 1 },
    );
    g.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    g.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let got = buf.slice(..).get_mapped_range().to_vec();
    assert_eq!(&got[..200], &data[..200]);
    assert_eq!(&got[256..456], &data[200..]);
}

/// The BC bytes of a whole texture, `rows` block rows of `row_bytes`, read back tight.
fn read_bc(g: &Gpu, tex: &Texture, row_bytes: usize, rows: usize) -> Vec<u8> {
    let pitch = staging_pitch(row_bytes as u32) as usize;
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test read"),
        size: (pitch * rows) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = g.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch as u32), rows_per_image: Some(rows as u32) },
        },
        tex.tex.size(),
    );
    g.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    g.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buf.slice(..).get_mapped_range();
    data.chunks(pitch).flat_map(|r| r[..row_bytes].to_vec()).collect()
}

#[test]
fn split_ring_carries_frames_from_a_decoder_thread() {
    // 100×8 BC1: 200-byte block rows, written into the slots at the 256-byte staging pitch, so
    // the render thread records one copy per frame and copies no bytes itself.
    let g = common::gpu();
    let tex = Texture::new_bc(&g, BcFormat::Bc1, 100, 8).unwrap();
    const ROW: usize = 200;
    const ROWS: usize = 2;
    let (row, rows) = (ROW, ROWS);
    let pitch = staging_pitch(row as u32);
    assert_eq!(pitch, 256);
    let (mut producer, mut consumer) = StagingRing::new(&g, pitch as u64 * rows as u64, DEFAULT_SLOTS).split();
    let frame = |i: u32| -> Vec<u8> { (0..(ROW * ROWS) as u32).map(|b| (b * 7 + i * 13) as u8).collect() };
    let (tx, rx) = std::sync::mpsc::sync_channel(2);
    let decoder = std::thread::spawn(move || {
        for i in 0..20u32 {
            let mut slot = loop {
                match producer.slot() {
                    Some(s) => break s,
                    None => std::thread::sleep(std::time::Duration::from_millis(1)), // all with the GPU
                }
            };
            let len = slot.write_rows(&frame(i), row, pitch as usize).unwrap();
            assert_eq!(len, 456);
            if tx.send((i, producer.publish(slot, len, pitch))).is_err() {
                return;
            }
        }
    });
    let mut n = 0;
    for (i, staged) in rx {
        let mut enc = g.device.create_command_encoder(&Default::default());
        consumer.copy(&mut enc, staged, &tex).unwrap();
        g.queue.submit([enc.finish()]);
        consumer.after_submit();
        assert_eq!(read_bc(&g, &tex, row, rows), frame(i), "frame {i}"); // polls: the slot is mapped again
        n += 1;
    }
    decoder.join().unwrap();
    assert_eq!(n, 20);
}

#[test]
fn split_ring_slots_come_back_when_frames_are_skipped() {
    let g = common::gpu();
    let (mut p, mut c) = StagingRing::new(&g, 256, 2).split();
    let (a, b) = (p.slot().unwrap(), p.slot().unwrap());
    assert!(p.slot().is_none(), "two slots");
    let staged = p.publish(a, 8, 256);
    drop(b); // taken, never published
    let b = p.slot().expect("an unpublished slot comes back");
    drop(staged); // the render thread skipped this frame
    let a = p.slot().expect("a skipped frame's slot comes back");
    drop((a, b));
    // A copy that cannot be done (too little data for the texture) is an error and loses no slot.
    let s = p.slot().unwrap();
    let staged = p.publish(s, 8, 256);
    let big = Texture::new_bc(&g, BcFormat::Bc1, 64, 64).unwrap();
    let mut enc = g.device.create_command_encoder(&Default::default());
    assert!(c.copy(&mut enc, staged, &big).is_err());
    assert!(p.slot().is_some() && p.slot().is_some(), "both slots free again");
    // Rows wider than the pitch or than the slot are refused before anything is written.
    let mut s = p.slot().unwrap();
    assert!(s.write_rows(&[0u8; 16], 16, 8).is_err());
    assert!(s.write_rows(&[0u8; 512], 256, 256).is_err(), "two 256-byte rows do not fit 256 bytes");
}
