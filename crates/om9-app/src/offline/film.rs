// SPDX-License-Identifier: LGPL-2.1-or-later
//! A film file made of JPEG pictures (AVI, Motion JPEG), which plays without extra software.
use om9_core::{Error, Result};
use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
};

/// Readers of this file format stop at two gigabytes.
const MAX_BYTES: u64 = 2_000_000_000;
/// Bytes before the first picture.
const HEADER: u32 = 224;

pub(super) struct Film {
    file: BufWriter<File>,
    size: [u32; 2],
    fps: u32,
    quality: u8,
    /// Place and length of each picture.
    index: Vec<[u32; 2]>,
    at: u64,
}

fn io(e: impl std::fmt::Display) -> Error {
    Error::Io(e.to_string())
}

impl Film {
    /// `quality` runs from 1 (best) to 10.
    pub fn create(path: &Path, size: [u32; 2], fps: u32, quality: u32) -> Result<Self> {
        let mut file = BufWriter::new(File::create_new(path).map_err(io)?);
        file.write_all(&[0; HEADER as usize]).map_err(io)?;
        let quality = (100 - 7 * (quality.clamp(1, 10) - 1)) as u8;
        Ok(Self { file, size, fps, quality, index: Vec::new(), at: u64::from(HEADER) })
    }

    pub fn add(&mut self, rgb: &[u8]) -> Result<()> {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, self.quality)
            .encode(rgb, self.size[0], self.size[1], image::ExtendedColorType::Rgb8)
            .map_err(io)?;
        let length = jpeg.len() as u64;
        if self.at + length + 16 * (self.index.len() as u64 + 2) > MAX_BYTES {
            return Err(Error::Budget("film size: use fewer frames or a smaller picture"));
        }
        self.index.push([(self.at - u64::from(HEADER)) as u32 + 4, length as u32]);
        self.file.write_all(b"00dc").map_err(io)?;
        self.file.write_all(&(length as u32).to_le_bytes()).map_err(io)?;
        self.file.write_all(&jpeg).map_err(io)?;
        if length % 2 == 1 {
            self.file.write_all(&[0]).map_err(io)?;
        }
        self.at += 8 + length + length % 2;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        let frames = self.index.len() as u32;
        let largest = self.index.iter().map(|e| e[1]).max().ok_or(Error::Missing("pictures for the film"))?;
        let pictures = (self.at - u64::from(HEADER)) as u32;
        let put = |out: &mut Vec<u8>, values: &[u32]| values.iter().for_each(|v| out.extend(v.to_le_bytes()));
        let mut tail = b"idx1".to_vec();
        put(&mut tail, &[16 * frames]);
        for [at, length] in &self.index {
            tail.extend(b"00dc");
            put(&mut tail, &[0x10, *at, *length]);
        }
        self.file.write_all(&tail).map_err(io)?;
        let [w, h] = self.size;
        let mut head = b"RIFF".to_vec();
        put(&mut head, &[self.at as u32 + tail.len() as u32 - 8]);
        head.extend(b"AVI LIST");
        put(&mut head, &[192]);
        head.extend(b"hdrlavih");
        put(&mut head, &[56, 1_000_000 / self.fps, largest * self.fps, 0, 0x10, frames, 0, 1, largest, w, h, 0, 0, 0, 0]);
        head.extend(b"LIST");
        put(&mut head, &[116]);
        head.extend(b"strlstrh");
        put(&mut head, &[56]);
        head.extend(b"vidsMJPG");
        put(&mut head, &[0, 0, 0, 1, self.fps, 0, frames, largest, u32::MAX, 0, 0, w | h << 16]);
        head.extend(b"strf");
        put(&mut head, &[40, 40, w, h, 1 | 24 << 16]);
        head.extend(b"MJPG");
        put(&mut head, &[w * h * 3, 0, 0, 0, 0]);
        head.extend(b"LIST");
        put(&mut head, &[pictures + 4]);
        head.extend(b"movi");
        debug_assert_eq!(head.len(), HEADER as usize);
        self.file.seek(SeekFrom::Start(0)).map_err(io)?;
        self.file.write_all(&head).map_err(io)?;
        self.file.flush().map_err(io)
    }
}
