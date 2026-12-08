//! Upload ring for frames that change every frame (HAP): buffers that stay mapped, so the CPU
//! writes the frame straight into GPU-visible memory and the render thread only records a
//! `copy_buffer_to_texture` (M0: 0.02–0.03 ms per frame against 1.2–2.1 ms for
//! `queue.write_texture` of 4× HAP 1080p).
//!
//! Lifecycle of a slot: free (mapped) → `write` → filled → `copy_to` (unmapped, copy recorded)
//! → submit → `after_submit` (map requested) → free again once wgpu maps it (inside a later
//! `device.poll` / submit).
use crate::{Gpu, Texture};
use anyhow::{Result, bail, ensure};
use std::sync::mpsc::{Receiver, Sender, channel};

/// M0: a 3-deep ring left the decoder waiting under two outputs; 4–5 is the recommendation.
pub const DEFAULT_SLOTS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Free,
    Filled(usize),
    InFlight,
    Mapping,
}

pub struct StagingRing {
    bufs: Vec<wgpu::Buffer>,
    state: Vec<State>,
    slot_size: u64,
    mapped_tx: Sender<usize>,
    mapped_rx: Receiver<usize>,
    lost: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl StagingRing {
    /// `slots` buffers of at least `bytes_per_slot` bytes each, mapped and ready.
    pub fn new(gpu: &Gpu, bytes_per_slot: u64, slots: usize) -> StagingRing {
        let slot_size = bytes_per_slot.max(1).next_multiple_of(wgpu::MAP_ALIGNMENT);
        let bufs = (0..slots.max(1))
            .map(|_| {
                gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("evj staging"),
                    size: slot_size,
                    usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                })
            })
            .collect::<Vec<_>>();
        let (mapped_tx, mapped_rx) = channel();
        StagingRing { state: vec![State::Free; bufs.len()], bufs, slot_size, mapped_tx, mapped_rx, lost: gpu.lost_flag() }
    }

    pub fn slots(&self) -> usize {
        self.bufs.len()
    }

    /// Slots whose map finished since the last call become free.
    fn collect(&mut self) {
        while let Ok(s) = self.mapped_rx.try_recv() {
            if self.state[s] == State::Mapping {
                self.state[s] = State::Free;
            }
        }
    }

    /// Copies `data` into a free slot. None: every slot is still with the GPU (or being
    /// mapped again), or `data` is empty or larger than a slot.
    pub fn write(&mut self, data: &[u8]) -> Option<usize> {
        // The buffers of a lost device are gone: writing into their mapping would panic in wgpu.
        if self.lost.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        self.collect();
        if data.is_empty() || data.len() as u64 > self.slot_size {
            return None;
        }
        let slot = self.state.iter().position(|s| *s == State::Free)?;
        let end = (data.len() as u64).next_multiple_of(wgpu::MAP_ALIGNMENT).min(self.slot_size);
        self.bufs[slot].slice(..end).get_mapped_range_mut().slice(..data.len()).copy_from_slice(data);
        self.state[slot] = State::Filled(data.len());
        Some(slot)
    }

    /// A filled slot that will not be copied after all (the frame was skipped): free again.
    pub fn discard(&mut self, slot: usize) {
        if matches!(self.state.get(slot), Some(State::Filled(_))) {
            self.state[slot] = State::Free;
        }
    }

    /// Records the copy of a filled slot into `dst` (a non-planar texture, whole picture).
    /// `row_pitch`: bytes per row of the data (BC: per row of 4×4 blocks). Pitches that are not
    /// a multiple of 256 are copied one block row at a time.
    pub fn copy_to(&mut self, enc: &mut wgpu::CommandEncoder, slot: usize, dst: &Texture, row_pitch: u32) -> Result<()> {
        let Some(State::Filled(len)) = self.state.get(slot).copied() else { bail!("staging slot {slot} holds no frame") };
        ensure!(dst.uv.is_none(), "staging ring: NV12 textures are not supported");
        let f = dst.tex.format();
        let Some(block) = f.block_copy_size(None) else { bail!("staging ring: {f:?} cannot be copied") };
        let (bw, bh) = f.block_dimensions();
        let (w, h) = (dst.tex.width(), dst.tex.height());
        let (row_bytes, rows) = (w.div_ceil(bw) * block, h.div_ceil(bh));
        ensure!(row_pitch >= row_bytes, "row pitch {row_pitch} is less than one row ({row_bytes} bytes)");
        ensure!(row_pitch.is_multiple_of(block), "row pitch {row_pitch} is not a whole number of {block}-byte blocks");
        let need = row_pitch as u64 * (rows as u64 - 1) + row_bytes as u64;
        ensure!(len as u64 >= need, "staging slot holds {len} bytes, the texture needs {need}");
        let buf = &self.bufs[slot];
        buf.unmap();
        let copy = |enc: &mut wgpu::CommandEncoder, offset: u64, bytes_per_row: Option<u32>, y: u32, rows: u32| {
            enc.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo { buffer: buf, layout: wgpu::TexelCopyBufferLayout { offset, bytes_per_row, rows_per_image: Some(rows) } },
                wgpu::TexelCopyTextureInfo { texture: &dst.tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y, z: 0 }, aspect: wgpu::TextureAspect::All },
                wgpu::Extent3d { width: w, height: rows * bh, depth_or_array_layers: 1 },
            );
        };
        if row_pitch.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) {
            copy(enc, 0, Some(row_pitch), 0, rows);
        } else {
            for r in 0..rows {
                copy(enc, r as u64 * row_pitch as u64, None, r * bh, 1);
            }
        }
        self.state[slot] = State::InFlight;
        Ok(())
    }

    /// Call after the submit that carries the copies: maps those slots again. Each becomes
    /// free once wgpu has mapped it (during a later `device.poll` or submit).
    pub fn after_submit(&mut self) {
        for (s, state) in self.state.iter_mut().enumerate() {
            if *state != State::InFlight {
                continue;
            }
            *state = State::Mapping;
            let tx = self.mapped_tx.clone();
            self.bufs[s].slice(..).map_async(wgpu::MapMode::Write, move |r| {
                if r.is_ok() {
                    let _ = tx.send(s);
                }
            });
        }
    }
}
