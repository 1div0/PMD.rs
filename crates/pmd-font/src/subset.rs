//! Makes a font file smaller for a PDF: it keeps only the tables that draw
//! glyphs, and only the outlines of the glyphs in use. Every glyph keeps its
//! number, so the pages name glyphs as they did before.

use crate::{Outlines, Sfnt, file, u16_at};

/// A smaller font file, and six letters that stand for the glyphs it keeps.
pub struct Subset {
    pub bytes: Vec<u8>,
    pub tag: String,
}

/// Gives `None` for a font whose outlines are not in a `glyf` table, and
/// for one that cannot be read. Such a font goes in the PDF whole.
pub fn subset(data: &[u8], used: impl IntoIterator<Item = u16>) -> Option<Subset> {
    let sfnt = Sfnt { data };
    if sfnt.cff() {
        return None;
    }
    let outlines = Outlines::read(&sfnt)?;
    let (head, maxp) = (sfnt.table(b"head")?, sfnt.table(b"maxp")?);
    let (hhea, hmtx) = (sfnt.table(b"hhea")?, sfnt.table(b"hmtx")?);
    let count = outlines.count;
    let kept = outlines.with_parts(used.into_iter().map(usize::from))?;

    let mut new_glyf = Vec::new();
    let mut new_loca = Vec::with_capacity(4 * (count + 1));
    for glyph in 0..count {
        new_loca.extend((new_glyf.len() as u32).to_be_bytes());
        if kept.contains(&glyph) {
            new_glyf.extend_from_slice(outlines.get(glyph)?);
            new_glyf.resize(new_glyf.len().next_multiple_of(4), 0);
        }
    }
    new_loca.extend((new_glyf.len() as u32).to_be_bytes());
    // The places of the outlines are now written with four bytes each, and
    // the number that makes up for the rest of the file comes last.
    let mut new_head = head.to_vec();
    new_head.get_mut(50..52)?.copy_from_slice(&[0, 1]);
    new_head[8..12].fill(0);
    // The measures of the glyphs that are left out compress to nothing.
    // The last of the long records stays, since later glyphs share it.
    let long_records = usize::from(u16_at(hhea, 34)?);
    let mut new_hmtx = hmtx.to_vec();
    for glyph in (0..count).filter(|glyph| !kept.contains(glyph)) {
        let record = match glyph {
            _ if glyph + 1 < long_records => 4 * glyph..4 * glyph + 4,
            _ if glyph < long_records => continue,
            _ => 2 * (glyph + long_records)..2 * (glyph + long_records) + 2,
        };
        if let Some(record) = new_hmtx.get_mut(record) {
            record.fill(0);
        }
    }

    // The tables in the order of their names.
    let copy = |tag: &[u8; 4]| sfnt.table(tag).map(<[u8]>::to_vec);
    let tables: [(&[u8; 4], Option<Vec<u8>>); 9] = [
        (b"cvt ", copy(b"cvt ")),
        (b"fpgm", copy(b"fpgm")),
        (b"glyf", Some(new_glyf)),
        (b"head", Some(new_head)),
        (b"hhea", Some(hhea.to_vec())),
        (b"hmtx", Some(new_hmtx)),
        (b"loca", Some(new_loca)),
        (b"maxp", Some(maxp.to_vec())),
        (b"prep", copy(b"prep")),
    ];
    let tables: Vec<(&[u8; 4], Vec<u8>)> = tables
        .into_iter()
        .filter_map(|(tag, table)| Some((tag, table?)))
        .collect();
    // The same glyphs always give the same letters.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for glyph in &kept {
        for byte in (*glyph as u16).to_be_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    let mut tag = String::with_capacity(6);
    for _ in 0..6 {
        tag.push(char::from(b'A' + (hash % 26) as u8));
        hash /= 26;
    }
    Some(Subset {
        bytes: file(&tables),
        tag,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{WHOLE, checksum, i16_at, u32_at};

    /// A font of the samples.
    fn font(asset: &str) -> Vec<u8> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../spec/samples/invoice.pmd"
        );
        let src = std::fs::read_to_string(path).unwrap();
        let doc = pmd_parser::parse(&src).unwrap();
        doc.asset(asset).unwrap().bytes().unwrap()
    }

    /// The outline of each glyph of a font file.
    fn outlines(data: &[u8]) -> Vec<&[u8]> {
        let sfnt = Sfnt { data };
        let (head, loca) = (sfnt.table(b"head").unwrap(), sfnt.table(b"loca").unwrap());
        let (maxp, glyf) = (sfnt.table(b"maxp").unwrap(), sfnt.table(b"glyf").unwrap());
        let long = i16_at(head, 50).unwrap() != 0;
        let offset = |glyph: usize| match long {
            true => u32_at(loca, 4 * glyph).unwrap() as usize,
            false => usize::from(u16_at(loca, 2 * glyph).unwrap()) * 2,
        };
        let count = usize::from(u16_at(maxp, 4).unwrap());
        (0..count)
            .map(|glyph| &glyf[offset(glyph)..offset(glyph + 1)])
            .collect()
    }

    #[test]
    fn a_smaller_font_keeps_the_outlines_in_use_under_their_numbers() {
        let whole = font("serif-regular");
        let before = outlines(&whole);
        let used = [40u16, 41, 42, 70, 200];
        let subset = subset(&whole, used).unwrap();
        let after = outlines(&subset.bytes);
        assert_eq!(after.len(), before.len());
        for (glyph, (before, after)) in before.iter().zip(&after).enumerate() {
            if used.contains(&(glyph as u16)) || glyph == 0 {
                // An outline may be followed by bytes that fill a word.
                assert!(
                    !before.is_empty() && after.starts_with(before),
                    "glyph {glyph}"
                );
                assert!(after.len() < before.len() + 4);
            }
        }
        let kept = after.iter().filter(|outline| !outline.is_empty()).count();
        assert!((6..20).contains(&kept), "{kept} outlines");

        // The file is a font file: its tables are named in order, each is
        // where the file says, and the whole adds up to what it must.
        let (sfnt, before) = (
            Sfnt {
                data: &subset.bytes,
            },
            Sfnt { data: &whole },
        );
        let drawing = [b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp"];
        let hints = [b"cvt ", b"fpgm", b"prep"];
        let hints = hints.iter().filter(|tag| before.table(tag).is_some());
        assert_eq!(
            usize::from(u16_at(&subset.bytes, 4).unwrap()),
            6 + hints.clone().count()
        );
        for tag in drawing.iter().chain(hints) {
            assert!(sfnt.table(tag).is_some());
        }
        assert!(sfnt.table(b"cmap").is_none() && sfnt.table(b"GSUB").is_none());
        assert_eq!(checksum(&subset.bytes), WHOLE);
        assert_eq!(subset.bytes.len() % 4, 0);
        assert!(
            subset.bytes.len() * 5 < whole.len(),
            "{} bytes",
            subset.bytes.len()
        );

        // The same glyphs give the same file and the same letters.
        let again = super::subset(&whole, [200, 70, 42, 41, 40, 40]).unwrap();
        assert_eq!((again.bytes, &again.tag), (subset.bytes, &subset.tag));
        assert!(
            subset.tag.len() == 6 && subset.tag.bytes().all(|letter| letter.is_ascii_uppercase())
        );
        assert_ne!(super::subset(&whole, [40]).unwrap().tag, subset.tag);
    }

    #[test]
    fn a_glyph_made_of_other_glyphs_keeps_them() {
        let whole = font("serif-regular");
        let before = outlines(&whole);
        let made = |outline: &&[u8]| i16_at(outline, 0).is_some_and(|contours| contours < 0);
        let glyph = before
            .iter()
            .position(made)
            .expect("a glyph made of others");
        let part = usize::from(u16_at(before[glyph], 12).unwrap());
        let subset = subset(&whole, [glyph as u16]).unwrap();
        let after = outlines(&subset.bytes);
        assert!(after[glyph].starts_with(before[glyph]));
        assert!(!before[part].is_empty() && after[part].starts_with(before[part]));
    }

    #[test]
    fn a_font_that_cannot_be_made_smaller_stays_whole() {
        let whole = font("serif-regular");
        assert!(subset(b"OTTO\0\0\0\0\0\0\0\0", [1]).is_none());
        assert!(subset(&whole[..whole.len() / 2], [1]).is_none());
        assert!(subset(&[], [1]).is_none());
        // A glyph number that the font does not have is passed over.
        assert!(subset(&whole, [65535]).is_some());
    }
}
