//! The per-OS layer every decoder thread starts with.
use evj_media::{DecoderKind, init_thread};

#[test]
fn init_thread_is_idempotent() {
    init_thread().unwrap();
    init_thread().unwrap();
    // From another thread too (decoder, audio and thumbnail threads each call it).
    std::thread::spawn(|| init_thread().unwrap()).join().unwrap();
}

#[test]
fn native_decoder_kind_exists_on_every_os() {
    // Thumbnail caches written on one OS are read back by name on the other.
    assert_ne!(DecoderKind::AvFoundation, DecoderKind::MediaFoundation);
}
