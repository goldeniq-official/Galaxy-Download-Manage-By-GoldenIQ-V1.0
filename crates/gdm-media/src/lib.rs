// SPDX-License-Identifier: RPL-1.5
//! F07 media helpers: yt-dlp argv and `-J` parsing, the quality list, the HLS reader,
//! DASH/DRM detection and the media file name rule. Pure logic, no I/O.

mod hls;
mod ytdlp;

pub use hls::{decrypt_segment, parse_m3u8, Key, Playlist, SegKey, Variant, MAX_DEPTH, MAX_SEGMENTS, MAX_TEXT, MAX_VARIANTS};
pub use ytdlp::{
    choices, parse_info, ytdlp_args, ytdlp_args_with, Choice, CookieFile, Format, Info, Sub, FORBIDDEN, MAX_CHOICES, MAX_FORMATS, MAX_JSON, MAX_SUBS,
};

/// Text looks like a DASH manifest (an `<MPD` element). Detection only: v1.0 has no DASH fetcher.
pub fn is_dash_mpd(text: &str) -> bool {
    text.contains("<MPD") || text.contains(":MPD ")
}

/// Substring scan, no XML parser: true on any `ContentProtection` element or any `pssh` box element.
/// `urn:mpeg:dash:mp4protection:2011` alone is counted too, because it declares CENC-encrypted
/// media that GDM cannot play either way. Limit: an XML comment mentioning ContentProtection also
/// counts (a false refusal, never a false pass).
pub fn mpd_has_drm(text: &str) -> bool {
    text.contains("ContentProtection") || text.contains(":pssh") || text.contains("<pssh")
}

/// Extensions GDM may write for media (M-02, CVE-2024-38519: yt-dlp once let a site pick `.dll`, `.conf`...).
pub const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "m4v", "3gp", "avi", "flv", "ogv", // video
    "m4a", "mp3", "opus", "aac", "ogg", "flac", "wav", // sound
    "srt", "vtt",
];

/// `"<title>.<ext>"` with an allow-listed ext. Title: control chars and `\ / : * ? " < > |` become `_`, dots and
/// spaces at both ends go ("Look at this..." is what a site makes of a long title); Windows device names get a `_`
/// prefix. The app runs its own sanitizer on top, which also cuts a long name (between whole letters).
pub fn media_name(title: &str, ext: &str) -> Result<String, String> {
    let ext = ext.to_ascii_lowercase();
    if !MEDIA_EXTS.contains(&ext.as_str()) {
        return Err("bad-ext".into());
    }
    let t: String = title.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    let mut t = t.trim_matches(['.', ' ']).to_string();
    if t.is_empty() {
        t = "media".into();
    }
    let stem = t.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if device {
        t.insert(0, '_');
    }
    Ok(format!("{t}.{ext}"))
}

/// A part file's progress record: `"<units done> <bytes>"`, written after each whole unit (segment or range).
pub fn parse_at(text: &str) -> Option<(usize, u64)> {
    let mut it = text.split_whitespace();
    let r = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    it.next().is_none().then_some(r)
}

/// Where a part resumes: bytes past the record are a unit cut off mid-way (truncated); a file shorter than its
/// record was not flushed, so nothing in it is trusted.
pub fn resume_at(saved: Option<(usize, u64)>, file_len: u64) -> (usize, u64) {
    match saved {
        Some((n, len)) if len <= file_len => (n, len),
        _ => (0, 0),
    }
}

/// A ranged part's record: the indexes of the finished ranges, space separated (anything else is ignored).
pub fn parse_units(text: &str, units: usize) -> std::collections::BTreeSet<usize> {
    text.split_whitespace().filter_map(|t| t.parse().ok()).filter(|&i| i < units).collect()
}

/// A signed address whose `expire=` / `Expires=` (unix seconds, YouTube / CloudFront style) is past or within a
/// minute.
pub fn url_expired(u: &str, now: i64) -> bool {
    let Ok(u) = url::Url::parse(u) else { return false };
    let t = u.query_pairs().find(|(k, _)| k.eq_ignore_ascii_case("expire") || k.eq_ignore_ascii_case("expires"));
    t.and_then(|(_, v)| v.parse::<i64>().ok()).is_some_and(|t| t <= now + 60)
}

/// what a yt-dlp failure means to the user: a code the app has words for (vid.e.*), None = nobody knows, its own
/// text is shown. The first line that fits wins: a site that refuses also gets "please report this issue", and a
/// refusal of GDM's own relay (no route, no such host) says 403 too.
pub fn ytdlp_why(err: &str) -> Option<&'static str> {
    const WHY: &[(&str, &[&str])] = &[
        ("drm", &["[drm]", "drm protect"]),
        (
            "offline",
            &["proxyerror", "connect to proxy", "tunnel", "failed to resolve", "transporterror", "timed out", "http error 5", ".exe timeout"],
        ),
        ("geo", &["in your country", "your location", "your region", "geo restrict", "geo-restrict"]),
        ("login", &["--cookies", "logged-in", "logged in", "log in", "sign in", "login required", "registered users", "subscribers"]),
        ("site-refused", &["ip address is blocked", "ip may be blocked", "http error 403", "http error 429", "too many requests"]),
        ("ytdlp-outdated", &["yt-dlp -u", "please report this issue", "unable to extract", "nsig extraction failed", "signature extraction failed"]),
        ("gone", &["http error 404", "http error 410", "not found", "unavailable", "removed", "deleted", "no longer available", "does not exist"]),
        ("no-formats", &["unsupported url", "no video"]),
    ];
    let e = err.to_ascii_lowercase();
    WHY.iter().find(|(_, words)| words.iter().any(|w| e.contains(w))).map(|(code, _)| *code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_resume_position() {
        assert_eq!(parse_at("12 3456\n"), Some((12, 3456)));
        for bad in ["", "1", "x 2", "1 2 3", "-1 2"] {
            assert_eq!(parse_at(bad), None, "{bad}");
        }
        assert_eq!(resume_at(None, 500), (0, 0));
        assert_eq!(resume_at(Some((3, 300)), 300), (3, 300));
        assert_eq!(resume_at(Some((3, 300)), 450), (3, 300), "half a unit past the record is cut off");
        assert_eq!(resume_at(Some((3, 300)), 200), (0, 0), "record ahead of the file: start over");
        let s = parse_units("3 0 x 7 99 3", 10);
        assert_eq!(s.into_iter().collect::<Vec<_>>(), [0, 3, 7], "unknown or out-of-range indexes are ignored");
        assert!(parse_units("", 4).is_empty());
    }

    #[test]
    fn signed_address_expiry() {
        let now = 1_800_000_000;
        assert!(url_expired("https://r1.googlevideo.com/videoplayback?expire=1799999000&ei=x", now));
        assert!(url_expired("https://cdn/x.mp4?Expires=1800000030", now), "within a minute counts as expired");
        assert!(!url_expired("https://r1.googlevideo.com/videoplayback?expire=1800021600", now));
        assert!(!url_expired("https://cdn/x.mp4", now));
        assert!(!url_expired("https://cdn/x.mp4?expire=soon", now));
    }

    #[test]
    fn outdated_extractor_detected() {
        // yt-dlp 2026.12.12's own lines, taken from the sites (and, for the last three, through a relay that refuses)
        for (line, why) in [
            ("[youtube] abc: Unable to extract nsig; please report this issue on https://github.com/yt-dlp/yt-dlp/issues?q= , filling out the appropriate issue template. Confirm you are on the latest version using  yt-dlp -U", Some("ytdlp-outdated")),
            ("[vimeo] 1: Unable to extract info", Some("ytdlp-outdated")),
            ("Unsupported URL: https://example.com/", Some("no-formats")),
            ("[twitter] 643211948184596480: No video could be found in this tweet", Some("no-formats")),
            ("[youtube] aaaaaaaaaaa: This video is unavailable", Some("gone")),
            ("[dailymotion] xnotthere: Not found.", Some("gone")),
            ("[bbc.co.uk] b00yng5w: Unable to download webpage: HTTP Error 404: Not Found (caused by <HTTPError 404: Not Found>)", Some("gone")),
            ("[vimeo] 76979871: The web client only works when logged-in. Use --cookies, --cookies-from-browser, --username and --password", Some("login")),
            ("[Reddit] 6rrwyj: Account authentication is required. Use --cookies-from-browser or --cookies for the authentication.", Some("login")),
            ("[youtube] yZIXLfi8CZQ: Private video. If the owner of this video has granted you access, please sign in. Use --cookies-from-browser", Some("login")),
            ("[youtube] x: The uploader has not made this video available in your country", Some("geo")),
            ("[TikTok] 1: Your IP address is blocked from accessing this post", Some("site-refused")),
            ("[vimeo] 76979871: Got HTTP Error 403 when using impersonate target \"chrome-152:windows-10\". If you are using a data center IP or VPN/proxy, your IP may be blocked; please report this issue on", Some("site-refused")),
            ("[DRM] The requested site is known to use DRM protection. It will NOT be supported.", Some("drm")),
            ("[generic] v: Unable to download webpage: Failed to resolve 'nosuchhost.invalid' ([Errno 11001] getaddrinfo failed)", Some("offline")),
            ("[vimeo] 1: Unable to download webpage: Failed to perform, curl: (7) CONNECT tunnel failed, response 403. (caused by ProxyError('Failed", Some("offline")),
            ("[generic] x: Unable to download webpage: ('Unable to connect to proxy', RemoteDisconnected('Remote end closed", Some("offline")),
            ("[generic] x: Unable to download webpage: HTTP Error 503: Service Unavailable", Some("offline")),
            ("[x] 1: something new", None),
        ] {
            assert_eq!(ytdlp_why(&format!("yt-dlp.exe failed: ERROR: {line}")), why, "{line}");
        }
    }

    #[test]
    fn dash_detect() {
        let clear = r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011"><Period/></MPD>"#;
        assert!(is_dash_mpd(clear) && !mpd_has_drm(clear));
        let wv = r#"<MPD><AdaptationSet><ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc"/>
            <ContentProtection schemeIdUri="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"><cenc:pssh>AAAA</cenc:pssh></ContentProtection></AdaptationSet></MPD>"#;
        assert!(mpd_has_drm(wv));
        assert!(mpd_has_drm(r#"<MPD><ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc"/></MPD>"#));
        assert!(!is_dash_mpd("#EXTM3U\n"));
    }

    #[test]
    fn m02_names() {
        for e in ["dll", "conf", "exe", "bat", "lnk", "url", "", "mp4.exe", "mp4 "] {
            assert_eq!(media_name("x", e), Err("bad-ext".into()), "{e}");
        }
        assert_eq!(media_name("My: clip?", "MP4").unwrap(), "My_ clip_.mp4");
        assert_eq!(media_name(" ..a/b\\c.. ", "mkv").unwrap(), "a_b_c.mkv");
        assert_eq!(media_name("Look at this...", "mp4").unwrap(), "Look at this.mp4");
        assert_eq!(media_name("...", "mp4").unwrap(), "media.mp4");
        assert_eq!(media_name(" ..con", "mp4").unwrap(), "_con.mp4", "a device name behind dots");
        assert_eq!(media_name("a\r\nb\t", "srt").unwrap(), "a__b_.srt");
        assert_eq!(media_name("", "m4a").unwrap(), "media.m4a");
        assert_eq!(media_name("con", "mp4").unwrap(), "_con.mp4");
        assert_eq!(media_name("COM1", "mp4").unwrap(), "_COM1.mp4");
        assert_eq!(media_name("Console", "mp4").unwrap(), "Console.mp4");
    }

    /// 20k mutated inputs each: the parsers return Ok or Err, never panic.
    #[test]
    fn mutation_never_panics() {
        let base = url::Url::parse("https://cdn.example/a/b.m3u8").unwrap();
        let m3u8_seeds = [
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=1x2\nv.m3u8\n",
            "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MAP:URI=\"i.mp4\"\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\",IV=0x1\n#EXTINF:6,\na.ts\n#EXT-X-ENDLIST\n",
        ];
        let json_seeds = [
            r#"{"title":"t","_has_drm":false,"formats":[{"format_id":"1","url":"https://c/1","vcodec":"avc1","acodec":"none","height":720,"tbr":1.5,"filesize":9,"http_headers":{"Cookie":"x","A":"b"}},{"format_id":"2","url":"https://c/2","vcodec":"none","acodec":"opus","has_drm":true}]}"#,
        ];
        let tokens: &[&str] =
            &["\"", ",", "=", ":", "\n", "{", "}", "[", "]", "#EXT-X-KEY:", "#EXT-X-STREAM-INF:", "\u{feff}", "é", "-1", "1e400", "null", "x"];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for i in 0..40_000 {
            let src = if i % 2 == 0 { m3u8_seeds[rnd(2)] } else { json_seeds[0] };
            let mut s = src.to_string();
            for _ in 0..1 + rnd(6) {
                let at = (0..=s.len()).filter(|&p| s.is_char_boundary(p)).nth(rnd(s.chars().count() + 1)).unwrap_or(0);
                match rnd(3) {
                    0 => s.insert_str(at, tokens[rnd(tokens.len())]),
                    1 => {
                        let end = (at..=s.len()).filter(|&p| s.is_char_boundary(p)).nth(rnd(8)).unwrap_or(s.len());
                        s.replace_range(at..end, "");
                    }
                    _ => {
                        let end = (at..=s.len()).filter(|&p| s.is_char_boundary(p)).nth(1).unwrap_or(s.len());
                        s.replace_range(at..end, &char::from(rnd(128) as u8).to_string());
                    }
                }
            }
            if i % 2 == 0 {
                let _ = parse_m3u8(&s, &base);
            } else if let Ok(info) = parse_info(&s) {
                let _ = choices(&info);
            }
        }
    }
}
