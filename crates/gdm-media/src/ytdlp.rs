// SPDX-License-Identifier: RPL-1.5
//! yt-dlp in "extract only" mode (F07): the argv GDM passes, the `-J` JSON it reads back,
//! and the quality list for the popup (M-06). GDM's own engine downloads the chosen streams.

use serde_json::Value;

/// Options GDM must never pass to yt-dlp (M-01): each one runs code, reads local files,
/// writes files, hands the download to another program or sends credentials. The one exception is
/// `--cookies` with the file `CookieFile` wrote (`ytdlp_args_with`).
pub const FORBIDDEN: &[&str] = &[
    "--exec",
    "--config-location",
    "--config-locations",
    "--load-info-json",
    "--plugin-dirs",
    "--batch-file",
    "-a",
    "--downloader",
    "--external-downloader",
    "--netrc",
    "--cookies",
    "--cookies-from-browser",
    "-o",
    "--output",
    "--paths",
];

/// `-J` output larger than this is refused before parsing.
pub const MAX_JSON: usize = 16 * 1024 * 1024;
/// Formats kept from one `-J` result (M-03): this many audio-only ones and this many others. yt-dlp lists the best
/// last, so the last ones stay; left-out ones set `Info::truncated`.
pub const MAX_FORMATS: usize = 64;
/// Entries in the quality popup, audio-only choice not counted.
pub const MAX_CHOICES: usize = 12;

fn http_url(s: &str) -> Option<url::Url> {
    if s.is_empty() || s.starts_with('-') || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    let ok = matches!(u.scheme(), "http" | "https") && u.host().is_some() && u.username().is_empty() && u.password().is_none();
    ok.then_some(u)
}

/// argv for `yt-dlp` (program name not included). `proxy` "" = direct connection (yt-dlp's own rule).
/// Needs yt-dlp >= 2024.10.22 (first release with `--no-plugin-dirs`); an older one stops on the
/// unknown option, which fails safe.
pub fn ytdlp_args(url: &str, proxy: &str) -> Result<Vec<String>, String> {
    ytdlp_args_with(url, proxy, None, None, None)
}

/// `ytdlp_args` plus what the browser sent with this handoff: `--cookies <file>` (`CookieFile`), the Referer for the
/// address (yt-dlp repeats it in every format's headers) and the browser's User-Agent
pub fn ytdlp_args_with(url: &str, proxy: &str, cookies: Option<&CookieFile>, referer: Option<&str>, ua: Option<&str>) -> Result<Vec<String>, String> {
    let url = http_url(url).ok_or("bad-url")?;
    if !proxy.is_empty() {
        let p = url::Url::parse(proxy).map_err(|_| "bad-proxy")?;
        let ok = matches!(p.scheme(), "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h")
            && !proxy.starts_with('-')
            && !proxy.chars().any(|c| c.is_control() || c.is_whitespace());
        if !ok {
            return Err("bad-proxy".into());
        }
    }
    let cookie_path = match cookies {
        Some(c) => Some(c.0.to_str().ok_or("bad-cookie")?),
        None => None,
    };
    let args = [
        "--ignore-config",       // no system/user/portable yt-dlp.conf can add options
        "--no-config-locations", // and no --config-locations left over from anywhere
        "--no-plugin-dirs",      // no plugin code from default plugin folders
        "--no-cache-dir",        // writes nothing to the user's cache
        "--no-playlist",         // a video+playlist URL means the one video
        "--dump-single-json",    // -J: print one JSON, simulate, download nothing
        "--no-warnings",         // stdout/stderr stay just the JSON or the error
        "--proxy",               // always given so env proxies are not guessed
        proxy,
        "--socket-timeout",
        "30",
    ];
    let mut out: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    if let Some(p) = cookie_path {
        out.extend(["--cookies".to_string(), p.to_string()]);
    }
    // one argument each ("--x=value"): a value can never be read as an option
    if let Some(r) = referer {
        out.push(format!("--referer={}", http_url(r).ok_or("bad-url")?));
    }
    if let Some(u) = ua.filter(|u| !u.trim().is_empty() && !u.chars().any(char::is_control)) {
        out.push(format!("--user-agent={u}"));
    }
    out.extend(["--".to_string(), url.to_string()]); // M-01: everything after "--" is a URL, never an option
    Ok(out)
}

/// The Cookie header the browser extension sent with this handoff, as a Netscape cookies.txt for the video
/// page's own host only (host-only, secure on https), readable by the user only, deleted on drop (yt-dlp
/// exited, failed or the run was cancelled). Never `--cookies-from-browser`.
pub struct CookieFile(std::path::PathBuf);

const MAX_COOKIE: usize = 16 * 1024;

impl CookieFile {
    pub fn create(dir: &std::path::Path, page: &str, cookie: &str) -> Result<CookieFile, String> {
        let page = http_url(page).ok_or("bad-url")?;
        let host = page.host_str().ok_or("bad-url")?;
        let text = cookies_txt(host, page.scheme() == "https", cookie)?;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let path = dir.join(format!("c{nanos:x}-{}.txt", std::process::id()));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&path).map_err(|e| e.to_string())?;
        let file = CookieFile(path); // from here on, any error still deletes it
        std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| e.to_string())?;
        Ok(file)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `a=1; b=2` -> Netscape lines for `host`; any tab, control character or a pair without a name is refused
fn cookies_txt(host: &str, secure: bool, cookie: &str) -> Result<String, String> {
    if cookie.len() > MAX_COOKIE || cookie.chars().any(|c| c.is_control()) {
        return Err("bad-cookie".into());
    }
    let mut out = String::from(
        "# Netscape HTTP Cookie File
",
    );
    for pair in cookie.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, value) = pair.split_once('=').ok_or("bad-cookie")?;
        let name = name.trim();
        if name.is_empty() || name.starts_with('#') {
            return Err("bad-cookie".into());
        }
        let secure = if secure { "TRUE" } else { "FALSE" };
        out += &format!(
            "{host}	FALSE	/	{secure}	0	{name}	{}
",
            value.trim()
        );
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Format {
    pub id: String,
    pub ext: String,
    pub url: String,
    pub protocol: String,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub height: Option<u32>,
    pub width: Option<u32>,
    pub tbr: Option<f64>,
    /// yt-dlp's `language_preference`: 10 = the original sound, below 0 = dubbed or described; unset = -1
    pub lang: f64,
    /// `filesize`, else `filesize_approx`.
    pub filesize: Option<u64>,
    /// Only `has_drm: true`; yt-dlp's `"maybe"` (some HLS) counts as false, the HLS parser refuses DRM keys itself (M-04).
    pub has_drm: bool,
    /// Without Cookie / Authorization / Proxy-Authorization (M-08) and without control characters.
    pub http_headers: Vec<(String, String)>,
    /// DASH (`http_dash_segments`): init + media segments in order, resolved against `fragment_base_url`; every
    /// one an http(s) URL without userinfo, at most `MAX_SEGMENTS`. Empty when any fragment fails a check (the
    /// format is then not offered) and for every other protocol.
    pub fragments: Vec<url::Url>,
}

/// yt-dlp's fragment list for a DASH format (hostile input): all-or-nothing
fn dash_fragments(v: &Value) -> Vec<url::Url> {
    let base = s(v, "fragment_base_url").and_then(|b| http_url(&b));
    let Some(list) = v.get("fragments").and_then(Value::as_array) else { return vec![] };
    if list.is_empty() || list.len() > crate::MAX_SEGMENTS {
        return vec![];
    }
    let mut out = Vec::with_capacity(list.len());
    for f in list {
        let u = match (s(f, "url"), s(f, "path"), &base) {
            (Some(u), _, _) => http_url(&u),
            (None, Some(p), Some(b)) if !p.starts_with('-') && !p.chars().any(|c| c.is_control()) => {
                b.join(&p).ok().and_then(|u| http_url(u.as_str()))
            }
            _ => None,
        };
        match u {
            Some(u) => out.push(u),
            None => return vec![],
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Info {
    pub title: String,
    pub duration: Option<f64>,
    pub is_live: bool,
    /// Nothing playable is left and yt-dlp saw DRM (any `has_drm` format or top-level `_has_drm`).
    pub drm: bool,
    pub truncated: bool,
    pub formats: Vec<Format>,
    /// subtitle tracks (`subs`), in language-code order
    pub subs: Vec<Sub>,
}

/// One subtitle track: one per language, SRT before WebVTT (the two text formats GDM fetches). `auto` = the site's
/// machine captions in the video's own language (YouTube's `-orig` track; its machine translations are left out).
#[derive(Debug, Clone, PartialEq)]
pub struct Sub {
    /// a code of letters, digits, `-` and `_` only (it becomes part of a file name)
    pub lang: String,
    /// the site's name for it, without control characters; the code when it has none
    pub name: String,
    pub ext: String,
    pub url: String,
    pub auto: bool,
}

/// Subtitle languages kept from one result
pub const MAX_SUBS: usize = 100;

fn sub_tracks(v: &Value, key: &str, auto: bool) -> Vec<Sub> {
    let Some(m) = v.get(key).and_then(Value::as_object) else { return vec![] };
    let mut out = vec![];
    for (code, list) in m {
        let lang = if auto {
            match code.strip_suffix("-orig") {
                Some(l) => l,
                None => continue,
            }
        } else {
            code.as_str()
        };
        if lang.is_empty() || lang.len() > 24 || lang == "live_chat" || !lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            continue;
        }
        let Some(list) = list.as_array() else { continue };
        let pick = |ext: &str| {
            list.iter().find(|t| {
                s(t, "ext").as_deref() == Some(ext)
                    && s(t, "protocol").is_none_or(|p| p == "http" || p == "https")
                    && s(t, "url").is_some_and(|u| http_url(&u).is_some())
            })
        };
        let Some((t, ext)) = pick("srt").map(|t| (t, "srt")).or_else(|| pick("vtt").map(|t| (t, "vtt"))) else { continue };
        let name: String = s(t, "name").unwrap_or_default().chars().filter(|c| !c.is_control()).take(60).collect();
        let name = name.trim();
        out.push(Sub {
            lang: lang.to_string(),
            name: if name.is_empty() { lang.to_string() } else { name.to_string() },
            ext: ext.into(),
            url: s(t, "url").unwrap_or_default(),
            auto,
        });
    }
    out
}

/// the site's own subtitles, then its machine captions for a language that has none, at most `MAX_SUBS`
fn subs(v: &Value) -> Vec<Sub> {
    let mut out = sub_tracks(v, "subtitles", false);
    for a in sub_tracks(v, "automatic_captions", true) {
        if !out.iter().any(|m| m.lang == a.lang) {
            out.push(a);
        }
    }
    out.sort_by(|a, b| a.lang.cmp(&b.lang));
    out.truncate(MAX_SUBS);
    out
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k)?.as_str().map(str::to_string)
}

fn format(v: &Value) -> Option<Format> {
    let url = s(v, "url").filter(|u| http_url(u).is_some())?;
    let headers = v.get("http_headers").and_then(Value::as_object).map_or_else(Vec::new, |m| {
        m.iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .filter(|(k, v)| {
                !["cookie", "authorization", "proxy-authorization"].contains(&k.to_ascii_lowercase().as_str())
                    && !k.chars().chain(v.chars()).any(char::is_control)
            })
            .collect()
    });
    let size = |k: &str| v.get(k).and_then(Value::as_f64).filter(|n| *n >= 0.0).map(|n| n as u64);
    // 0 is "not known" (archive.org says 0x0 for sound)
    let side = |k: &str| v.get(k).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
    let ext = s(v, "ext").unwrap_or_default().to_ascii_lowercase();
    let height = side("height");
    // a sound file whose page names no video codec has no picture
    let sound = height.is_none() && AUDIO_EXTS.contains(&ext.as_str());
    Some(Format {
        id: s(v, "format_id").unwrap_or_default(),
        ext,
        protocol: s(v, "protocol").unwrap_or_else(|| url.split(':').next().unwrap_or_default().to_string()),
        url,
        vcodec: s(v, "vcodec").or_else(|| sound.then(|| "none".into())),
        acodec: s(v, "acodec"),
        height,
        width: side("width"),
        tbr: v.get("tbr").and_then(Value::as_f64),
        lang: v.get("language_preference").and_then(Value::as_f64).unwrap_or(-1.0),
        filesize: size("filesize").or_else(|| size("filesize_approx")),
        has_drm: v.get("has_drm") == Some(&Value::Bool(true)),
        http_headers: headers,
        fragments: if s(v, "protocol").as_deref() == Some("http_dash_segments") { dash_fragments(v) } else { vec![] },
    })
}

/// Parses `yt-dlp -J` stdout (hostile input). A result with no `formats` array but a top-level
/// `url` is read as a single format.
pub fn parse_info(json: &str) -> Result<Info, String> {
    if json.len() > MAX_JSON {
        return Err("too-large".into());
    }
    let v: Value = serde_json::from_str(json).map_err(|_| "bad-json")?;
    if !v.is_object() {
        return Err("bad-json".into());
    }
    // a page with several videos: the generic extractor answers a playlist even with --no-playlist; its first
    // playable entry is the video (its own formats and title)
    let top = v;
    let v = match (top.get("formats"), top.get("url"), top.get("entries").and_then(Value::as_array)) {
        (None, None, Some(es)) => es.iter().find(|e| e.get("formats").is_some_and(Value::is_array) || e.get("url").is_some()).unwrap_or(&top),
        _ => &top,
    };
    let list: Vec<&Value> = match v.get("formats").and_then(Value::as_array) {
        Some(a) => a.iter().collect(),
        None => vec![v],
    };
    let mut info = Info {
        title: s(v, "title").unwrap_or_default(),
        duration: v.get("duration").and_then(Value::as_f64),
        is_live: v.get("is_live") == Some(&Value::Bool(true)),
        subs: subs(v),
        ..Info::default()
    };
    let mut left = [MAX_FORMATS; 2];
    for f in list.into_iter().rev().filter_map(format) {
        let n = &mut left[usize::from(is_none(&f.vcodec))];
        if *n == 0 {
            info.truncated = true;
            continue;
        }
        *n -= 1;
        info.formats.push(f);
    }
    info.formats.reverse();
    let saw_drm = v.get("_has_drm") == Some(&Value::Bool(true)) || info.formats.iter().any(|f| f.has_drm);
    info.drm = saw_drm && info.formats.iter().all(|f| f.has_drm);
    Ok(info)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub label: String,
    pub height: Option<u32>,
    pub video_id: Option<String>,
    pub audio_id: Option<String>,
    pub container: String,
    pub est_size: Option<u64>,
}

fn has(c: &Option<String>, prefixes: &[&str]) -> bool {
    c.as_deref().is_some_and(|c| prefixes.iter().any(|p| c.starts_with(p)))
}
fn is_none(c: &Option<String>) -> bool {
    c.as_deref() == Some("none")
}
/// 2 = H.264 (plays everywhere), 1 = VP9/AV1, 0 = anything else.
fn family(f: &Format) -> u8 {
    if has(&f.vcodec, &["avc1", "h264"]) {
        2
    } else if has(&f.vcodec, &["vp9", "vp09", "av01"]) {
        1
    } else {
        0
    }
}
const AAC: &[&str] = &["mp4a", "aac"];
const OPUS: &[&str] = &["opus", "vorbis"];
const AUDIO_EXTS: &[&str] = &["m4a", "mp3", "opus", "aac", "ogg", "flac", "wav"];
const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "webm", "mov", "m4v", "3gp", "avi", "flv", "ogv"];

/// one whole file, which GDM keeps as the site has it
fn whole(f: &Format) -> bool {
    matches!(f.protocol.as_str(), "http" | "https")
}

/// the original language first (a dubbed track may have the higher bitrate), then `key`, then the bitrate
fn best<'a>(it: impl Iterator<Item = &'a Format>, key: impl Fn(&Format) -> u8) -> Option<&'a Format> {
    let rank = |f: &Format| (f.lang, key(f), f.tbr.unwrap_or(0.0));
    it.max_by(|a, b| rank(a).partial_cmp(&rank(b)).unwrap_or(std::cmp::Ordering::Equal))
}

/// Quality list for the popup (M-06). Never offers DRM formats. Offers progressive http(s), HLS (`m3u8`,
/// `m3u8_native`) and DASH (`http_dash_segments` with a checked fragment list): GDM fetches both itself;
/// `f4m`, `ism` and every other protocol are left out because GDM has no fetcher for them.
pub fn choices(info: &Info) -> Vec<Choice> {
    let ok: Vec<&Format> = info
        .formats
        .iter()
        .filter(|f| {
            !f.has_drm
                && (matches!(f.protocol.as_str(), "http" | "https" | "m3u8" | "m3u8_native")
                    || (f.protocol == "http_dash_segments" && !f.fragments.is_empty()))
        })
        .collect();
    let audio: Vec<&Format> = ok.iter().copied().filter(|f| is_none(&f.vcodec) && !is_none(&f.acodec)).collect();
    let best_audio = |p: &[&str]| best(audio.iter().copied().filter(|f| has(&f.acodec, p)), |_| 0);
    // any sound at all, also of a codec yt-dlp does not name: never a silent video when the page has sound
    let any_audio = || best(audio.iter().copied(), |_| 0);
    let video: Vec<&Format> = ok.iter().copied().filter(|f| !is_none(&f.vcodec) && f.height.is_some()).collect();
    let mut heights: Vec<u32> = video.iter().filter_map(|f| f.height).collect();
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();
    // one stream alone: a whole file keeps its type; HLS / DASH is written as one of the three, and as mkv (it takes
    // any codec) when the page says nothing about it
    let own = |v: &Format| {
        let types = if whole(v) { VIDEO_EXTS } else { &["mp4", "webm", "mkv"] };
        let known = whole(v) || v.height.is_some();
        if known && types.contains(&v.ext.as_str()) {
            v.ext.clone()
        } else {
            "mkv".into()
        }
    };
    // the sound that goes with a picture, and the type of the file the two make: MP4 parts make an MP4, else mkv
    let pair = |v: &Format| -> (Option<&Format>, String) {
        if !is_none(&v.acodec) {
            return (None, own(v));
        }
        let (first, then) = if family(v) == 2 { (AAC, OPUS) } else { (OPUS, AAC) };
        let Some(a) = best_audio(first).or_else(|| best_audio(then)).or_else(any_audio) else { return (None, own(v)) };
        let mp4 = (family(v) == 2 && has(&a.acodec, AAC)) || (v.ext == "mp4" && ["mp4", "m4a", "aac", "mp3"].contains(&a.ext.as_str()));
        (Some(a), if mp4 { "mp4" } else { "mkv" }.into())
    };
    let est = |v: &Format, a: Option<&Format>| match a {
        Some(a) => v.filesize.zip(a.filesize).map(|(x, y)| x.saturating_add(y)),
        None => v.filesize,
    };
    let mut out = Vec::new();
    for h in heights.into_iter().take(MAX_CHOICES) {
        let Some(v) = best(video.iter().copied().filter(|f| f.height == Some(h)), family) else { continue };
        let (a, container) = pair(v);
        out.push(Choice {
            // the short side, as people name a quality: a portrait 720x1280 video (TikTok, Shorts) is "720p"
            label: format!("{}p", v.width.map_or(h, |w| w.min(h))),
            height: Some(h),
            video_id: Some(v.id.clone()),
            audio_id: a.map(|a| a.id.clone()),
            container,
            est_size: est(v, a),
        });
    }
    // a page whose formats say nothing about their height (generic HLS without RESOLUTION): one "best" entry
    if out.is_empty() {
        let unknown = ok.iter().copied().filter(|f| !is_none(&f.vcodec) && f.height.is_none());
        if let Some(v) = best(unknown, |_| 0) {
            let (a, container) = pair(v);
            out.push(Choice {
                label: "best".into(),
                height: None,
                video_id: Some(v.id.clone()),
                audio_id: a.map(|a| a.id.clone()),
                container,
                est_size: est(v, a),
            });
        }
    }
    // m4a, opus, mp3, else a whole sound file of any other codec in its own type
    let sound = [(AAC, "m4a"), (&["opus"][..], "opus"), (&["mp3"][..], "mp3")]
        .into_iter()
        .find_map(|(codec, c)| best_audio(codec).map(|a| (a, c)))
        .or_else(|| best(audio.iter().copied().filter(|f| whole(f) && AUDIO_EXTS.contains(&f.ext.as_str())), |_| 0).map(|a| (a, a.ext.as_str())));
    if let Some((a, c)) = sound {
        out.push(Choice {
            label: "audio".into(),
            height: None,
            video_id: None,
            audio_id: Some(a.id.clone()),
            container: c.into(),
            est_size: a.filesize,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IDM parity (subtitles): one track per language, SRT before VTT, the site's own before machine captions,
    /// only YouTube's original-language machine track; hostile codes, URLs and kinds are left out
    #[test]
    fn subtitles_one_per_language_and_hostile_ones_left_out() {
        let j = r#"{"title":"t","url":"https://v.example/a.mp4","subtitles":{
            "en":[{"ext":"vtt","url":"https://s.example/en.vtt","name":"English"},{"ext":"srt","url":"https://s.example/en.srt","name":"English"}],
            "km":[{"ext":"vtt","url":"https://s.example/km.vtt","name":"ខ្មែរ\u0007"}],
            "live_chat":[{"ext":"json","url":"https://s.example/chat"}],
            "fr":[{"ext":"ttml","url":"https://s.example/fr.ttml"}],
            "de":[{"ext":"vtt","url":"file:///C:/x.vtt"}],
            "../x":[{"ext":"srt","url":"https://s.example/x.srt"}],
            "es":[{"ext":"vtt","url":"https://s.example/es.m3u8","protocol":"m3u8_native"}],
            "it":"x"},
          "automatic_captions":{
            "en-orig":[{"ext":"vtt","url":"https://s.example/auto-en.vtt"}],
            "ja-orig":[{"ext":"vtt","url":"https://s.example/auto-ja.vtt","name":"Japanese (Original)"}],
            "fr":[{"ext":"vtt","url":"https://s.example/auto-fr.vtt"}]}}"#;
        let subs = parse_info(j).unwrap().subs;
        let got: Vec<_> = subs.iter().map(|s| (s.lang.as_str(), s.ext.as_str(), s.url.as_str(), s.auto)).collect();
        assert_eq!(
            got,
            [
                ("en", "srt", "https://s.example/en.srt", false),
                ("ja", "vtt", "https://s.example/auto-ja.vtt", true),
                ("km", "vtt", "https://s.example/km.vtt", false),
            ]
        );
        assert_eq!(subs[2].name, "ខ្មែរ", "control characters dropped");
        assert_eq!(subs[1].name, "Japanese (Original)");
        assert!(parse_info(r#"{"url":"https://v.example/a.mp4","subtitles":[1]}"#).unwrap().subs.is_empty());
        let many: String = (0..150).map(|i| format!(r#""l{i:03}":[{{"ext":"srt","url":"https://s.example/{i}"}}]"#)).collect::<Vec<_>>().join(",");
        let n = parse_info(&format!(r#"{{"url":"https://v.example/a.mp4","subtitles":{{{many}}}}}"#)).unwrap().subs.len();
        assert_eq!(n, MAX_SUBS);
    }

    /// a page with several <video> tags: yt-dlp's generic extractor answers a playlist (entries, no top-level
    /// formats) even with --no-playlist; that was "no-formats" (w3schools html5_video, 2026-12-15). The page's
    /// first playable video is offered, with its own title.
    #[test]
    fn a_page_with_several_videos_offers_the_first() {
        let j = r#"{"_type":"playlist","title":"HTML Video","entries":[{"title":"HTML Video (1)","formats":[{"format_id":"0","ext":"ogv","url":"https://w.example/a.ogg","protocol":"https"},{"format_id":"1","ext":"mp4","url":"https://w.example/a.mp4","protocol":"https"}]},{"title":"HTML Video (2)","formats":[{"format_id":"0","ext":"mp4","url":"https://w.example/b.mp4","protocol":"https"}]}]}"#;
        let i = parse_info(j).unwrap();
        assert_eq!(i.title, "HTML Video (1)");
        assert_eq!(i.formats.iter().map(|f| f.url.as_str()).collect::<Vec<_>>(), ["https://w.example/a.ogg", "https://w.example/a.mp4"]);
        assert_eq!(choices(&i).len(), 1, "one Best entry for formats without a height");
        // an empty or hostile entry list stays "nothing here", never a panic
        for bad in [r#"{"_type":"playlist","entries":[]}"#, r#"{"_type":"playlist","entries":[1,"x",null]}"#] {
            assert!(parse_info(bad).unwrap().formats.is_empty(), "{bad}");
        }
    }

    /// DASH (IDM parity): offered only with a fully checked fragment list (the shape yt-dlp writes for a real .mpd)
    #[test]
    fn dash_fragments_all_or_nothing() {
        let d = |frags: &str| {
            parse_info(&format!(
                r#"{{"title":"t","formats":[{{"format_id":"v","ext":"mp4","url":"https://cdn/x.mpd","protocol":"http_dash_segments","vcodec":"avc1","acodec":"mp4a","height":480,"fragment_base_url":"https://cdn/a/./","fragments":{frags}}}]}}"#
            ))
            .unwrap()
        };
        let i = d(r#"[{"path":"v/init.mp4"},{"path":"v/1.m4s","duration":4},{"url":"https://cdn2/abs/2.m4s"}]"#);
        let f = &i.formats[0].fragments;
        assert_eq!(f.iter().map(|u| u.as_str()).collect::<Vec<_>>(), ["https://cdn/a/v/init.mp4", "https://cdn/a/v/1.m4s", "https://cdn2/abs/2.m4s"]);
        assert_eq!(choices(&i).len(), 1, "DASH with fragments is offered");
        for bad in
            [r#"[{"url":"file:///C:/x"}]"#, r#"[{"path":"v/1.m4s"},{"url":"https://u:p@cdn/x"}]"#, r#"[{"path":"-o"}]"#, r#"[]"#, r#"[{"x":1}]"#]
        {
            let i = d(bad);
            assert!(i.formats[0].fragments.is_empty() && choices(&i).is_empty(), "{bad}");
        }
    }

    /// a portrait video is named by its short side (TikTok: 720x1280 is "720p", 576x1024 "576p")
    #[test]
    fn a_portrait_quality_is_named_by_its_short_side() {
        let i = parse_info(r#"{"title":"t","formats":[{"format_id":"a","ext":"mp4","url":"https://h/a","protocol":"https","vcodec":"h264","acodec":"aac","width":720,"height":1280},{"format_id":"b","ext":"mp4","url":"https://h/b","protocol":"https","vcodec":"h264","acodec":"aac","width":1920,"height":1080}]}"#).unwrap();
        let labels: Vec<String> = choices(&i).into_iter().map(|c| c.label).collect();
        assert_eq!(labels, ["720p", "1080p"]);
    }

    /// (label, container, video id, audio id) of every choice for these formats, as real sites describe them
    fn offered(formats: &str) -> Vec<(String, String, Option<String>, Option<String>)> {
        let i = parse_info(&format!(r#"{{"title":"t","formats":[{formats}]}}"#)).unwrap();
        choices(&i).into_iter().map(|c| (c.label, c.container, c.video_id, c.audio_id)).collect()
    }
    fn row(label: &str, container: &str, v: Option<&str>, a: Option<&str>) -> (String, String, Option<String>, Option<String>) {
        (label.into(), container.into(), v.map(Into::into), a.map(Into::into))
    }

    /// sound that is not AAC or Opus is offered too, in its own type; a zero height is no height ("0p" once)
    #[test]
    fn audio_only_pages_are_offered_in_their_own_type() {
        // archive.org: no vcodec at all, height 0
        let archive = r#"{"format_id":"0","ext":"ogg","url":"https://h/a.ogg","protocol":"https","width":0,"height":0},
            {"format_id":"1","ext":"mp3","url":"https://h/a.mp3","protocol":"https","acodec":"mp3","width":0,"height":0}"#;
        assert_eq!(offered(archive), [row("audio", "mp3", None, Some("1"))]);
        // a podcast: MP3 and nothing else
        let mp3 = r#"{"format_id":"m","ext":"mp3","url":"https://h/a","protocol":"https","vcodec":"none","acodec":"mp3"}"#;
        assert_eq!(offered(mp3), [row("audio", "mp3", None, Some("m"))]);
        for ext in ["ogg", "flac", "wav"] {
            let f = format!(r#"{{"format_id":"x","ext":"{ext}","url":"https://h/a","protocol":"https","vcodec":"none","acodec":"{ext}"}}"#);
            assert_eq!(offered(&f), [row("audio", ext, None, Some("x"))]);
        }
        // a type GDM does not write is not offered
        assert!(offered(r#"{"format_id":"x","ext":"exe","url":"https://h/a","protocol":"https","vcodec":"none","acodec":"x"}"#).is_empty());
        // TikTok: the sound beside the video
        let tiktok = r#"{"format_id":"audio","ext":"mp3","url":"https://h/a","protocol":"https","vcodec":"none","acodec":"mp3"},
            {"format_id":"v","ext":"mp4","url":"https://h/v","protocol":"https","vcodec":"h264","acodec":"aac","width":576,"height":1024}"#;
        assert_eq!(offered(tiktok), [row("576p", "mp4", Some("v"), None), row("audio", "mp3", None, Some("audio"))]);
    }

    /// MP4 parts make an MP4, which plays everywhere: a picture without any sound (Instagram) and a sound whose codec
    /// the page does not name (TED) were both saved as .mkv. A WebM sound still needs Matroska.
    #[test]
    fn mp4_parts_make_an_mp4() {
        let made = |formats: &str| {
            let c = choices(&parse_info(&format!(r#"{{"title":"t","formats":[{formats}]}}"#)).unwrap());
            (c[0].container.clone(), c[0].audio_id.clone())
        };
        let v = r#"{"format_id":"v","url":"https://v.example/v.mp4","protocol":"https","ext":"mp4","height":640,"width":640,"vcodec":"avc1.42c01f","acodec":"none"}"#;
        let hls = r#"{"format_id":"v","url":"https://v.example/v.m3u8","protocol":"m3u8_native","ext":"mp4","height":480,"vcodec":"avc1.64001f","acodec":"none"}"#;
        let hevc = r#"{"format_id":"v","url":"https://v.example/h.mp4","protocol":"https","ext":"mp4","height":1080,"vcodec":"hvc1.1.6.L120","acodec":"none"}"#;
        let vp9 =
            r#"{"format_id":"v","url":"https://v.example/v.webm","protocol":"https","ext":"webm","height":1080,"vcodec":"vp9","acodec":"none"}"#;
        let unnamed = r#"{"format_id":"a","url":"https://v.example/a.m3u8","protocol":"m3u8_native","ext":"mp4","vcodec":"none"}"#;
        let m4a = r#"{"format_id":"a","url":"https://v.example/a.m4a","protocol":"https","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2"}"#;
        let opus = r#"{"format_id":"a","url":"https://v.example/a.webm","protocol":"https","ext":"webm","vcodec":"none","acodec":"opus"}"#;
        assert_eq!(made(v), ("mp4".into(), None));
        assert_eq!(made(hls), ("mp4".into(), None));
        assert_eq!(made(vp9), ("webm".into(), None));
        for (pic, sound, want) in
            [(hls, unnamed, "mp4"), (v, m4a, "mp4"), (hevc, m4a, "mp4"), (v, opus, "mkv"), (vp9, m4a, "mkv"), (vp9, opus, "mkv")]
        {
            assert_eq!(made(&format!("{pic},{sound}")), (want.into(), Some("a".into())), "{pic} {sound}");
        }
    }

    /// a file that is taken as the site has it keeps its own type (Facebook's MP4 was saved as .mkv)
    #[test]
    fn a_whole_file_keeps_its_own_type() {
        let facebook = r#"{"format_id":"sd","ext":"mp4","url":"https://h/s","protocol":"https"},{"format_id":"hd","ext":"mp4","url":"https://h/h","protocol":"https"}"#;
        assert_eq!(offered(facebook), [row("best", "mp4", Some("hd"), None)]);
        let archive = r#"{"format_id":"0","ext":"ogv","url":"https://h/0","protocol":"https","width":533,"height":300},
            {"format_id":"2","ext":"avi","url":"https://h/2","protocol":"https","width":1280,"height":720}"#;
        assert_eq!(offered(archive), [row("720p", "avi", Some("2"), None), row("300p", "ogv", Some("0"), None)]);
        // no height and no sound of its own: the page's sound goes with it, never a silent video
        let silent = r#"{"format_id":"v","ext":"mp4","url":"https://h/v","protocol":"https","vcodec":"avc1","acodec":"none"},
            {"format_id":"a","ext":"m4a","url":"https://h/a","protocol":"https","vcodec":"none","acodec":"mp4a.40.2"}"#;
        assert_eq!(offered(silent)[0], row("best", "mp4", Some("v"), Some("a")));
    }

    #[test]
    fn unknown_height_gets_one_best_choice() {
        let i = parse_info(r#"{"title":"t","formats":[{"format_id":"0","ext":"mp4","url":"https://h/v.m3u8","protocol":"m3u8_native"}]}"#).unwrap();
        let c = choices(&i);
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].label.as_str(), c[0].container.as_str(), c[0].video_id.as_deref()), ("best", "mkv", Some("0")));
    }

    #[test]
    fn argv_shape_and_url_after_double_dash() {
        let a = ytdlp_args("https://example.com/watch?v=1", "").unwrap();
        assert_eq!(a[a.len() - 2], "--");
        assert_eq!(a[a.len() - 1], "https://example.com/watch?v=1");
        assert!(a.contains(&"--dump-single-json".into()) && a.contains(&"--ignore-config".into()));
        let p = a.iter().position(|x| x == "--proxy").unwrap();
        assert_eq!(a[p + 1], "");
        let a = ytdlp_args("http://x.org/v", "socks5://127.0.0.1:9050").unwrap();
        assert_eq!(a[p + 1], "socks5://127.0.0.1:9050");
    }

    #[test]
    fn never_passes_forbidden() {
        for (u, p) in [("https://a.b/c", ""), ("https://a.b/c?x=--exec", "http://p:1"), ("https://a.b/-o", "")] {
            for arg in ytdlp_args(u, p).unwrap() {
                assert!(!FORBIDDEN.contains(&arg.as_str()), "{arg}");
                assert!(!FORBIDDEN.iter().any(|f| arg.starts_with(&format!("{f}="))), "{arg}");
            }
        }
    }

    #[test]
    fn cookies_only_for_the_page_host_and_deleted() {
        assert_eq!(
            cookies_txt("www.site.example", true, "sid=a1; pref=x=y").unwrap(),
            "# Netscape HTTP Cookie File
www.site.example	FALSE	/	TRUE	0	sid	a1
www.site.example	FALSE	/	TRUE	0	pref	x=y
"
        );
        for bad in [
            "a=1	b",
            "a=1
.evil.example	TRUE",
            "=x",
            "novalue",
            "#HttpOnly_a=1",
        ] {
            assert_eq!(cookies_txt("h", false, bad), Err("bad-cookie".into()), "{bad:?}");
        }
        let dir = std::env::temp_dir();
        let c = CookieFile::create(&dir, "https://www.site.example/watch?v=1", "sid=a1").unwrap();
        let p = c.path().to_path_buf();
        assert!(std::fs::read_to_string(&p).unwrap().contains("www.site.example	FALSE	/	TRUE	0	sid	a1"));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&p).unwrap().permissions()) & 0o777, 0o600);
        let a = ytdlp_args_with("https://www.site.example/watch?v=1", "", Some(&c), None, None).unwrap();
        let i = a.iter().position(|x| x == "--cookies").unwrap();
        assert_eq!((a[i + 1].as_str(), a[i + 2].as_str()), (p.to_str().unwrap(), "--"));
        assert!(!a.iter().any(|x| x == "--cookies-from-browser"));
        drop(c);
        assert!(!p.exists(), "deleted on drop");
        assert!(CookieFile::create(&dir, "file:///x", "a=1").is_err());
    }

    #[test]
    fn the_page_that_plays_a_stream_and_the_browser_go_as_one_argument_each() {
        let f = |r, u| ytdlp_args_with("https://cdn.example/m.m3u8", "", None, r, u);
        let a = f(Some("https://site.example/"), Some("--exec=calc")).unwrap();
        assert!(a.ends_with(&["--referer=https://site.example/", "--user-agent=--exec=calc", "--", "https://cdn.example/m.m3u8"].map(String::from)));
        assert_eq!(f(Some("file:///x"), None), Err("bad-url".into()));
        assert_eq!(f(None, Some("a\r\nCookie: x")).unwrap(), ytdlp_args("https://cdn.example/m.m3u8", "").unwrap());
    }

    #[test]
    fn m01_option_looking_urls_refused() {
        for u in [
            "--exec=calc",
            "--exec calc",
            "-o x",
            "file:///C:/Windows/win.ini",
            "ftp://a.b/c",
            "https://user:pw@a.b/c",
            "https://a.b/c\n--exec",
            "https://a.b/c d",
            "",
            "data:text/plain,hi",
        ] {
            assert_eq!(ytdlp_args(u, ""), Err("bad-url".into()), "{u}");
        }
        assert_eq!(ytdlp_args("https://a.b/c", "--exec=calc"), Err("bad-proxy".into()));
        assert_eq!(ytdlp_args("https://a.b/c", "file:///x"), Err("bad-proxy".into()));
    }

    const J: &str = r#"{
      "title": "Clip", "duration": 61.5, "is_live": false,
      "formats": [
        {"format_id":"drm1","ext":"mp4","url":"https://cdn/drm","protocol":"https","vcodec":"avc1.640028","acodec":"none","height":2160,"tbr":9000,"has_drm":true},
        {"format_id":"140","ext":"m4a","url":"https://cdn/a140","protocol":"https","vcodec":"none","acodec":"mp4a.40.2","tbr":129,"filesize":1000},
        {"format_id":"251","ext":"webm","url":"https://cdn/a251","protocol":"https","vcodec":"none","acodec":"opus","tbr":140,"filesize":900},
        {"format_id":"137","ext":"mp4","url":"https://cdn/v137","protocol":"https","vcodec":"avc1.640028","acodec":"none","height":1080,"tbr":4000,"filesize":50000,
         "http_headers":{"User-Agent":"UA","Cookie":"sid=1","authorization":"Bearer x","Referer":"https://site/"}},
        {"format_id":"248","ext":"webm","url":"https://cdn/v248","protocol":"https","vcodec":"vp9","acodec":"none","height":1080,"tbr":5000},
        {"format_id":"303","ext":"webm","url":"https://cdn/v303","protocol":"https","vcodec":"vp9","acodec":"none","height":1440,"tbr":8000,"filesize_approx":80000},
        {"format_id":"18","ext":"mp4","url":"https://cdn/m18","protocol":"https","vcodec":"avc1.42001E","acodec":"mp4a.40.2","height":360,"tbr":500,"filesize":7000},
        {"format_id":"hls-720","ext":"mp4","url":"https://cdn/720.m3u8","protocol":"m3u8_native","vcodec":"avc1.4d401f","acodec":"mp4a.40.2","height":720,"tbr":2500},
        {"format_id":"dash-480","ext":"mp4","url":"https://cdn/x.mpd","protocol":"http_dash_segments","vcodec":"avc1","acodec":"none","height":480},
        {"format_id":"local","ext":"mp4","url":"file:///C:/x.mp4","protocol":"file","vcodec":"avc1","acodec":"mp4a","height":240}
      ]}"#;

    #[test]
    fn parses_and_strips_credentials() {
        let i = parse_info(J).unwrap();
        assert_eq!((i.title.as_str(), i.duration, i.is_live, i.drm, i.truncated), ("Clip", Some(61.5), false, false, false));
        assert_eq!(i.formats.len(), 9, "file: format dropped");
        let f = i.formats.iter().find(|f| f.id == "137").unwrap();
        assert_eq!(f.http_headers.len(), 2);
        assert!(f.http_headers.iter().all(|(k, _)| !k.eq_ignore_ascii_case("cookie") && !k.eq_ignore_ascii_case("authorization")));
        assert!(i.formats[0].has_drm);
        assert_eq!(i.formats.iter().find(|f| f.id == "303").unwrap().filesize, Some(80000));
    }

    #[test]
    fn m06_choices() {
        let c = choices(&parse_info(J).unwrap());
        let labels: Vec<&str> = c.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["1440p", "1080p", "720p", "360p", "audio"], "no 2160 (DRM), no 480 (DASH)");
        assert_eq!((c[0].video_id.as_deref(), c[0].audio_id.as_deref(), c[0].est_size), (Some("303"), Some("251"), Some(80900)));
        assert_eq!((c[1].video_id.as_deref(), c[1].audio_id.as_deref(), c[1].est_size), (Some("137"), Some("140"), Some(51000)));
        assert_eq!((c[2].video_id.as_deref(), c[2].audio_id.as_deref()), (Some("hls-720"), None), "muxed HLS needs no audio");
        assert_eq!((c[3].container.as_str(), c[3].est_size), ("mp4", Some(7000)));
        assert_eq!((c[4].audio_id.as_deref(), c[4].container.as_str()), (Some("140"), "m4a"));
    }

    #[test]
    fn drm_only_and_top_level_flag() {
        let all = r#"{"title":"t","formats":[{"format_id":"a","url":"https://c/a","has_drm":true,"vcodec":"avc1","height":720}]}"#;
        let i = parse_info(all).unwrap();
        assert!(i.drm && choices(&i).is_empty());
        // yt-dlp already removed the DRM formats and left only `_has_drm`
        let i = parse_info(r#"{"title":"t","_has_drm":true,"formats":[]}"#).unwrap();
        assert!(i.drm);
        let i = parse_info(r#"{"title":"t","_has_drm":true,"formats":[{"url":"https://c/a","vcodec":"avc1","height":1}]}"#).unwrap();
        assert!(!i.drm);
    }

    /// 70 pictures qualities must not push out the sound; a dubbed track with more bits must not win; a track whose
    /// codec is not named is still sound
    #[test]
    fn the_sound_is_never_lost_or_dubbed() {
        let v: Vec<String> = (0..70)
            .map(|n| format!(r#"{{"format_id":"v{n}","url":"https://c/v{n}","vcodec":"avc1","acodec":"none","height":{}}}"#, n + 100))
            .collect();
        let a = r#"{"format_id":"orig","url":"https://c/o","vcodec":"none","acodec":"mp4a","tbr":100,"language_preference":10},{"format_id":"dub","url":"https://c/d","vcodec":"none","acodec":"mp4a","tbr":190,"language_preference":-1}"#;
        let c = choices(&parse_info(&format!(r#"{{"formats":[{a},{}]}}"#, v.join(","))).unwrap());
        assert_eq!((c[0].height, c[0].audio_id.as_deref()), (Some(169), Some("orig")));
        let c = choices(
            &parse_info(r#"{"formats":[{"format_id":"a","url":"https://c/a","vcodec":"none"},{"format_id":"v","url":"https://c/v","vcodec":"avc1","acodec":"none","height":720}]}"#)
                .unwrap(),
        );
        assert_eq!(c[0].audio_id.as_deref(), Some("a"));
    }

    #[test]
    fn limits_and_odd_shapes() {
        let fs: Vec<String> =
            (0..70).map(|n| format!(r#"{{"format_id":"{n}","url":"https://c/{n}","vcodec":"avc1","acodec":"none","height":{n}}}"#)).collect();
        let i = parse_info(&format!(r#"{{"formats":[{}]}}"#, fs.join(","))).unwrap();
        assert_eq!((i.formats.len(), i.truncated), (64, true));
        assert_eq!((i.formats[0].id.as_str(), choices(&i)[0].height), ("6", Some(69)), "the best ones are last, and stay");
        assert_eq!(choices(&i).len(), MAX_CHOICES);
        assert_eq!(parse_info(&" ".repeat(MAX_JSON + 1)), Err("too-large".into()));
        assert_eq!(parse_info("[1]"), Err("bad-json".into()));
        let i = parse_info(r#"{"title":"one","url":"https://c/v.mp4","ext":"mp4","height":"720","has_drm":"maybe"}"#).unwrap();
        assert_eq!((i.formats.len(), i.formats[0].protocol.as_str(), i.formats[0].height, i.drm), (1, "https", None, false));
    }
}
