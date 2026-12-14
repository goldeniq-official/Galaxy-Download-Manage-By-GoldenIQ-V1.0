//! IDM "Preview" of a zip before it is downloaded: the file names come from the zip's central directory,
//! read from the end of the file with one or two Range requests (never the whole file).

/// what the tail request asks for: the end record (22 bytes) plus the longest comment (65535) plus the zip64
/// locator and record
pub const TAIL: u64 = 22 + 65_535 + 20 + 56;
/// a larger central directory is not fetched (about 40 000 names)
pub const MAX_CD: u64 = 4 << 20;
/// names listed at most
pub const MAX_ENTRIES: usize = 5_000;

#[derive(Debug, PartialEq, Eq, Clone, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
}

fn u16_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u64)
}
fn u32_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as u64)
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// where the central directory is in the file (start, length), from bytes of the file's end that start at
/// offset `base`. The start is worked out back from the end record, so a zip with bytes in front (a
/// self-extractor) works.
pub fn locate(tail: &[u8], base: u64) -> Option<(u64, u64)> {
    let e = (0..=tail.len().checked_sub(22)?).rev().find(|&i| tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])?;
    let mut size = u32_at(tail, e + 12)?;
    let mut end = base + e as u64; // the central directory ends where the next record starts
    if size == 0xFFFF_FFFF || u32_at(tail, e + 16)? == 0xFFFF_FFFF {
        // zip64: the locator sits just before the end record and points at the zip64 end record
        let l = e.checked_sub(20)?;
        if tail[l..l + 4] != [0x50, 0x4b, 0x06, 0x07] {
            return None;
        }
        let r = u64_at(tail, l + 8)?.checked_sub(base)? as usize;
        if tail.get(r..r + 4)? != [0x50, 0x4b, 0x06, 0x06] {
            return None;
        }
        size = u64_at(tail, r + 40)?;
        end = base + r as u64;
    }
    Some((end.checked_sub(size)?, size))
}

/// the names and sizes in a central directory; folders ("a/") are left out
pub fn entries(cd: &[u8]) -> Vec<Entry> {
    let mut out = vec![];
    let mut i = 0;
    while out.len() < MAX_ENTRIES && cd.get(i..i + 4) == Some(&[0x50, 0x4b, 0x01, 0x02]) {
        let (Some(flags), Some(size32), Some(n), Some(x), Some(c)) =
            (u16_at(cd, i + 8), u32_at(cd, i + 24), u16_at(cd, i + 28), u16_at(cd, i + 30), u16_at(cd, i + 32))
        else {
            break;
        };
        let (n, x, c) = (n as usize, x as usize, c as usize);
        let Some(raw) = cd.get(i + 46..i + 46 + n) else { break };
        // bit 11: the name is UTF-8; older tools wrote code page 437, shown as close as UTF-8 allows
        let name = if flags & 0x800 != 0 { String::from_utf8_lossy(raw).into_owned() } else { raw.iter().map(|&b| cp437(b)).collect() };
        let mut size = size32;
        if size32 == 0xFFFF_FFFF {
            // zip64 extra field (id 1): the real uncompressed size comes first
            let ex = cd.get(i + 46 + n..i + 46 + n + x).unwrap_or(&[]);
            let mut k = 0;
            while k + 4 <= ex.len() {
                let (id, len) = (u16_at(ex, k).unwrap_or(0), u16_at(ex, k + 2).unwrap_or(0) as usize);
                if id == 1 {
                    size = u64_at(ex, k + 4).unwrap_or(size);
                    break;
                }
                k += 4 + len;
            }
        }
        // no control or direction marks: "evil\u{202E}fdp.exe" must not read as a pdf (as name::sanitize)
        let name: String = name
            .chars()
            .filter(|c| !c.is_control() && !matches!(*c as u32, 0x202A..=0x202E | 0x2066..=0x2069 | 0x200E | 0x200F | 0x200B | 0xFEFF))
            .collect();
        if !name.ends_with('/') {
            out.push(Entry { name, size });
        }
        i += 46 + n + x + c;
    }
    out
}

/// code page 437: ASCII as is, the rest by the table (box drawing and accents)
fn cp437(b: u8) -> char {
    const HI: &str =
        "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    if b < 0x80 {
        b as char
    } else {
        HI.chars().nth((b - 0x80) as usize).unwrap_or('?')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_names_from_the_tail_only() {
        let files: &[(&str, &[u8])] = &[("readme.txt", b"hello"), ("dir/", b""), ("ឯកសារ.pdf", &[7u8; 300])];
        for front in [0, 1000] {
            let z = gdm_fixture::zip_stored(files, front);
            let total = z.len() as u64;
            let tail = &z[z.len().saturating_sub(TAIL as usize)..];
            let (start, len) = locate(tail, total - tail.len() as u64).expect("end record");
            let cd = &z[start as usize..(start + len) as usize];
            assert_eq!(entries(cd), vec![Entry { name: "readme.txt".into(), size: 5 }, Entry { name: "ឯកសារ.pdf".into(), size: 300 }]);
        }
    }

    #[test]
    fn zip64_end_records() {
        // the same zip, its end record pointing at a zip64 record (sizes over 4 GiB are written this way)
        let mut z = gdm_fixture::zip_stored(&[("big.iso", b"abc")], 0);
        let e = z.len() - 22 - 3;
        let (cd_size, cd_off) = (u32_at(&z, e + 12).unwrap(), u32_at(&z, e + 16).unwrap());
        let mut z64 = vec![0x50, 0x4b, 0x06, 0x06];
        z64.extend_from_slice(&44u64.to_le_bytes());
        z64.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        z64.extend_from_slice(&1u64.to_le_bytes());
        z64.extend_from_slice(&1u64.to_le_bytes());
        z64.extend_from_slice(&cd_size.to_le_bytes());
        z64.extend_from_slice(&cd_off.to_le_bytes());
        let mut loc = vec![0x50, 0x4b, 0x06, 0x07, 0, 0, 0, 0];
        loc.extend_from_slice(&(e as u64).to_le_bytes());
        loc.extend_from_slice(&1u32.to_le_bytes());
        let mut end = z.split_off(e);
        end[12..20].copy_from_slice(&[0xFF; 8]);
        z.extend_from_slice(&z64);
        z.extend_from_slice(&loc);
        z.extend_from_slice(&end);
        let (start, len) = locate(&z, 0).expect("zip64 end");
        assert_eq!(entries(&z[start as usize..(start + len) as usize]), vec![Entry { name: "big.iso".into(), size: 3 }]);
    }

    #[test]
    fn not_a_zip_or_cut_short() {
        assert_eq!(locate(b"just some bytes, no end record here", 1000), None);
        assert_eq!(locate(&[0x50, 0x4b, 0x05], 3), None);
        assert!(entries(&[0x50, 0x4b, 0x01, 0x02, 0, 0]).is_empty());
    }

    #[test]
    fn direction_marks_are_dropped() {
        let z = gdm_fixture::zip_stored(&[("invoice\u{202E}fdp.exe", b"x")], 0);
        let (start, len) = locate(&z, 0).unwrap();
        assert_eq!(entries(&z[start as usize..(start + len) as usize])[0].name, "invoicefdp.exe");
    }

    #[test]
    fn code_page_437_names() {
        assert_eq!(cp437(b'a'), 'a');
        assert_eq!(cp437(0x80), 'Ç');
        assert_eq!(cp437(0xFF), '\u{a0}');
    }
}
