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
