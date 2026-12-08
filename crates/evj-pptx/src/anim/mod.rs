//! Animations: timeline parsing, package building / format, and the player.
pub mod blit;
pub mod build;
pub mod expr;
pub mod package;
pub mod player;
pub mod timing;

/// Length (seconds) of a video file on disk: MP4 / MOV / M4V, AVI or ASF (WMV).
pub fn media_duration_file(path: &std::path::Path) -> Option<f64> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(256 << 10).read_to_end(&mut head).ok()?;
    if head.starts_with(b"RIFF") || head.starts_with(&ASF_HEADER) {
        return media_duration(&head);
    }
    mp4_duration_file(path)
}

const ASF_HEADER: [u8; 16] = [0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C];
const ASF_FILE_PROPERTIES: [u8; 16] = [0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65];

/// Length (seconds) from the start of an AVI or ASF (WMV / WMA) file; None when unknown.
pub fn media_duration(head: &[u8]) -> Option<f64> {
    let u32le = |o: usize| head.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let u64le = |o: usize| head.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()));
    if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"AVI ") {
        // Main AVI header: microseconds per frame, total frames.
        let at = head.windows(4).position(|w| w == b"avih")? + 8;
        let (us, frames) = (u32le(at)? as f64, u32le(at + 16)? as f64);
        let d = us * frames / 1e6;
        return (d > 0.0 && d.is_finite()).then_some(d);
    }
    if head.starts_with(&ASF_HEADER) {
        // File Properties Object: play duration (100 ns) at +64, preroll (ms) at +80.
        let at = head.windows(16).position(|w| w == ASF_FILE_PROPERTIES)?;
        let (play, preroll) = (u64le(at + 64)? as f64 / 1e7, u64le(at + 80)? as f64 / 1e3);
        let d = play - preroll;
        return (d > 0.0 && d.is_finite()).then_some(d);
    }
    None
}

/// Length (seconds) of an MP4 / MOV file on disk: walks the top-level boxes with seeks (the
/// `moov` box may sit after a large `mdat`) and parses `mvhd`.
pub fn mp4_duration_file(path: &std::path::Path) -> Option<f64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut off = 0u64;
    for _ in 0..10_000 {
        if off + 8 > len {
            return None;
        }
        f.seek(SeekFrom::Start(off)).ok()?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).ok()?;
        let size32 = u32::from_be_bytes(h[0..4].try_into().ok()?) as u64;
        let (size, head) = match size32 {
            1 => {
                f.read_exact(&mut h[8..16]).ok()?;
                (u64::from_be_bytes(h[8..16].try_into().ok()?), 16)
            }
            0 => (len - off, 8),
            s => (s, 8),
        };
        if size < head {
            return None;
        }
        if &h[4..8] == b"moov" {
            let body_len = (size - head).min(64 << 20);
            let mut body = vec![0u8; body_len as usize];
            f.read_exact(&mut body).ok()?;
            let mut wrapped = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            wrapped.extend_from_slice(b"moov");
            wrapped.extend(body);
            return mp4_duration(&wrapped);
        }
        off = off.checked_add(size)?;
    }
    None
}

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

    fn avi(us_per_frame: u32, frames: u32) -> Vec<u8> {
        let mut avih = vec![0u8; 56];
        avih[0..4].copy_from_slice(&us_per_frame.to_le_bytes());
        avih[16..20].copy_from_slice(&frames.to_le_bytes());
        let mut hdrl = b"hdrl".to_vec();
        hdrl.extend_from_slice(b"avih");
        hdrl.extend_from_slice(&(avih.len() as u32).to_le_bytes());
        hdrl.extend(avih);
        let mut list = b"LIST".to_vec();
        list.extend_from_slice(&(hdrl.len() as u32).to_le_bytes());
        list.extend(hdrl);
        let mut f = b"RIFF".to_vec();
        f.extend_from_slice(&((list.len() + 4) as u32).to_le_bytes());
        f.extend_from_slice(b"AVI ");
        f.extend(list);
        f
    }

    fn asf(play_100ns: u64, preroll_ms: u64) -> Vec<u8> {
        const HEADER: [u8; 16] = [0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C];
        const FILE_PROPS: [u8; 16] = [0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65];
        let mut fp = FILE_PROPS.to_vec();
        fp.extend_from_slice(&104u64.to_le_bytes());
        fp.extend_from_slice(&[0u8; 16 + 8 + 8 + 8]); // file id, size, date, packets
        fp.extend_from_slice(&play_100ns.to_le_bytes());
        fp.extend_from_slice(&0u64.to_le_bytes()); // send duration
        fp.extend_from_slice(&preroll_ms.to_le_bytes());
        fp.extend_from_slice(&[0u8; 16]); // flags, packet sizes, bitrate
        let mut f = HEADER.to_vec();
        f.extend_from_slice(&((30 + fp.len()) as u64).to_le_bytes());
        f.extend_from_slice(&1u32.to_le_bytes());
        f.extend_from_slice(&[1, 2]);
        f.extend(fp);
        f
    }

    #[test]
    fn avi_and_asf_durations() {
        assert_eq!(super::media_duration(&avi(40_000, 250)), Some(10.0), "25 fps × 250 frames");
        let d = super::media_duration(&asf(125_000_000 + 30_000_000, 3000)).unwrap();
        assert!((d - 12.5).abs() < 1e-9, "play duration minus preroll: {d}");
        for f in [avi(40_000, 250), asf(1, 0)] {
            for cut in 0..f.len() {
                let _ = super::media_duration(&f[..cut]);
            }
        }
        assert_eq!(super::media_duration(&avi(0, 0)), None, "no length is unknown, not zero");
        assert_eq!(super::media_duration(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn media_duration_file_reads_any_supported_container() {
        let dir = std::env::temp_dir().join(format!("evj-pptx-dur-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("clip.wmv");
        std::fs::write(&p, asf(50_000_000, 0)).unwrap();
        assert_eq!(super::media_duration_file(&p), Some(5.0));
        let p = dir.join("clip.avi");
        std::fs::write(&p, avi(33_367, 300)).unwrap();
        assert!((super::media_duration_file(&p).unwrap() - 10.0101).abs() < 1e-3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
