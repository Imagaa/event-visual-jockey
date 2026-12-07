//! Animations: timeline parsing, package building / format, and the player.
pub mod blit;
pub mod build;
pub mod expr;
pub mod package;
pub mod player;
pub mod timing;

/// Length (seconds) of an MP4 / MOV / M4V file from its `mvhd` box.
pub fn mp4_duration(b: &[u8]) -> Option<f64> {
    fn boxes(b: &[u8], depth: u32) -> Option<f64> {
        let mut off = 0usize;
        let mut guard = 0;
        while off + 8 <= b.len() && guard < 10_000 {
            guard += 1;
            let size32 = u32::from_be_bytes(b[off..off + 4].try_into().ok()?) as u64;
            let kind = &b[off + 4..off + 8];
            let (size, head) = match size32 {
                1 => (u64::from_be_bytes(b.get(off + 8..off + 16)?.try_into().ok()?), 16),
                0 => ((b.len() - off) as u64, 8),
                s => (s, 8),
            };
            if size < head as u64 {
                return None;
            }
            let end = off.checked_add(size as usize)?.min(b.len());
            let body = b.get(off + head..end)?;
            match kind {
                b"moov" if depth == 0 => return boxes(body, 1),
                b"mvhd" => {
                    let v = *body.first()?;
                    let (ts, dur) = if v == 1 {
                        (u32::from_be_bytes(body.get(20..24)?.try_into().ok()?) as f64, u64::from_be_bytes(body.get(24..32)?.try_into().ok()?) as f64)
                    } else {
                        (u32::from_be_bytes(body.get(12..16)?.try_into().ok()?) as f64, u32::from_be_bytes(body.get(16..20)?.try_into().ok()?) as f64)
                    };
                    return (ts > 0.0).then(|| dur / ts).filter(|d| d.is_finite() && *d >= 0.0 && *d < 86_400.0);
                }
                _ => {}
            }
            off = end;
        }
        None
    }
    boxes(b, 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn mp4_duration_from_mvhd() {
        let mvhd = |ts: u32, dur: u32| {
            let mut body = vec![0u8; 4 + 8];
            body.extend_from_slice(&ts.to_be_bytes());
            body.extend_from_slice(&dur.to_be_bytes());
            body.extend_from_slice(&[0; 80]);
            let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            b.extend_from_slice(b"mvhd");
            b.extend(body);
            b
        };
        let inner = mvhd(600, 1500);
        let mut moov = ((inner.len() + 8) as u32).to_be_bytes().to_vec();
        moov.extend_from_slice(b"moov");
        moov.extend(inner);
        let mut file = vec![0, 0, 0, 16];
        file.extend_from_slice(b"ftypisom\0\0\0\0");
        file.extend(moov);
        assert_eq!(super::mp4_duration(&file), Some(2.5));
        for cut in 0..file.len() {
            let _ = super::mp4_duration(&file[..cut]);
        }
        assert_eq!(super::mp4_duration(b"junk"), None);
    }
}
