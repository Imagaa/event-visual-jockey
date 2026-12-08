//! GPU time of a frame (timestamp queries), collected a few frames later so the CPU never waits.
//! Optional marks split the frame into stages (e.g. per layer, outputs, preview), as
//! `evj-render`'s D3D11 timer. Only where the device has `TIMESTAMP_QUERY` (Intel Macs do not:
//! M0 sampled submit-to-idle instead).
//!
//! Marks are written by empty compute passes with a beginning-of-pass timestamp, which needs only
//! `TIMESTAMP_QUERY` (not the `…_INSIDE_ENCODERS` extension).
use crate::Gpu;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

const SLOTS: usize = 4;
/// Marks per frame (begin + stages + end).
const MARKS: u32 = 16;
/// Resolve-buffer stride per slot (`QUERY_RESOLVE_BUFFER_ALIGNMENT`).
const STRIDE: u64 = 256;

const MAP_PENDING: u8 = 0;
const MAP_OK: u8 = 1;
const MAP_FAILED: u8 = 2;

enum State {
    Idle,
    /// end() recorded the resolve and copy; mapped at the next begin (after the submit).
    Recorded,
    Mapping(Arc<AtomicU8>),
}

struct Slot {
    read: wgpu::Buffer,
    used: u32,
    state: State,
}

pub struct GpuTimer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    slots: Vec<Slot>,
    next: usize,
    /// Nanoseconds per tick.
    period: f32,
    /// GPU milliseconds of the most recent frame that finished measuring.
    pub last_ms: Option<f32>,
    /// Milliseconds from the frame start to each mark of that frame.
    pub last_marks: Vec<f32>,
}

impl GpuTimer {
    /// None when the device has no timestamp queries.
    pub fn new(gpu: &Gpu) -> Option<GpuTimer> {
        if !gpu.has_timestamps() {
            return None;
        }
        let d = &gpu.device;
        let queries = d.create_query_set(&wgpu::QuerySetDescriptor { label: Some("evj timer"), ty: wgpu::QueryType::Timestamp, count: SLOTS as u32 * MARKS });
        let resolve = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("evj timer resolve"),
            size: STRIDE * SLOTS as u64,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let slots = (0..SLOTS)
            .map(|_| Slot {
                read: d.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("evj timer read"),
                    size: MARKS as u64 * wgpu::QUERY_SIZE as u64,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                used: 0,
                state: State::Idle,
            })
            .collect();
        Some(GpuTimer { queries, resolve, slots, next: 0, period: gpu.queue.get_timestamp_period(), last_ms: None, last_marks: Vec::new() })
    }

    /// Marks the start of the GPU work to measure. A slot still in flight is skipped (no stall):
    /// false, and the frame is not measured. Call at the start of a frame, after the previous
    /// frame's encoder was submitted.
    pub fn begin(&mut self, enc: &mut wgpu::CommandEncoder) -> bool {
        self.collect();
        let s = &mut self.slots[self.next];
        if !matches!(s.state, State::Idle) {
            return false;
        }
        s.used = 0;
        self.mark(enc);
        true
    }

    /// A stage boundary inside the measured frame (ignored past the mark limit).
    pub fn mark(&mut self, enc: &mut wgpu::CommandEncoder) {
        let s = &mut self.slots[self.next];
        if s.used < MARKS - 1 {
            write_timestamp(enc, &self.queries, self.next as u32 * MARKS + s.used);
            s.used += 1;
        }
    }

    pub fn end(&mut self, enc: &mut wgpu::CommandEncoder) {
        let slot = self.next;
        let s = &mut self.slots[slot];
        write_timestamp(enc, &self.queries, slot as u32 * MARKS + s.used);
        s.used += 1;
        let first = slot as u32 * MARKS;
        enc.resolve_query_set(&self.queries, first..first + s.used, &self.resolve, slot as u64 * STRIDE);
        enc.copy_buffer_to_buffer(&self.resolve, slot as u64 * STRIDE, &s.read, 0, s.used as u64 * wgpu::QUERY_SIZE as u64);
        s.state = State::Recorded;
        self.next = (self.next + 1) % SLOTS;
    }

    /// Maps slots whose frame was submitted and reads the ones that are mapped (no waiting).
    fn collect(&mut self) {
        for s in &mut self.slots {
            match &s.state {
                State::Recorded => {
                    let flag = Arc::new(AtomicU8::new(MAP_PENDING));
                    let f = flag.clone();
                    s.read.slice(..).map_async(wgpu::MapMode::Read, move |r| f.store(if r.is_ok() { MAP_OK } else { MAP_FAILED }, Ordering::SeqCst));
                    s.state = State::Mapping(flag);
                }
                State::Mapping(flag) => match flag.load(Ordering::SeqCst) {
                    MAP_PENDING => {}
                    MAP_OK => {
                        let ticks: Vec<u64> = {
                            let data = s.read.slice(..s.used as u64 * wgpu::QUERY_SIZE as u64).get_mapped_range();
                            data.as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect()
                        };
                        s.read.unmap();
                        s.state = State::Idle;
                        if ticks.len() >= 2 && ticks.windows(2).all(|w| w[1] >= w[0]) {
                            let ms = |t: u64| ((t - ticks[0]) as f64 * self.period as f64 / 1e6) as f32;
                            self.last_marks = ticks[1..].iter().map(|&t| ms(t)).collect();
                            self.last_ms = self.last_marks.last().copied();
                        }
                    }
                    _ => s.state = State::Idle,
                },
                State::Idle => {}
            }
        }
    }
}

fn write_timestamp(enc: &mut wgpu::CommandEncoder, queries: &wgpu::QuerySet, index: u32) {
    enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("evj timer mark"),
        timestamp_writes: Some(wgpu::ComputePassTimestampWrites { query_set: queries, beginning_of_pass_write_index: Some(index), end_of_pass_write_index: None }),
    });
}
