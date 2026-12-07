//! Fonts embedded in a PPTX (`ppt/fonts/*.fntdata`): PowerPoint stores them as Embedded
//! OpenType (EOT), optionally XOR-"encrypted"; some writers store plain or obfuscated TTF.
//! MicroType Express (MTX) compressed EOT is not supported (the font falls back to a substitute).

fn is_sfnt(d: &[u8]) -> bool {
    d.len() > 12 && (d.starts_with(&[0, 1, 0, 0]) || d.starts_with(b"OTTO") || d.starts_with(b"true") || d.starts_with(b"ttcf"))
}

const EOT_MAGIC: u16 = 0x504C;
const FLAG_COMPRESSED: u32 = 0x4;
const FLAG_XOR: u32 = 0x1000_0000;

/// The sfnt (TTF/OTF) bytes of an embedded font part, if we can read it.
pub fn decode(d: &[u8]) -> Option<Vec<u8>> {
    if is_sfnt(d) {
        return Some(d.to_vec());
    }
    if let Some(f) = eot(d) {
        return Some(f);
    }
    // Obfuscated TTF (as Word's .odttf): the first 32 bytes XORed with a GUID key. Without the
    // key from the part name, try the common case where the key bytes are recoverable from the
    // known sfnt header is not possible in general — give up.
    None
}

fn u32le(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn eot(d: &[u8]) -> Option<Vec<u8>> {
    let total = u32le(d, 0)? as usize;
    let data_size = u32le(d, 4)? as usize;
    let version = u32le(d, 8)?;
    let flags = u32le(d, 12)?;
    let magic = u16::from_le_bytes(d.get(34..36)?.try_into().ok()?);
    if magic != EOT_MAGIC || !matches!(version, 0x0001_0000 | 0x0002_0001 | 0x0002_0002) {
        return None;
    }
    if flags & FLAG_COMPRESSED != 0 {
        return None;
    }
    let total = total.min(d.len());
    let start = total.checked_sub(data_size)?;
    let mut font = d.get(start..total)?.to_vec();
    if flags & FLAG_XOR != 0 {
        for b in &mut font {
            *b ^= 0x50;
        }
    }
    is_sfnt(&font).then_some(font)
}

/// De-obfuscates an ODTTF-style font with the GUID from its part name (`{…}.odttf`).
pub fn deobfuscate_guid(d: &[u8], guid: &str) -> Option<Vec<u8>> {
    let hex: String = guid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 || d.len() < 32 {
        return None;
    }
    let bytes: Vec<u8> = (0..16).filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect();
    // The key is the GUID's bytes in reverse string order.
    let key: Vec<u8> = bytes.iter().rev().copied().collect();
    let mut out = d.to_vec();
    for i in 0..32 {
        out[i] ^= key[i % 16];
    }
    is_sfnt(&out).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_ttf() -> Vec<u8> {
        let mut v = vec![0, 1, 0, 0];
        v.extend(std::iter::repeat_n(7u8, 60));
        v
    }

    fn eot_wrap(font: &[u8], xor: bool, compressed: bool) -> Vec<u8> {
        let mut h = Vec::new();
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&(font.len() as u32).to_le_bytes());
        h.extend_from_slice(&0x0002_0001u32.to_le_bytes());
        let flags = if xor { FLAG_XOR } else { 0 } | if compressed { FLAG_COMPRESSED } else { 0 };
        h.extend_from_slice(&flags.to_le_bytes());
        h.extend_from_slice(&[0; 10]);
        h.extend_from_slice(&[1, 0]);
        h.extend_from_slice(&400u32.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(&EOT_MAGIC.to_le_bytes());
        h.extend_from_slice(&[0; 40]);
        let body: Vec<u8> = if xor { font.iter().map(|b| b ^ 0x50).collect() } else { font.to_vec() };
        let total = (h.len() + body.len()) as u32;
        h[0..4].copy_from_slice(&total.to_le_bytes());
        [h, body].concat()
    }

    #[test]
    fn plain_eot_and_xor_eot() {
        let f = fake_ttf();
        assert_eq!(decode(&f).unwrap(), f);
        assert_eq!(decode(&eot_wrap(&f, false, false)).unwrap(), f);
        assert_eq!(decode(&eot_wrap(&f, true, false)).unwrap(), f);
        assert!(decode(&eot_wrap(&f, false, true)).is_none(), "MTX is not supported");
        assert!(decode(b"junk").is_none());
        let e = eot_wrap(&f, false, false);
        for cut in 0..e.len() {
            let _ = decode(&e[..cut]);
        }
    }

    #[test]
    fn guid_obfuscation_roundtrip() {
        let f = fake_ttf();
        let guid = "{01234567-89AB-CDEF-0123-456789ABCDEF}";
        let ob = {
            let hex: String = guid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            let key: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()).rev().collect();
            let mut o = f.clone();
            for i in 0..32 {
                o[i] ^= key[i % 16];
            }
            o
        };
        assert_eq!(deobfuscate_guid(&ob, guid).unwrap(), f);
    }
}
