//! WAV files over 4 GB. An ordinary WAV writes its size in 32 bits, which stops at 4 GB. Broadcasters
//! use RF64 (EBU Tech 3306) or BW64 (ITU-R BS.2088) instead, which are the same but with a 64-bit size.
//! The library that reads files does not know them, so this shows it the file with a few bytes of the
//! start changed. The file on the disk is never touched.

use std::fs::File;
use std::io::{Read, Result, Seek, SeekFrom};
use symphonia::core::io::MediaSource;

/// A file, as the library is to see it
pub struct Source {
    file: File,
    /// Where the next byte is read from
    at: u64,
    /// Where the sound ends. Anything after it is left out, so notes at the end are not played as noise.
    end: u64,
    show: Vec<Patch>,
}
/// Where in the file, and the four bytes to show there in place of the real ones
type Patch = (u64, [u8; 4]);

const UNKNOWN: [u8; 4] = [255; 4]; // "read until the end"

impl Source {
    pub fn open(mut file: File) -> Result<Self> {
        let size = file.metadata()?.len();
        let (end, show) = look(&mut file, size).unwrap_or((size, vec![]));
        file.seek(SeekFrom::Start(0))?;
        Ok(Source {
            file,
            at: 0,
            end,
            show,
        })
    }
}

/// Finds where the sound ends, and what has to be shown differently. None = nothing needs changing.
fn look(f: &mut File, size: u64) -> Option<(u64, Vec<Patch>)> {
    let mut h = [0u8; 12];
    f.read_exact(&mut h).ok()?;
    let long = matches!(&h[..4], b"RF64" | b"BW64");
    // Some recorders carry on past 4 GB in an ordinary WAV, with sizes that have gone round to small.
    let over = &h[..4] == b"RIFF" && size > u32::MAX as u64;
    if !(long || over) || &h[8..] != b"WAVE" {
        return None;
    }
    let mut show = vec![(0, *b"RIFF"), (4, UNKNOWN)];
    // A WAV is a row of chunks: four letters, a size, and that many bytes. "ds64" holds the real size.
    let (mut at, mut real) = (12u64, None);
    for _ in 0..1000 {
        let mut c = [0u8; 8];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut c).ok()?;
        let len = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        if &c[..4] == b"ds64" && len >= 16 {
            let mut d = [0u8; 16];
            f.read_exact(&mut d).ok()?;
            real = Some(u64::from_le_bytes(d[8..].try_into().ok()?));
        }
        if &c[..4] == b"data" {
            let start = at + 8;
            if long && len != u32::MAX {
                return Some((size, show)); // a short one, with its real size here
            }
            show.push((at + 4, UNKNOWN));
            let end = real
                .filter(|n| long && *n > 0)
                .map_or(size, |n| start.saturating_add(n).min(size));
            return Some((end, show));
        }
        at += 8 + len as u64 + (len & 1) as u64;
    }
    None
}

impl Source {
    /// The library was told to read until the end, so reaching the end is not a fault.
    pub fn open_ended(&self) -> bool {
        !self.show.is_empty()
    }
}

impl Read for Source {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        let room = self.end.saturating_sub(self.at).min(b.len() as u64) as usize;
        let n = self.file.read(&mut b[..room])?;
        for (at, bytes) in &self.show {
            for (i, v) in bytes.iter().enumerate() {
                if let Some(k) = (at + i as u64)
                    .checked_sub(self.at)
                    .filter(|k| *k < n as u64)
                {
                    b[k as usize] = *v;
                }
            }
        }
        self.at += n as u64;
        Ok(n)
    }
}
impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        let to = match to {
            SeekFrom::End(n) => SeekFrom::Start(self.end.saturating_add_signed(n)),
            to => to,
        };
        self.at = self.file.seek(to)?;
        Ok(self.at)
    }
}
impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.end)
    }
}

#[cfg(test)]
mod tests {
    use crate::decode::{Decoder, tests::*};

    #[test]
    fn rf64_plays_exactly_and_notes_at_the_end_are_not_heard() {
        let p = temp("rf64.wav");
        wav(&p, 48000, 48000, |i| [tone(1000.0, 48000, i); 2]);
        let plain = std::fs::read(&p).unwrap();
        let read = || {
            let mut d = Decoder::open(&p).unwrap();
            let mut v = vec![];
            while d.read(&mut v).unwrap() {}
            assert_eq!(d.damaged, 0);
            v
        };
        let want = read();
        for name in [b"RF64", b"BW64"] {
            let mut b = name.to_vec();
            b.extend([255; 4]);
            b.extend(b"WAVEds64\x1c\0\0\0");
            b.extend((plain.len() as u64 + 28).to_le_bytes());
            b.extend((48000u64 * 4).to_le_bytes());
            b.extend(48000u64.to_le_bytes());
            b.extend([0; 4]);
            b.extend(&plain[12..40]);
            b.extend([255; 4]);
            b.extend(&plain[44..]);
            b.extend(b"note\x40\0\0\0");
            b.extend([0x55; 64]);
            std::fs::write(&p, b).unwrap();
            let got = read();
            assert_eq!((got.len(), got == want), (want.len(), true));
            let mut d = Decoder::open(&p).unwrap();
            d.seek(0.5).unwrap();
            let mut v = vec![];
            while d.read(&mut v).unwrap() {}
            assert!(v == want[24000..]);
        }
        std::fs::remove_file(&p).ok();
    }
}
