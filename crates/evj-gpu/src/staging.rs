//! Upload ring for frames that change every frame (HAP): buffers that stay mapped, so the CPU
//! writes the frame straight into GPU-visible memory and the render thread only records a
//! `copy_buffer_to_texture` (M0: 0.02–0.03 ms per frame against 1.2–2.1 ms for
//! `queue.write_texture` of 4× HAP 1080p).
//!
//! Lifecycle of a slot: free (mapped) → `write` → filled → `copy_to` (unmapped, copy recorded)
//! → submit → `after_submit` (map requested) → free again once wgpu maps it (inside a later
//! `device.poll` / submit).
//!
//! With the decoder on its own thread, [`StagingRing::split`] gives it a [`StagingProducer`]: it
//! takes a free slot, writes the frame straight into the mapped memory at an upload-friendly row
//! pitch ([`staging_pitch`]) and publishes it as a [`Staged`] token, which travels with the frame
//! to the render thread's [`StagingConsumer`]. The render thread then only records one
//! `copy_buffer_to_texture` per frame — no memcpy, no `write_texture`.
//!
//! Upload memory is write-combined (Metal: `CPUCacheModeWriteCombined`; D3D12 upload heaps): writes
//! stream at memcpy speed, reads are ~35× slower (measured on the Intel Mac: 8 MiB written in
//! 0.5 ms, read back in 17.7 ms). Never decode *in place* there (snappy reads back what it wrote):
//! decode into ordinary memory, then write the result into the slot once.
use crate::{Gpu, Texture};
use anyhow::{Result, bail, ensure};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
    lost: Arc<AtomicBool>,
}

/// Bytes per row in a staging slot for rows of `row_bytes`: the alignment a buffer → texture copy
/// needs to be one command (256).
pub fn staging_pitch(row_bytes: u32) -> u32 {
    row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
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
        if self.lost.load(Ordering::SeqCst) {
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
        let (_, rows) = check_copy(dst, row_pitch, len)?;
        let buf = &self.bufs[slot];
        buf.unmap();
        record_copy(enc, buf, dst, row_pitch, rows);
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

impl StagingRing {
    /// Splits the ring for a decoder on another thread. Slots that are free (or filled but not
    /// copied) go to the producer; slots with the GPU or being mapped come back to it as usual.
    pub fn split(mut self) -> (StagingProducer, StagingConsumer) {
        self.collect();
        let (free_tx, free_rx) = channel();
        let mut in_flight = Vec::new();
        for (s, state) in self.state.iter().enumerate() {
            match state {
                State::Free | State::Filled(_) => {
                    let _ = free_tx.send(s);
                }
                State::InFlight => in_flight.push(s),
                // Its map callback reports to the old channel: forwarded by the consumer.
                State::Mapping => {}
            }
        }
        let producer = StagingProducer { bufs: self.bufs.clone(), slot_size: self.slot_size, free: free_rx, recycle: free_tx.clone(), lost: self.lost.clone() };
        let consumer = StagingConsumer { bufs: self.bufs, free: free_tx, in_flight, old_mapped: Some(self.mapped_rx), lost: self.lost };
        (producer, consumer)
    }
}

/// The decoder-thread end of a split [`StagingRing`].
pub struct StagingProducer {
    bufs: Vec<wgpu::Buffer>,
    slot_size: u64,
    free: Receiver<usize>,
    /// Hands slots back (unused slots, dropped tokens).
    recycle: Sender<usize>,
    lost: Arc<AtomicBool>,
}

/// A free slot, mapped and writable, owned by the producer until [`StagingProducer::publish`].
pub struct StagingSlot {
    index: usize,
    view: wgpu::BufferViewMut,
    recycle: Option<Sender<usize>>,
}

/// A frame in a staging slot, on its way to [`StagingConsumer::copy`]. Dropping it unused hands
/// the slot back to the producer (a frame the render thread skipped).
pub struct Staged {
    slot: usize,
    len: usize,
    row_pitch: u32,
    recycle: Option<Sender<usize>>,
}

impl std::fmt::Debug for Staged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Staged {{ slot: {}, len: {}, row_pitch: {} }}", self.slot, self.len, self.row_pitch)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Still mapped (never copied): straight back to the free list.
        if let Some(tx) = self.recycle.take() {
            let _ = tx.send(self.slot);
        }
    }
}

impl Staged {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn row_pitch(&self) -> u32 {
        self.row_pitch
    }
}

impl Drop for StagingSlot {
    fn drop(&mut self) {
        // Taken but never published.
        if let Some(tx) = self.recycle.take() {
            let _ = tx.send(self.index);
        }
    }
}

impl StagingSlot {
    /// Size of the slot in bytes.
    pub fn len(&self) -> usize {
        self.view.len()
    }
    pub fn is_empty(&self) -> bool {
        self.view.is_empty()
    }

    /// The slot's memory: write-only (it may be write-combined, see the module notes).
    pub fn bytes(&mut self) -> wgpu::WriteOnly<'_, [u8]> {
        self.view.slice(..)
    }

    /// Writes `src` — rows of `row_bytes`, tightly packed — into the slot `pitch` bytes apart.
    /// Returns the bytes the frame spans (`pitch × (rows − 1) + row_bytes`).
    pub fn write_rows(&mut self, src: &[u8], row_bytes: usize, pitch: usize) -> Result<usize> {
        ensure!(row_bytes > 0 && src.len().is_multiple_of(row_bytes), "{} bytes are not whole rows of {row_bytes}", src.len());
        ensure!(pitch >= row_bytes, "pitch {pitch} is less than one row ({row_bytes} bytes)");
        let rows = src.len() / row_bytes;
        ensure!(rows > 0, "no rows to write");
        let span = pitch * (rows - 1) + row_bytes;
        ensure!(span <= self.len(), "frame needs {span} bytes, the slot has {}", self.len());
        let mut dst = self.view.slice(..);
        if pitch == row_bytes {
            dst.slice(..src.len()).copy_from_slice(src);
        } else {
            for (r, row) in src.chunks_exact(row_bytes).enumerate() {
                dst.slice(r * pitch..r * pitch + row_bytes).copy_from_slice(row);
            }
        }
        Ok(span)
    }
}

impl StagingProducer {
    /// Bytes per slot.
    pub fn slot_size(&self) -> u64 {
        self.slot_size
    }

    /// A free slot, or None when every slot is still with the render thread / GPU (try again
    /// later) or the device is lost.
    pub fn slot(&mut self) -> Option<StagingSlot> {
        if self.lost.load(Ordering::SeqCst) {
            return None;
        }
        let index = self.free.try_recv().ok()?;
        let view = self.bufs[index].slice(..).get_mapped_range_mut();
        Some(StagingSlot { index, view, recycle: Some(self.recycle.clone()) })
    }

    /// The slot now holds a frame of `len` bytes with rows `row_pitch` apart.
    pub fn publish(&mut self, mut slot: StagingSlot, len: usize, row_pitch: u32) -> Staged {
        slot.recycle = None;
        let index = slot.index;
        drop(slot); // releases the mapped view: the consumer can unmap the buffer
        Staged { slot: index, len, row_pitch, recycle: Some(self.recycle.clone()) }
    }
}

/// The render-thread end of a split [`StagingRing`].
pub struct StagingConsumer {
    bufs: Vec<wgpu::Buffer>,
    free: Sender<usize>,
    in_flight: Vec<usize>,
    /// Map callbacks registered before the split report here.
    old_mapped: Option<Receiver<usize>>,
    lost: Arc<AtomicBool>,
}

impl StagingConsumer {
    /// Records the copy of `frame` into `dst` (a non-planar texture, whole picture). The slot
    /// returns to the producer after the submit ([`Self::after_submit`]).
    pub fn copy(&mut self, enc: &mut wgpu::CommandEncoder, mut frame: Staged, dst: &Texture) -> Result<()> {
        ensure!(!self.lost.load(Ordering::SeqCst), "staging: the GPU device was lost");
        let buf = self.bufs.get(frame.slot).ok_or_else(|| anyhow::anyhow!("staging slot {} is not from this ring", frame.slot))?;
        // Checked before anything changes: on error the token's drop hands the slot back.
        let (_, rows) = check_copy(dst, frame.row_pitch, frame.len)?;
        frame.recycle = None;
        buf.unmap();
        record_copy(enc, buf, dst, frame.row_pitch, rows);
        self.in_flight.push(frame.slot);
        Ok(())
    }

    /// Call after the submit that carries the copies: maps those slots again; each goes back to
    /// the producer once wgpu has mapped it (during a later `device.poll` or submit).
    pub fn after_submit(&mut self) {
        if let Some(rx) = &self.old_mapped {
            while let Ok(s) = rx.try_recv() {
                let _ = self.free.send(s);
            }
        }
        for s in self.in_flight.drain(..) {
            let tx = self.free.clone();
            self.bufs[s].slice(..).map_async(wgpu::MapMode::Write, move |r| {
                if r.is_ok() {
                    let _ = tx.send(s);
                }
            });
        }
    }
}

/// Validates a copy of `len` bytes at `row_pitch` into `dst`: (bytes per row, rows) of `dst`.
fn check_copy(dst: &Texture, row_pitch: u32, len: usize) -> Result<(u32, u32)> {
    ensure!(dst.uv.is_none(), "staging ring: NV12 textures are not supported");
    let f = dst.tex.format();
    let Some(block) = f.block_copy_size(None) else { bail!("staging ring: {f:?} cannot be copied") };
    let (bw, bh) = f.block_dimensions();
    let (row_bytes, rows) = (dst.tex.width().div_ceil(bw) * block, dst.tex.height().div_ceil(bh));
    ensure!(row_pitch >= row_bytes, "row pitch {row_pitch} is less than one row ({row_bytes} bytes)");
    ensure!(row_pitch.is_multiple_of(block), "row pitch {row_pitch} is not a whole number of {block}-byte blocks");
    let need = row_pitch as u64 * (rows as u64 - 1) + row_bytes as u64;
    ensure!(len as u64 >= need, "staging slot holds {len} bytes, the texture needs {need}");
    Ok((row_bytes, rows))
}

/// One copy command when the pitch allows it, else one per row of blocks.
fn record_copy(enc: &mut wgpu::CommandEncoder, buf: &wgpu::Buffer, dst: &Texture, row_pitch: u32, rows: u32) {
    let (_, bh) = dst.tex.format().block_dimensions();
    let w = dst.tex.width();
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
}
