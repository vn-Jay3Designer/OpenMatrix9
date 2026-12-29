// SPDX-License-Identifier: LGPL-2.1-or-later
//! The fonts installed on this computer: family, style and file of every face.
//!
//! A computer can have a thousand font files of several megabytes. Of each only the few small
//! tables that name the font are read, never the letters, and several files at a time.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use ttf_parser::{Face, RawFaceTables};

/// One installed font face: its file, the index in a collection, family and style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFace {
    pub path: PathBuf,
    pub index: u32,
    pub family: String,
    pub bold: bool,
    pub italic: bool,
}

/// Larger than any real table of names.
const MAX_TABLE: u32 = 16 << 20;
const MAX_FACES: u32 = 256;

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(w) = std::env::var("WINDIR") {
        dirs.push(PathBuf::from(w).join("Fonts"));
    }
    if let Ok(l) = std::env::var("LOCALAPPDATA") {
        dirs.push(PathBuf::from(l).join("Microsoft").join("Windows").join("Fonts"));
    }
    for d in ["/usr/share/fonts", "/usr/local/share/fonts", "/Library/Fonts", "/System/Library/Fonts"] {
        dirs.push(PathBuf::from(d));
    }
    if let Ok(h) = std::env::var("HOME") {
        dirs.push(PathBuf::from(h).join(".fonts"));
    }
    dirs
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
            && !p.is_dir()
        {
            out.push(p);
        } else if depth > 0 && p.is_dir() {
            walk(&p, depth - 1, out);
        }
    }
}

fn read_at(file: &mut File, at: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut data = vec![0; len];
    file.read_exact(&mut data).ok()?;
    Some(data)
}

fn be32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Where each face of the file starts: one at 0, or those of a collection.
fn face_offsets(file: &mut File) -> Option<Vec<u32>> {
    let head = read_at(file, 0, 12)?;
    if &head[..4] != b"ttcf" {
        return Some(vec![0]);
    }
    let count = be32(&head, 8).min(MAX_FACES) as usize;
    let table = read_at(file, 12, count * 4)?;
    Some((0..count).map(|i| be32(&table, i * 4)).collect())
}

fn read_face(file: &mut File, path: &Path, index: u32, offset: u32) -> Option<FontFace> {
    let head = read_at(file, u64::from(offset), 12)?;
    if !matches!(be32(&head, 0), 0x0001_0000 | 0x4F54_544F | 0x7472_7565) {
        return None;
    }
    let count = usize::from(u16::from_be_bytes([head[4], head[5]]));
    let records = read_at(file, u64::from(offset) + 12, count * 16)?;
    let mut table = |tag: &[u8; 4]| {
        let record = records.chunks_exact(16).find(|r| &r[..4] == tag)?;
        let len = be32(record, 12);
        (len <= MAX_TABLE).then(|| read_at(file, u64::from(be32(record, 8)), len as usize)).flatten()
    };
    let (head, hhea, maxp) = (table(b"head")?, table(b"hhea")?, table(b"maxp")?);
    let (names, os2, post) = (table(b"name")?, table(b"OS/2"), table(b"post"));
    let face = Face::from_raw_tables(RawFaceTables {
        head: &head,
        hhea: &hhea,
        maxp: &maxp,
        name: Some(&names),
        os2: os2.as_deref(),
        post: post.as_deref(),
        ..Default::default()
    })
    .ok()?;
    let name = |id: u16| {
        face.names().into_iter().filter(|n| n.name_id == id && n.is_unicode()).find_map(|n| n.to_string())
    };
    let family = name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY).or_else(|| name(ttf_parser::name_id::FAMILY))?;
    Some(FontFace {
        path: path.to_owned(),
        index,
        family,
        bold: face.is_bold(),
        italic: face.is_italic() || face.is_oblique(),
    })
}

/// The faces in one font file.
pub fn faces_in(path: &Path) -> Vec<FontFace> {
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    let offsets = face_offsets(&mut file).unwrap_or_default();
    offsets.iter().enumerate().filter_map(|(i, offset)| read_face(&mut file, path, i as u32, *offset)).collect()
}

/// Reads the font folders now; [`installed`] keeps the answer.
pub fn read_installed() -> Vec<FontFace> {
    let mut files = Vec::new();
    for d in font_dirs() {
        walk(&d, 4, &mut files);
    }
    let workers = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8).min(files.len());
    let next = AtomicUsize::new(0);
    let read = || {
        let mut own = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(path) = files.get(i) else { return own };
            own.push((i, faces_in(path)));
        }
    };
    let mut found: Vec<(usize, Vec<FontFace>)> = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..workers).map(|_| scope.spawn(read)).collect();
        jobs.into_iter().flat_map(|job| job.join().unwrap_or_default()).collect()
    });
    found.sort_by_key(|(i, _)| *i);
    found.into_iter().flat_map(|(_, faces)| faces).collect()
}

/// Every installed font face (read once).
pub fn installed() -> &'static [FontFace] {
    static FACES: OnceLock<Vec<FontFace>> = OnceLock::new();
    FACES.get_or_init(read_installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same faces as reading every file whole, as it was done before.
    #[test]
    fn the_small_tables_name_the_same_faces_as_the_whole_file() {
        let mut files = Vec::new();
        for d in font_dirs() {
            walk(&d, 4, &mut files);
        }
        for path in &files {
            let data = std::fs::read(path).unwrap();
            let mut whole = Vec::new();
            for index in 0..ttf_parser::fonts_in_collection(&data).unwrap_or(1) {
                let Ok(face) = Face::parse(&data, index) else { continue };
                let name = |id: u16| {
                    face.names().into_iter().filter(|n| n.name_id == id && n.is_unicode()).find_map(|n| n.to_string())
                };
                let Some(family) = name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY).or_else(|| name(ttf_parser::name_id::FAMILY))
                else { continue };
                whole.push(FontFace {
                    path: path.clone(), index, family, bold: face.is_bold(), italic: face.is_italic() || face.is_oblique(),
                });
            }
            assert_eq!(faces_in(path), whole, "{}", path.display());
        }
    }

    #[test]
    fn a_broken_file_has_no_faces() {
        let path = std::env::temp_dir().join(format!("om9-broken-{}.ttf", std::process::id()));
        for data in [&b""[..], b"ttcf\0\x01\0\0\xff\xff\xff\xff", b"\0\x01\0\0\xff\xff\0\0\0\0\0\0", &[0xff; 64]] {
            std::fs::write(&path, data).unwrap();
            assert!(faces_in(&path).is_empty());
        }
        std::fs::remove_file(&path).unwrap();
    }
}
