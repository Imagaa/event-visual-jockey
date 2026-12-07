//! OPC (zip) package access with hard limits: every part is read through a size cap, so
//! truncated archives, lying headers and zip bombs end in an error instead of a hang or OOM.
use anyhow::{Context, Result, bail};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

/// Bounds for reading untrusted packages.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Entries in the zip directory.
    pub max_entries: usize,
    /// One XML part, uncompressed.
    pub max_xml_bytes: u64,
    /// All XML parts together.
    pub max_total_xml: u64,
    /// One part read into memory (picture, font), uncompressed.
    pub max_media_bytes: u64,
    /// One part streamed to disk (embedded video).
    pub max_file_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_entries: 20_000, max_xml_bytes: 64 << 20, max_total_xml: 512 << 20, max_media_bytes: 256 << 20, max_file_bytes: 4 << 30 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rel {
    pub id: String,
    /// Last segment of the relationship type URI (`slide`, `image`, `slideLayout`, …).
    pub kind: String,
    /// Resolved part name (no leading slash) or the raw target when external.
    pub target: String,
    pub external: bool,
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// An opened package: XML parts are loaded eagerly (they are small and parsed many times),
/// binary parts on demand.
pub struct Package {
    zip: RefCell<zip::ZipArchive<Box<dyn ReadSeek>>>,
    /// lower-case part name → zip index.
    index: HashMap<String, usize>,
    /// Canonical part name → XML text.
    xml: HashMap<String, String>,
    /// lower-case → canonical names.
    names: HashMap<String, String>,
    limits: Limits,
}

fn is_xml_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    l.ends_with(".xml") || l.ends_with(".rels")
}

/// Strips the UTF-8 BOM and decodes UTF-16 documents (allowed by OPC).
fn decode_text(bytes: Vec<u8>) -> Option<String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(bytes[3..].to_vec()).ok();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let le = bytes[0] == 0xFF;
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        let s = String::from_utf16_lossy(&units);
        // The declaration still says UTF-16; roxmltree only reads UTF-8 text, so drop it.
        return Some(match s.strip_prefix("<?xml") {
            Some(rest) => rest.find("?>").map_or(s.clone(), |i| rest[i + 2..].to_string()),
            None => s,
        });
    }
    match String::from_utf8(bytes) {
        Ok(s) => Some(s),
        Err(e) => Some(String::from_utf8_lossy(e.as_bytes()).into_owned()),
    }
}

impl Package {
    pub fn open(path: &Path, limits: Limits) -> Result<Package> {
        let f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
        Self::from_reader(Box::new(std::io::BufReader::new(f)), limits)
    }

    pub fn from_bytes(bytes: Vec<u8>, limits: Limits) -> Result<Package> {
        Self::from_reader(Box::new(std::io::Cursor::new(bytes)), limits)
    }

    fn from_reader(r: Box<dyn ReadSeek>, limits: Limits) -> Result<Package> {
        let zip = zip::ZipArchive::new(r).context("not a PowerPoint file (the zip container cannot be read)")?;
        if zip.len() > limits.max_entries {
            bail!("the file has too many parts ({})", zip.len());
        }
        let mut index = HashMap::new();
        let mut names = HashMap::new();
        let mut xml_parts = Vec::new();
        for i in 0..zip.len() {
            let Some(Ok(name)) = zip.name_for_index(i) else { continue };
            let canon = name.trim_start_matches('/').replace('\\', "/");
            let lower = canon.to_ascii_lowercase();
            if index.contains_key(&lower) {
                continue;
            }
            index.insert(lower.clone(), i);
            names.insert(lower, canon.clone());
            if is_xml_name(&canon) {
                xml_parts.push((i, canon));
            }
        }
        let mut pkg = Package { zip: RefCell::new(zip), index, xml: HashMap::new(), names, limits };
        let mut total = 0u64;
        for (i, name) in xml_parts {
            let Ok(bytes) = pkg.read_index(i, limits.max_xml_bytes) else { continue };
            total += bytes.len() as u64;
            if total > limits.max_total_xml {
                bail!("the file's XML is too large");
            }
            if let Some(text) = decode_text(bytes) {
                pkg.xml.insert(name, text);
            }
        }
        if !pkg.has("ppt/presentation.xml") && pkg.main_part().is_none() {
            bail!("not a PowerPoint presentation (no ppt/presentation.xml)");
        }
        Ok(pkg)
    }

    fn read_index(&self, i: usize, cap: u64) -> Result<Vec<u8>> {
        let mut zip = self.zip.borrow_mut();
        let f = zip.by_index(i)?;
        if f.size() > cap {
            bail!("part {} is too large ({} bytes)", i, f.size());
        }
        let mut out = Vec::with_capacity(f.size().min(cap).min(64 << 20) as usize);
        // The header may lie: never read more than the cap.
        f.take(cap + 1).read_to_end(&mut out)?;
        if out.len() as u64 > cap {
            bail!("part is too large");
        }
        Ok(out)
    }

    /// The part name as stored (case preserved), if present.
    pub fn canonical(&self, name: &str) -> Option<&str> {
        self.names.get(&name.trim_start_matches('/').to_ascii_lowercase()).map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.canonical(name).is_some()
    }

    pub fn xml(&self, name: &str) -> Option<&str> {
        self.xml.get(self.canonical(name)?).map(String::as_str)
    }

    /// All XML parts (canonical name, text).
    pub fn xml_parts(&self) -> impl Iterator<Item = (&str, &str)> {
        self.xml.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// A binary part (media, fonts), capped at the media limit.
    pub fn bytes(&self, name: &str) -> Result<Vec<u8>> {
        let lower = name.trim_start_matches('/').to_ascii_lowercase();
        let Some(&i) = self.index.get(&lower) else { bail!("missing part {name}") };
        self.read_index(i, self.limits.max_media_bytes)
    }

    /// Streams a part into a file (embedded videos), capped at the file limit.
    pub fn copy_to(&self, name: &str, dest: &Path) -> Result<u64> {
        let lower = name.trim_start_matches('/').to_ascii_lowercase();
        let Some(&i) = self.index.get(&lower) else { bail!("missing part {name}") };
        let cap = self.limits.max_file_bytes;
        let mut zip = self.zip.borrow_mut();
        let f = zip.by_index(i)?;
        if f.size() > cap {
            bail!("part {name} is too large ({} bytes)", f.size());
        }
        let tmp = dest.with_extension("part");
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?);
        let n = std::io::copy(&mut f.take(cap + 1), &mut out)?;
        drop(out);
        if n > cap {
            let _ = std::fs::remove_file(&tmp);
            bail!("part {name} is too large");
        }
        std::fs::rename(&tmp, dest)?;
        Ok(n)
    }

    /// Uncompressed size claimed by the zip directory.
    pub fn size(&self, name: &str) -> Option<u64> {
        let i = *self.index.get(&name.trim_start_matches('/').to_ascii_lowercase())?;
        self.zip.borrow_mut().by_index_raw(i).ok().map(|f| f.size())
    }

    /// The main presentation part, from the package relationships.
    pub fn main_part(&self) -> Option<String> {
        self.rels("").into_iter().find(|r| r.kind == "officeDocument").map(|r| r.target)
    }

    /// Relationships of `part` ("" = the package).
    pub fn rels(&self, part: &str) -> Vec<Rel> {
        let rels_name = rels_path(part);
        let Some(text) = self.xml(&rels_name) else { return Vec::new() };
        let Ok(doc) = roxmltree::Document::parse_with_options(text, crate::xml::parse_options()) else { return Vec::new() };
        let base = part_dir(part);
        doc.root_element()
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
            .filter_map(|n| {
                let id = n.attribute("Id")?.to_string();
                let kind = n.attribute("Type").unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
                let raw = n.attribute("Target")?;
                let external = n.attribute("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External"));
                let target = if external { raw.to_string() } else { resolve(&base, raw) };
                Some(Rel { id, kind, target, external })
            })
            .collect()
    }
}

/// `ppt/slides/slide1.xml` → `ppt/slides/_rels/slide1.xml.rels`.
pub fn rels_path(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None if part.is_empty() => "_rels/.rels".to_string(),
        None => format!("_rels/{part}.rels"),
    }
}

fn part_dir(part: &str) -> String {
    part.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default()
}

/// Resolves a relative target against a directory, handling `..`, `.` and absolute targets.
pub fn resolve(base_dir: &str, target: &str) -> String {
    let target = target.replace('\\', "/");
    let target = target.split(['#', '?']).next().unwrap_or("");
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { base_dir.split('/').filter(|s| !s.is_empty()).collect() };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    // Percent-encoded names (spaces in media file names).
    if joined.contains('%') { percent_decode(&joined) } else { joined }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_targets() {
        assert_eq!(resolve("ppt/slides", "../slideLayouts/slideLayout1.xml"), "ppt/slideLayouts/slideLayout1.xml");
        assert_eq!(resolve("ppt/slides", "/ppt/media/image1.png"), "ppt/media/image1.png");
        assert_eq!(resolve("ppt", "slides/slide1.xml"), "ppt/slides/slide1.xml");
        assert_eq!(resolve("ppt/slides", "./x/../../media/a%20b.png"), "ppt/media/a b.png");
        assert_eq!(resolve("", "../../../etc/passwd"), "etc/passwd", "cannot climb above the root");
    }

    #[test]
    fn rels_paths() {
        assert_eq!(rels_path("ppt/slides/slide1.xml"), "ppt/slides/_rels/slide1.xml.rels");
        assert_eq!(rels_path(""), "_rels/.rels");
    }

    #[test]
    fn not_a_zip_is_an_error() {
        assert!(Package::from_bytes(b"hello".to_vec(), Limits::default()).is_err());
        assert!(Package::from_bytes(Vec::new(), Limits::default()).is_err());
    }

    #[test]
    fn decodes_utf16_and_bom() {
        assert_eq!(decode_text(vec![0xEF, 0xBB, 0xBF, b'<', b'a', b'/', b'>']).unwrap(), "<a/>");
        let mut u16le = vec![0xFF, 0xFE];
        for c in "<?xml version=\"1.0\" encoding=\"UTF-16\"?><a/>".encode_utf16() {
            u16le.extend_from_slice(&c.to_le_bytes());
        }
        assert_eq!(decode_text(u16le).unwrap(), "<a/>");
    }
}
