//! Reads the tables of a font file, and makes smaller font files.
//!
//! [`subset`] is for a PDF, whose pages name glyphs by their numbers.
#![forbid(unsafe_code)]

mod subset;

pub use subset::{Subset, subset};

/// A font file, as the tables it is made of.
pub struct Sfnt<'a> {
    pub data: &'a [u8],
}

impl<'a> Sfnt<'a> {
    pub fn table(&self, tag: &[u8; 4]) -> Option<&'a [u8]> {
        let count = usize::from(u16_at(self.data, 4)?);
        (0..count).find_map(|index| {
            let record = self.data.get(12 + 16 * index..28 + 16 * index)?;
            let (offset, length) = (u32_at(record, 8)? as usize, u32_at(record, 12)? as usize);
            (&record[..4] == tag).then(|| self.data.get(offset..offset.checked_add(length)?))?
        })
    }

    /// Whether the outlines are in a `CFF` table, not a `glyf` table.
    pub fn cff(&self) -> bool {
        self.data.starts_with(b"OTTO")
    }
}

pub fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

pub fn i16_at(data: &[u8], at: usize) -> Option<i16> {
    u16_at(data, at).map(|value| value as i16)
}

pub fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}
