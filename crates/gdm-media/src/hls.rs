// SPDX-License-Identifier: RPL-1.5
//! HLS playlist reader (RFC 8216) for GDM's own HLS fetcher, with the M-03 limits and the
//! M-04 DRM refusal. Errors: "too-large", "not-m3u8", "limit", "drm", "unsupported", "bad-uri", "bad-playlist".
//! AES-128 (whole-segment CBC, RFC 8216 §4.3.2.4) is decrypted by `decrypt_segment`; SAMPLE-AES and every
//! KEYFORMAT other than "identity" are DRM and refused.

use url::Url;

pub const MAX_TEXT: usize = 5 * 1024 * 1024;
/// More variants than this is refused ("limit"), not truncated: a real master has a handful.
pub const MAX_VARIANTS: usize = 64;
pub const MAX_SEGMENTS: usize = 200_000;
/// Master -> master nesting the caller may follow; the parser sees one playlist at a time.
pub const MAX_DEPTH: usize = 3;

const DRM_KEYFORMATS: &[&str] = &["urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed", "com.microsoft.playready", "com.apple.streamingkeydelivery"];

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub uri: Url,
    pub bandwidth: Option<u64>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    /// Whole-segment AES-128.
    Aes128 { uri: Url, iv: Option<String> },
}

/// How one segment is encrypted: the key's URI (resolved against the playlist) and its 16-byte IV (the tag's
/// IV, else the segment's media sequence number, big-endian).
#[derive(Debug, Clone, PartialEq)]
pub struct SegKey {
    pub uri: Url,
    pub iv: [u8; 16],
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // one value per parse, never stored in bulk
pub enum Playlist {
    Master {
        variants: Vec<Variant>,
    },
    Media {
        segments: Vec<Url>,
        /// `#EXT-X-MAP` init segment (fMP4 HLS).
        init: Option<Url>,
        target_duration: Option<f64>,
        /// false = live: the caller asks the user for a duration.
        endlist: bool,
        /// the first segment's media sequence number
        seq0: u64,
        /// one entry per segment: how many discontinuities the stream had before it
        discs: Vec<u64>,
        /// First AES-128 key seen.
        encrypted: Option<Key>,
        /// one entry per segment: None = clear
        keys: Vec<Option<SegKey>>,
        /// one entry per segment: `#EXT-X-BYTERANGE` (offset, length) in its resource, None = the whole resource
        ranges: Vec<Option<(u64, u64)>>,
        /// the init segment's `BYTERANGE`
        init_range: Option<(u64, u64)>,
        /// key of the init segment (AES-128 there needs an explicit IV)
        init_key: Option<SegKey>,
    },
}

/// `KEY=value,KEY="quoted, value"` -> pairs, quotes removed.
fn attrs(s: &str) -> Vec<(&str, &str)> {
    let (mut out, mut start, mut quoted) = (Vec::new(), 0, false);
    for (i, c) in s.char_indices().chain([(s.len(), ',')]) {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                if let Some((k, v)) = s[start..i].split_once('=') {
                    out.push((k.trim(), v.trim().trim_matches('"')));
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    out
}

fn get<'a>(a: &[(&str, &'a str)], k: &str) -> Option<&'a str> {
    a.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| *v)
}

/// Any URI in the playlist: resolved against `base`, must end up http(s), else the whole playlist is refused.
fn resolve(base: &Url, u: &str) -> Result<Url, String> {
    match base.join(u) {
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host().is_some() => Ok(u),
        _ => Err("bad-uri".into()),
    }
}

/// `0x` + up to 32 hex digits -> 16 bytes, right-aligned
fn parse_iv(s: &str) -> Option<[u8; 16]> {
    let h = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    if h.is_empty() || h.len() > 32 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(u128::from_str_radix(h, 16).ok()?.to_be_bytes())
}

/// AES-128-CBC, PKCS#7 padding: one whole segment. `key` must be exactly 16 bytes.
pub fn decrypt_segment(key: &[u8], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>, String> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    let key: &[u8; 16] = key.try_into().map_err(|_| "bad-key")?;
    cbc::Decryptor::<aes::Aes128>::new(key.into(), iv.into()).decrypt_padded_vec_mut::<Pkcs7>(data).map_err(|_| "bad-segment".into())
}

/// `<n>[@<o>]` -> (length, offset): a length of at least one byte, and an end that fits in a u64
fn byterange(s: &str) -> Result<(u64, Option<u64>), String> {
    let (n, o) = match s.trim().trim_matches('"').split_once('@') {
        Some((n, o)) => (n, Some(o)),
        None => (s.trim().trim_matches('"'), None),
    };
    let n: u64 = n.parse().map_err(|_| "bad-playlist")?;
    let o: Option<u64> = o.map(|o| o.parse().map_err(|_| "bad-playlist")).transpose()?;
    if n == 0 || o.unwrap_or(0).checked_add(n).is_none() {
        return Err("bad-playlist".into());
    }
    Ok((n, o))
}

pub fn parse_m3u8(text: &str, base: &Url) -> Result<Playlist, String> {
    if text.len() > MAX_TEXT {
        return Err("too-large".into());
    }
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("#EXTM3U") {
        return Err("not-m3u8".into());
    }
    let (mut variants, mut segments) = (Vec::new(), Vec::new());
    let (mut pending, mut init, mut target, mut endlist, mut encrypted) = (None::<Variant>, None, None, false, None);
    let (mut keys, mut init_key, mut cur, mut seq0) = (Vec::new(), None, None::<(Url, Option<[u8; 16]>)>, 0u64);
    // byte ranges (RFC 8216 §4.3.2.2): the next segment's (length, offset); the last ranged segment's resource and end
    let (mut ranges, mut init_range, mut next_range, mut last_end) = (Vec::new(), None, None::<(u64, Option<u64>)>, None::<(Url, u64)>);
    let (mut disc, mut discs) = (0u64, Vec::new());
    for l in lines {
        let (tag, rest) = l.split_once(':').unwrap_or((l, ""));
        match tag {
            "#EXT-X-KEY" | "#EXT-X-SESSION-KEY" => {
                let a = attrs(rest);
                let method = get(&a, "METHOD").unwrap_or("");
                let keyformat = get(&a, "KEYFORMAT").unwrap_or("").to_ascii_lowercase();
                if method.starts_with("SAMPLE-AES") || DRM_KEYFORMATS.contains(&keyformat.as_str()) {
                    return Err("drm".into());
                }
                match method {
                    "NONE" if tag == "#EXT-X-KEY" => cur = None,
                    "NONE" => {}
                    "AES-128" if !matches!(keyformat.as_str(), "" | "identity") => return Err("drm".into()),
                    "AES-128" => {
                        let uri = resolve(base, get(&a, "URI").ok_or("bad-playlist")?)?;
                        let iv = get(&a, "IV");
                        let iv_bytes = match iv {
                            Some(v) => Some(parse_iv(v).ok_or("bad-playlist")?),
                            None => None,
                        };
                        if encrypted.is_none() {
                            encrypted = Some(Key::Aes128 { uri: uri.clone(), iv: iv.map(str::to_string) });
                        }
                        if tag == "#EXT-X-KEY" {
                            cur = Some((uri, iv_bytes));
                        }
                    }
                    _ => return Err("unsupported".into()),
                }
            }
            "#EXT-X-STREAM-INF" => {
                let a = attrs(rest);
                pending = Some(Variant {
                    uri: base.clone(),
                    bandwidth: get(&a, "BANDWIDTH").and_then(|b| b.parse().ok()),
                    height: get(&a, "RESOLUTION").and_then(|r| r.split_once(['x', 'X'])).and_then(|(_, h)| h.parse().ok()),
                });
            }
            "#EXT-X-MAP" => {
                let a = attrs(rest);
                let u = resolve(base, get(&a, "URI").ok_or("bad-playlist")?)?;
                let r = match get(&a, "BYTERANGE") {
                    Some(b) => {
                        let (n, o) = byterange(b)?;
                        Some((o.unwrap_or(0), n))
                    }
                    None => None,
                };
                // one init segment for the whole file: a second one (a new one after a discontinuity) cannot be
                // joined into one fMP4 file. ponytail: refused; one output part per map when a real stream needs it
                if init.as_ref().is_some_and(|i| *i != u || init_range != r) {
                    return Err("unsupported".into());
                }
                init_range = r;
                if let Some((k, iv)) = &cur {
                    init_key = Some(SegKey { uri: k.clone(), iv: iv.ok_or("bad-playlist")? });
                }
                init = Some(u);
            }
            "#EXT-X-BYTERANGE" => next_range = Some(byterange(rest)?),
            "#EXT-X-TARGETDURATION" => target = rest.parse().ok(),
            "#EXT-X-MEDIA-SEQUENCE" => seq0 = rest.trim().parse().map_err(|_| "bad-playlist")?,
            "#EXT-X-DISCONTINUITY-SEQUENCE" => disc = rest.trim().parse().map_err(|_| "bad-playlist")?,
            "#EXT-X-DISCONTINUITY" => disc = disc.saturating_add(1),
            "#EXT-X-ENDLIST" => endlist = true,
            _ if l.starts_with('#') => {} // other tags and comments
            _ => {
                let uri = resolve(base, l)?;
                if let Some(mut v) = pending.take() {
                    if variants.len() == MAX_VARIANTS {
                        return Err("limit".into());
                    }
                    v.uri = uri;
                    variants.push(v);
                } else {
                    if segments.len() == MAX_SEGMENTS {
                        return Err("limit".into());
                    }
                    let seq = seq0.saturating_add(segments.len() as u64);
                    // no offset: right after the previous segment, which must be a range of this same resource
                    let r = match next_range.take() {
                        Some((n, Some(o))) => Some((o, n)),
                        Some((n, None)) => match &last_end {
                            Some((prev, end)) if *prev == uri => Some((*end, n)),
                            _ => return Err("bad-playlist".into()),
                        },
                        None => None,
                    };
                    last_end = r.map(|(o, n)| (uri.clone(), o + n));
                    ranges.push(r);
                    discs.push(disc);
                    keys.push(cur.as_ref().map(|(k, iv)| SegKey { uri: k.clone(), iv: iv.unwrap_or_else(|| u128::from(seq).to_be_bytes()) }));
                    segments.push(uri);
                }
            }
        }
    }
    match (variants.is_empty(), segments.is_empty() && init.is_none()) {
        (false, true) => Ok(Playlist::Master { variants }),
        (true, _) => {
            Ok(Playlist::Media { segments, init, target_duration: target, endlist, seq0, discs, encrypted, keys, init_key, ranges, init_range })
        }
        (false, false) => Err("bad-playlist".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example/v/index.m3u8").unwrap()
    }

    #[test]
    fn master() {
        let t = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1280000,CODECS=\"avc1.4d401f,mp4a.40.2\",RESOLUTION=1280x720\n720.m3u8\n\
                 #EXT-X-STREAM-INF:BANDWIDTH=640000\r\nhttps://other.example/360.m3u8\n";
        let Playlist::Master { variants } = parse_m3u8(t, &base()).unwrap() else { panic!() };
        assert_eq!(variants.len(), 2);
        assert_eq!(
            (variants[0].uri.as_str(), variants[0].bandwidth, variants[0].height),
            ("https://cdn.example/v/720.m3u8", Some(1280000), Some(720))
        );
        assert_eq!((variants[1].uri.as_str(), variants[1].height), ("https://other.example/360.m3u8", None));
    }

    #[test]
    fn m03_limits() {
        let mut t = String::from("#EXTM3U\n");
        for n in 0..65 {
            t += &format!("#EXT-X-STREAM-INF:BANDWIDTH={n}\nv{n}.m3u8\n");
        }
        assert_eq!(parse_m3u8(&t, &base()), Err("limit".into()), "65 variants refused");
        let mut t = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:2\n");
        for n in 0..200_001 {
            t += &format!("#EXTINF:2,\ns{n}.ts\n");
        }
        assert_eq!(parse_m3u8(&t, &base()), Err("limit".into()), "200001 segments refused");
        assert_eq!(parse_m3u8(&"#EXTM3U\n".repeat(MAX_TEXT / 8 + 1), &base()), Err("too-large".into()));
        assert_eq!(parse_m3u8("<html>", &base()), Err("not-m3u8".into()));
    }

    #[test]
    fn media_vod_and_live() {
        let t = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:6,\na.m4s\n#EXTINF:6,\nb.m4s\n#EXT-X-ENDLIST\n";
        let Playlist::Media { segments, init, target_duration, endlist, encrypted, .. } = parse_m3u8(t, &base()).unwrap() else { panic!() };
        assert_eq!((segments.len(), target_duration, endlist, encrypted), (2, Some(6.0), true, None));
        assert_eq!(init.unwrap().as_str(), "https://cdn.example/v/init.mp4");
        let live = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:9\n#EXT-X-DISCONTINUITY-SEQUENCE:2\n#EXTINF:4,\nlive1.ts\n#EXT-X-DISCONTINUITY\nlive2.ts\n";
        let Playlist::Media { endlist: false, seq0: 9, discs, .. } = parse_m3u8(live, &base()).unwrap() else { panic!() };
        assert_eq!(discs, [2, 3]);
    }

    #[test]
    fn m04_keys() {
        let drm = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"data:text/plain;base64,AAAA\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"\n#EXTINF:4,\na.ts\n";
        assert_eq!(parse_m3u8(drm, &base()), Err("drm".into()));
        for k in [
            "METHOD=SAMPLE-AES,URI=\"skd://x\"",
            "METHOD=SAMPLE-AES-CTR,URI=\"https://k/1\"",
            "METHOD=AES-128,URI=\"https://k/1\",KEYFORMAT=\"com.microsoft.playready\"",
            "METHOD=SAMPLE-AES,URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"",
        ] {
            assert_eq!(parse_m3u8(&format!("#EXTM3U\n#EXT-X-KEY:{k}\na.ts\n"), &base()), Err("drm".into()), "{k}");
        }
        let session = "#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n#EXT-X-STREAM-INF:BANDWIDTH=1\nv.m3u8\n";
        assert_eq!(parse_m3u8(session, &base()), Err("drm".into()));
        let aes = "#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\",IV=0x0102\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n";
        let Playlist::Media { encrypted, .. } = parse_m3u8(aes, &base()).unwrap() else { panic!() };
        assert_eq!(encrypted, Some(Key::Aes128 { uri: Url::parse("https://cdn.example/v/key.bin").unwrap(), iv: Some("0x0102".into()) }));
        assert!(matches!(parse_m3u8("#EXTM3U\n#EXT-X-KEY:METHOD=NONE\na.ts\n", &base()).unwrap(), Playlist::Media { encrypted: None, .. }));
    }

    #[test]
    fn aes128_keys_ivs_and_decryption() {
        let t = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"k1\",KEYFORMAT=\"identity\"\n#EXTINF:4,\na.ts\nb.ts\n\
                 #EXT-X-KEY:METHOD=AES-128,URI=\"https://keys.example/k2\",IV=0x000102030405060708090A0B0C0D0E0F\nc.ts\n#EXT-X-KEY:METHOD=NONE\nd.ts\n#EXT-X-ENDLIST\n";
        let Playlist::Media { keys, .. } = parse_m3u8(t, &base()).unwrap() else { panic!() };
        let k1 = Url::parse("https://cdn.example/v/k1").unwrap();
        assert_eq!(keys[0], Some(SegKey { uri: k1.clone(), iv: 7u128.to_be_bytes() }), "IV = media sequence number");
        assert_eq!(keys[1], Some(SegKey { uri: k1, iv: 8u128.to_be_bytes() }));
        assert_eq!(keys[2].as_ref().map(|k| (k.uri.as_str(), k.iv)), Some(("https://keys.example/k2", core::array::from_fn(|i| i as u8))));
        assert_eq!(keys[3], None);
        for bad in ["METHOD=AES-128,URI=\"k\",KEYFORMAT=\"com.example.drm\"", "METHOD=SAMPLE-AES,URI=\"k\",KEYFORMAT=\"identity\""] {
            assert_eq!(parse_m3u8(&format!("#EXTM3U\n#EXT-X-KEY:{bad}\na.ts\n"), &base()), Err("drm".into()), "{bad}");
        }
        assert_eq!(parse_m3u8("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\",IV=0xZZ\na.ts\n", &base()), Err("bad-playlist".into()));
        assert_eq!(parse_m3u8("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXT-X-MAP:URI=\"i.mp4\"\na.ts\n", &base()), Err("bad-playlist".into()));

        use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        let (key, iv) = ([0x2bu8; 16], 9u128.to_be_bytes());
        let plain = b"MPEG-TS bytes of segment nine, not a block multiple".to_vec();
        let enc = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(&plain);
        assert_ne!(enc[..plain.len()], plain[..]);
        assert_eq!(decrypt_segment(&key, &iv, &enc).unwrap(), plain);
        assert_eq!(decrypt_segment(&key[..15], &iv, &enc), Err("bad-key".into()));
        // FIPS-197 / NIST SP 800-38A F.2.1 CBC-AES128 first block
        let k: [u8; 16] = [0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c];
        let iv: [u8; 16] = core::array::from_fn(|i| i as u8);
        let p1: [u8; 16] = [0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96, 0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93, 0x17, 0x2a];
        let c1: [u8; 16] = [0x76, 0x49, 0xab, 0xac, 0x81, 0x19, 0xb2, 0x46, 0xce, 0xe9, 0x8e, 0x9b, 0x12, 0xe9, 0x19, 0x7d];
        let full = cbc::Encryptor::<aes::Aes128>::new(&k.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(&p1);
        assert_eq!(full[..16], c1);
        assert_eq!(decrypt_segment(&k, &iv, &full).unwrap(), p1);
    }

    /// RFC 8216 §4.3.2.2: one file cut into segments by byte ranges; a range with no offset follows the previous one
    #[test]
    fn byte_ranges() {
        let t = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MAP:URI=\"all.mp4\",BYTERANGE=\"720@0\"\n\
                 #EXTINF:6,\n#EXT-X-BYTERANGE:1000@720\nall.mp4\n#EXTINF:6,\n#EXT-X-BYTERANGE:500\nall.mp4\n#EXTINF:6,\nother.m4s\n#EXT-X-ENDLIST\n";
        let Playlist::Media { segments, ranges, init, init_range, .. } = parse_m3u8(t, &base()).unwrap() else { panic!() };
        assert_eq!(init.unwrap().as_str(), "https://cdn.example/v/all.mp4");
        assert_eq!(init_range, Some((0, 720)));
        assert_eq!(segments.len(), 3);
        assert_eq!(ranges, [Some((720, 1000)), Some((1720, 500)), None]);
        // no offset with no ranged segment of that resource before it, a zero length, an end past u64: refused
        for bad in [
            "#EXT-X-BYTERANGE:500\na.ts\n",
            "#EXT-X-BYTERANGE:10@0\na.ts\n#EXT-X-BYTERANGE:5\nb.ts\n",
            "#EXT-X-BYTERANGE:0@0\na.ts\n",
            "#EXT-X-BYTERANGE:2@18446744073709551615\na.ts\n",
            "#EXT-X-BYTERANGE:x\na.ts\n",
        ] {
            assert_eq!(parse_m3u8(&format!("#EXTM3U\n{bad}"), &base()), Err("bad-playlist".into()), "{bad}");
        }
    }

    #[test]
    fn bad_uris_and_unsupported() {
        for t in [
            "#EXTM3U\n#EXTINF:4,\nfile:///C:/Windows/win.ini\n",
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\ndata:text/plain,x\n",
            "#EXTM3U\n#EXT-X-MAP:URI=\"file:///x\"\na.ts\n",
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"file:///k\"\na.ts\n",
        ] {
            assert_eq!(parse_m3u8(t, &base()), Err("bad-uri".into()), "{t}");
        }
        assert_eq!(
            parse_m3u8("#EXTM3U\n#EXT-X-MAP:URI=\"a.mp4\"\n#EXTINF:4,\na.m4s\n#EXT-X-MAP:URI=\"b.mp4\"\nb.m4s\n", &base()),
            Err("unsupported".into()),
            "a second init"
        );
        assert_eq!(parse_m3u8("#EXTM3U\n#EXT-X-KEY:METHOD=FOO\na.ts\n", &base()), Err("unsupported".into()));
        assert_eq!(parse_m3u8("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nv.m3u8\nseg.ts\n", &base()), Err("bad-playlist".into()));
    }
}
