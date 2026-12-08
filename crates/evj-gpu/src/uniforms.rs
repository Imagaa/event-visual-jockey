//! Per-draw shader parameters. wgpu applies `queue.write_buffer` at the next submit, so a
//! buffer written once per draw would give every draw of an encoder the *last* values. Each draw
//! therefore gets its own 256-byte slot in one buffer, bound with a dynamic offset.
use crate::Gpu;

pub struct UniformRing {
    buf: wgpu::Buffer,
    stride: u32,
    slots: u32,
    next: u32,
}

fn buffer(gpu: &Gpu, stride: u32, slots: u32) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("evj uniforms"),
        size: stride as u64 * slots as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl UniformRing {
    pub fn new(gpu: &Gpu, slots: u32) -> UniformRing {
        let stride = gpu.device.limits().min_uniform_buffer_offset_alignment.max(256);
        let slots = slots.max(1);
        UniformRing { buf: buffer(gpu, stride, slots), stride, slots, next: 0 }
    }

    /// Writes one draw's parameters into a fresh slot; returns its dynamic offset. Bind
    /// [`UniformRing::buffer`] *after* the push (a full ring is replaced by one twice the size;
    /// draws recorded earlier keep the old buffer alive).
    pub fn push(&mut self, gpu: &Gpu, bytes: &[u8]) -> u32 {
        assert!(bytes.len() <= self.stride as usize, "uniform block of {} bytes is larger than a slot", bytes.len());
        if self.next == self.slots {
            self.slots *= 2;
            self.buf = buffer(gpu, self.stride, self.slots);
        }
        let offset = self.next * self.stride;
        gpu.queue.write_buffer(&self.buf, offset as u64, bytes);
        self.next += 1;
        offset
    }

    /// Starts over at the first slot. Only once the encoder that used the previous slots has
    /// been submitted (the start of the next frame): before that, new values would overwrite them.
    pub fn reset(&mut self) {
        self.next = 0;
    }

    /// Slots per frame before the ring grows again.
    pub fn capacity(&self) -> u32 {
        self.slots
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buf
    }

    /// Layout entry for the ring's binding (`has_dynamic_offset`).
    pub fn layout_entry(binding: u32, visibility: wgpu::ShaderStages, size: u64) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(size) },
            count: None,
        }
    }

    /// The bind group entry for the ring's current buffer (one slot of `size` bytes, offset
    /// given at `set_bind_group`).
    pub fn entry(&self, binding: u32, size: u64) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.buf, offset: 0, size: wgpu::BufferSize::new(size) }),
        }
    }
}
