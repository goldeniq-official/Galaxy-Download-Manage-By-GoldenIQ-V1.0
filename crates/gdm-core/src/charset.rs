// SPDX-License-Identifier: RPL-1.5
//! A page's bytes read as the browser reads them (WHATWG order): a byte order mark, then the charset the server
//! named, then a `<meta>` in the first 1024 bytes; with none, UTF-8 when the bytes are valid UTF-8, else
//! windows-1252. ponytail: no content sniffing (chardetng) and query strings stay UTF-8-encoded; add both when
//! a real site needs them.

/// `content_type`: the Content-Type header (any case), or ""
pub fn decode(b: &[u8], content_type: &str) -> String {
    if let Some(r) = b.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(r).into_owned();
    }
    if let Some(r) = b.strip_prefix(b"\xFF\xFE") {
        return utf16(r, false);
    }
    if let Some(r) = b.strip_prefix(b"\xFE\xFF") {
        return utf16(r, true);
    }
    let named = label(content_type).and_then(code_page);
    // a <meta> cannot name UTF-16: the bytes it is written in are not UTF-16 (WHATWG)
    let cp = named.or_else(|| meta(b).and_then(code_page).map(|c| if c == 1200 || c == 1201 { 65001 } else { c }));
    match cp {
        Some(65001) => String::from_utf8_lossy(b).into_owned(),
        Some(1200) => utf16(b, false),
        Some(1201) => utf16(b, true),
        Some(cp) => with_code_page(b, cp).unwrap_or_else(|| String::from_utf8_lossy(b).into_owned()),
        None => match std::str::from_utf8(b) {
            Ok(s) => s.to_string(),
            Err(_) => with_code_page(b, 1252).unwrap_or_else(|| String::from_utf8_lossy(b).into_owned()),
        },
    }
}

/// `charset=` in a Content-Type value
fn label(ct: &str) -> Option<String> {
    let ct = ct.to_ascii_lowercase();
    ct.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k.trim() == "charset").then(|| v.trim().trim_matches(['"', '\'']).trim().to_string())
    })
}

/// the charset a `<meta charset>` or `<meta http-equiv content="...; charset=...">` names in the first 1024 bytes
fn meta(b: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_ascii_lowercase();
    head.match_indices("<meta").find_map(|(i, _)| {
        let tag = &head[i..];
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        let at = tag.find("charset")? + "charset".len();
        let v = tag[at..].trim_start().strip_prefix('=')?.trim_start().trim_start_matches(['"', '\'']);
        let v: String = v.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')).collect();
        (!v.is_empty()).then_some(v)
    })
}

/// the Windows code page of a WHATWG label (the labels pages use; others read as UTF-8 or windows-1252)
fn code_page(l: String) -> Option<u32> {
    let l = l.trim().to_ascii_lowercase();
    if let Some(n) = l.strip_prefix("windows-").or_else(|| l.strip_prefix("x-cp")).or_else(|| l.strip_prefix("cp")) {
        if let Ok(n @ 1250..=1258) = n.parse::<u32>() {
            return Some(n);
        }
    }
    Some(match l.as_str() {
        "utf-8" | "utf8" | "unicode-1-1-utf-8" | "unicode11utf8" | "unicode20utf8" | "x-unicode20utf8" => 65001,
        "utf-16" | "utf-16le" | "unicode" | "ucs-2" | "csunicode" | "iso-10646-ucs-2" => 1200,
        "utf-16be" | "unicodefffe" => 1201,
        // WHATWG reads latin1 and ASCII as windows-1252
        "iso-8859-1" | "iso8859-1" | "iso_8859-1" | "latin1" | "l1" | "ascii" | "us-ascii" | "iso-ir-100" | "ibm819" | "cp819" => 1252,
        "iso-8859-9" | "iso8859-9" | "latin5" | "l5" => 1254,
        "iso-8859-2" | "iso8859-2" | "latin2" | "l2" => 28592,
        "iso-8859-3" | "iso8859-3" | "latin3" | "l3" => 28593,
        "iso-8859-4" | "iso8859-4" | "latin4" | "l4" => 28594,
        "iso-8859-5" | "iso8859-5" | "cyrillic" => 28595,
        "iso-8859-6" | "iso8859-6" | "arabic" => 28596,
        "iso-8859-7" | "iso8859-7" | "greek" => 28597,
        "iso-8859-8" | "iso8859-8" | "hebrew" | "visual" => 28598,
        "iso-8859-8-i" | "logical" => 38598,
        "iso-8859-13" | "iso8859-13" => 28603,
        "iso-8859-15" | "iso8859-15" | "latin9" | "l9" => 28605,
        "koi8-r" | "koi8_r" | "koi" | "koi8" | "cskoi8r" => 20866,
        "koi8-u" | "koi8-ru" => 21866,
        "ibm866" | "866" | "cp866" | "csibm866" => 866,
        "macintosh" | "mac" | "x-mac-roman" | "csmacintosh" => 10000,
        "x-mac-cyrillic" | "x-mac-ukrainian" => 10007,
        "windows-874" | "tis-620" | "iso-8859-11" | "iso8859-11" | "dos-874" => 874,
        "shift_jis" | "shift-jis" | "sjis" | "ms932" | "ms_kanji" | "windows-31j" | "x-sjis" | "csshiftjis" => 932,
        "euc-jp" | "x-euc-jp" | "cseucpkdfmtjapanese" => 20932,
        "iso-2022-jp" | "csiso2022jp" => 50220,
        "gbk" | "x-gbk" | "gb2312" | "gb_2312" | "gb_2312-80" | "chinese" | "csgb2312" | "iso-ir-58" | "cp936" => 936,
        "gb18030" => 54936,
        "big5" | "big5-hkscs" | "cn-big5" | "x-x-big5" | "csbig5" => 950,
        "euc-kr" | "ks_c_5601-1987" | "ks_c_5601-1989" | "ksc5601" | "ksc_5601" | "korean" | "windows-949" | "cp949" | "csksc56011987" => 949,
        _ => return None,
    })
}

fn utf16(b: &[u8], be: bool) -> String {
    let w: Vec<u16> = b.as_chunks::<2>().0.iter().map(|&c| if be { u16::from_be_bytes(c) } else { u16::from_le_bytes(c) }).collect();
    String::from_utf16_lossy(&w)
}

#[cfg(windows)]
fn with_code_page(b: &[u8], cp: u32) -> Option<String> {
    use windows::Win32::Globalization::{MultiByteToWideChar, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
    if b.is_empty() {
        return Some(String::new());
    }
    let b = &b[..b.len().min(i32::MAX as usize)];
    // SAFETY: both slices are valid for their lengths; the first call only measures
    let n = unsafe { MultiByteToWideChar(cp, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None) };
    if n <= 0 {
        return None; // a code page this Windows does not have
    }
    let mut w = vec![0u16; n as usize];
    let n = unsafe { MultiByteToWideChar(cp, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut w)) };
    (n > 0).then(|| String::from_utf16_lossy(&w[..n as usize]))
}

/// elsewhere only windows-1252 (the default) is read; other code pages fall back to UTF-8
#[cfg(not(windows))]
fn with_code_page(b: &[u8], cp: u32) -> Option<String> {
    const HIGH: [u16; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018,
        0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
    ];
    (cp == 1252).then(|| {
        b.iter()
            .map(|&c| if (0x80..0xA0).contains(&c) { char::from_u32(HIGH[c as usize - 0x80] as u32).unwrap_or('\u{FFFD}') } else { c as char })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_read_in_the_charset_they_name() {
        // the server's word comes first
        assert_eq!(decode(b"caf\xe9", "text/html; charset=ISO-8859-1"), "café");
        assert_eq!(decode(b"\x80 \x93x\x94", "text/html; charset=\"windows-1252\""), "€ “x”");
        // then a <meta>, either spelling (windows-1251 only where Windows reads it: elsewhere only windows-1252)
        #[cfg(windows)]
        assert_eq!(decode(b"<meta charset=windows-1251><p>\xcf\xf0\xe8", "text/html"), "<meta charset=windows-1251><p>При");
        let page = b"<META HTTP-EQUIV=Content-Type CONTENT='text/html; charset=iso-8859-1'>\xe9";
        assert!(decode(page, "text/html").ends_with('é'));
        // a byte order mark beats both
        assert_eq!(decode(b"\xEF\xBB\xBFcaf\xc3\xa9", "text/html; charset=iso-8859-1"), "café");
        assert_eq!(decode(b"\xFF\xFEh\0i\0", ""), "hi");
        // no label: UTF-8 when it is, windows-1252 when it is not
        assert_eq!(decode("ខ្មែរ".as_bytes(), "text/html"), "ខ្មែរ");
        assert_eq!(decode(b"caf\xe9", "text/html"), "café");
        // a <meta> that names UTF-16 means UTF-8; an unknown label reads the bytes as if none were named
        assert_eq!(decode("<meta charset=utf-16>é".as_bytes(), ""), "<meta charset=utf-16>é");
        assert_eq!(decode(b"caf\xe9", "text/html; charset=x-nothing"), "café");
        // a <meta> past the first 1024 bytes is not looked at
        let mut late = vec![b' '; 1100];
        late.extend_from_slice("<meta charset=windows-1251>é".as_bytes());
        assert!(decode(&late, "").ends_with('é'));
    }

    #[cfg(windows)]
    #[test]
    fn east_asian_pages() {
        assert_eq!(decode(b"\x93\xfa\x96\x7b", "text/html; charset=Shift_JIS"), "日本");
        assert_eq!(decode(b"\xd6\xd0\xce\xc4", "text/html; charset=gb2312"), "中文");
        assert_eq!(decode(b"\xc7\xd1\xb1\xb9", "text/html; charset=euc-kr"), "한국");
        assert_eq!(decode(b"\xa4\xa4\xa4\xe5", "text/html; charset=big5"), "中文");
    }
}
