//! Two ways to get HAP frames (BC blocks) into their texture, to be measured against each other:
//!
//! - `Write`: the decoder thread hands over a `Vec<u8>`; the render thread calls
//!   `queue.write_texture` (wgpu copies into its own staging memory, then to the texture).
//! - `Staging`: a ring of 3 `MAP_WRITE` buffers that stay mapped; the decoder thread writes the
//!   blocks straight into one, the render thread only records `copy_buffer_to_texture` and
//!   re-maps the buffer after the submit.
use crate::gpu::Gpu;
use crate::hap::HapFormat;
use crate::hap_tex::{bc_row_bytes, bc_size, upload_bc};
use anyhow::{Result, bail};
use std::str::FromStr;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upload {
    Write,
    Staging,
}

impl FromStr for Upload {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Upload> {
        match s {
            "write" => Ok(Upload::Write),
            "staging" => Ok(Upload::Staging),
            _ => bail!("--upload must be write or staging, not {s:?}"),
        }
    }
}

pub const RING: usize = 3;

/// One decoded frame on its way to the texture.
pub enum Payload {
    Bytes(Vec<u8>),
    Slot(usize),
}

/// Geometry of one padded BC frame.
#[derive(Clone, Copy)]
struct Layout {
    format: HapFormat,
    row: u32,
    pitch: u32,
    rows: u32,
}

impl Layout {
    fn new(format: HapFormat, w: u32, h: u32) -> Layout {
        let (bw, bh) = bc_size(w, h);
        let row = bc_row_bytes(format, bw);
        Layout { format, row, pitch: row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT), rows: bh / 4 }
    }
}

/// Creates the two ends for one HAP layer.
pub fn pair(gpu: &Gpu, mode: Upload, format: HapFormat, w: u32, h: u32) -> (Producer, Consumer) {
    let layout = Layout::new(format, w, h);
    let (recycle_tx, recycle_rx) = channel();
    let (free_tx, free_rx) = channel();
    let ring: Arc<Vec<wgpu::Buffer>> = Arc::new(if mode == Upload::Staging {
        (0..RING)
            .map(|i| {
                free_tx.send(i).unwrap();
                gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("hap staging"),
                    size: (layout.pitch * layout.rows) as u64,
                    usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                })
            })
            .collect()
    } else {
        Vec::new()
    });
    (
        Producer { mode, layout, recycle_rx, free_rx, ring: ring.clone(), tmp: Vec::new() },
        Consumer { mode, layout, recycle_tx, free_tx, ring, remap: Vec::new() },
    )
}

/// Decoder-thread end.
pub struct Producer {
    mode: Upload,
    layout: Layout,
    recycle_rx: Receiver<Vec<u8>>,
    free_rx: Receiver<usize>,
    ring: Arc<Vec<wgpu::Buffer>>,
    tmp: Vec<u8>,
}

impl Producer {
    /// `fill` decodes one frame into the buffer it is given. `None`: `stop` was raised while
    /// waiting for a free staging buffer.
    pub fn produce(&mut self, stop: &AtomicBool, fill: impl FnOnce(&mut Vec<u8>) -> Result<()>) -> Result<Option<Payload>> {
        match self.mode {
            Upload::Write => {
                let mut buf = self.recycle_rx.try_recv().unwrap_or_default();
                fill(&mut buf)?;
                Ok(Some(Payload::Bytes(buf)))
            }
            Upload::Staging => {
                let slot = loop {
                    if stop.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    match self.free_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(s) => break s,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return Ok(None),
                    }
                };
                fill(&mut self.tmp)?;
                let (buf, l) = (&self.ring[slot], self.layout);
                if l.pitch == l.row {
                    buf.slice(..).get_mapped_range_mut().copy_from_slice(&self.tmp);
                } else {
                    for r in 0..l.rows as u64 {
                        let (dst, src) = (r * l.pitch as u64, r as usize * l.row as usize);
                        buf.slice(dst..dst + l.row as u64).get_mapped_range_mut().copy_from_slice(&self.tmp[src..src + l.row as usize]);
                    }
                }
                Ok(Some(Payload::Slot(slot)))
            }
        }
    }
}

/// Render-thread end.
pub struct Consumer {
    mode: Upload,
    layout: Layout,
    recycle_tx: Sender<Vec<u8>>,
    free_tx: Sender<usize>,
    ring: Arc<Vec<wgpu::Buffer>>,
    remap: Vec<usize>,
}

impl Consumer {
    pub fn mode(&self) -> Upload {
        self.mode
    }

    /// Puts `p` into `tex`: `Write` uploads now, `Staging` records a copy into `enc`.
    pub fn upload(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, tex: &wgpu::Texture, p: Payload) {
        match p {
            Payload::Bytes(b) => {
                upload_bc(gpu, tex, self.layout.format, &b);
                let _ = self.recycle_tx.send(b);
            }
            Payload::Slot(s) => {
                self.ring[s].unmap();
                enc.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo {
                        buffer: &self.ring[s],
                        layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.layout.pitch), rows_per_image: Some(self.layout.rows) },
                    },
                    tex.as_image_copy(),
                    wgpu::Extent3d { width: tex.width(), height: tex.height(), depth_or_array_layers: 1 },
                );
                self.remap.push(s);
            }
        }
    }

    /// A frame that was skipped (the render thread was late): give its buffer back unused.
    pub fn discard(&mut self, p: Payload) {
        match p {
            Payload::Bytes(b) => {
                let _ = self.recycle_tx.send(b);
            }
            Payload::Slot(s) => {
                let _ = self.free_tx.send(s);
            }
        }
    }

    /// After the submit that used the copies: map the buffers again; each returns to the decoder
    /// once mapped (the callback runs inside `device.poll`).
    pub fn after_submit(&mut self) {
        for s in self.remap.drain(..) {
            let tx = self.free_tx.clone();
            self.ring[s].slice(..).map_async(wgpu::MapMode::Write, move |r| {
                if r.is_ok() {
                    let _ = tx.send(s);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blit::BlitKind;
    use crate::hap_tex::tests::blit_to_rgba;
    use crate::hap_tex::{bc_texture, uv_scale};

    /// Both paths put the same frame into the texture, including a width whose rows need re-pitching.
    #[test]
    fn write_and_staging_give_the_same_texture() {
        let gpu = Gpu::new().unwrap();
        let (w, h) = (100, 20); // 25 BC1 blocks = 200 bytes per row: staging pitch 256
        let blocks = (w / 4 * h / 4) as usize;
        let data: Vec<u8> = (0..blocks).flat_map(|i| if i % 2 == 0 { [0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0] } else { [0x1F, 0, 0x1F, 0, 0, 0, 0, 0] }).collect();
        let stop = AtomicBool::new(false);
        let mut out = Vec::new();
        for mode in [Upload::Write, Upload::Staging] {
            let (mut prod, mut cons) = pair(&gpu, mode, HapFormat::Bc1, w, h);
            let tex = bc_texture(&gpu, HapFormat::Bc1, w, h);
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            for _ in 0..5 {
                let p = prod
                    .produce(&stop, |b| {
                        b.clear();
                        b.extend_from_slice(&data);
                        Ok(())
                    })
                    .unwrap()
                    .unwrap();
                cons.upload(&gpu, &mut enc, &tex, p);
                gpu.queue.submit([std::mem::replace(&mut enc, gpu.device.create_command_encoder(&Default::default())).finish()]);
                cons.after_submit();
                gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            }
            let view = tex.create_view(&Default::default());
            out.push(blit_to_rgba(&gpu, &[&view], BlitKind::Rgba, uv_scale(w, h), w, h));
        }
        assert_eq!(out[0], out[1]);
        assert_eq!(&out[0][..4], &[255, 0, 0, 255]);
        assert_eq!(&out[0][16..20], &[0, 0, 255, 255]);
    }
}
