// SPDX-License-Identifier: RPL-1.5
//! Video (F07, ADR-4/ADR-6, D10). Paste a page address => yt-dlp runs extract-only (`-J`) through GDM's policy
//! relay with no credential (M-08); the only cookie it ever gets is the one the browser extension sent with the
//! user's own click on that page's video button, for that page's host, in a temp file deleted after the run
//! (v2: members-only and age-checked videos) => the quality popup => one row in the main list, run like any job
//! (pause, resume, queues, exit, restart): GDM fetches each chosen stream itself (http in 10 MiB ranges, HLS/DASH
//! segment by segment) into `.gdm-media-<row id>` next to the final file, recording after every whole unit how far
//! it got, so a pause, a crash or an update loses at most one unit => ffmpeg muxes the LOCAL files only
//! (`-protocol_whitelist file,pipe`) => ffprobe confirms video + audio (M-06) => the final name goes through the
//! media extension allowlist (M-02) and the sanitizer, then Mark-of-the-Web and the antivirus (N-05). The parts
//! folder goes only when the row is finished or removed.
//! DRM => a clear refusal, never a workaround (M-04, D10). Live streams: not in v1.0 (clear message).
use crate::app::{lock, App};
use gdm_core::relay::{Relay, Route};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Serialize, Clone, Debug)]
pub struct ChoiceView {
    pub label: String,
    pub height: Option<u32>,
    pub container: String,
    pub est_size: Option<u64>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Probe {
    pub token: String,
    pub title: String,
    /// a live stream: recorded from now on
    pub live: bool,
    pub choices: Vec<ChoiceView>,
    /// subtitle tracks (IDM parity): one may be put into a video choice's file
    pub subs: Vec<SubView>,
}

#[derive(Serialize, Clone, Debug)]
pub struct SubView {
    pub name: String,
    pub lang: String,
    pub auto: bool,
}

/// what the extension sent with a video button or stream click (`gdm_bridge::Msg::Video`)
#[derive(Clone, Default)]
pub struct Sent {
    pub cookie: Option<String>,
    pub referrer: Option<String>,
    pub title: Option<String>,
    pub ua: Option<String>,
    /// clicked in a private window: its session and its row stay apart from the usual ones
    pub private: bool,
}

/// page -> what came with its click (memory only, last 20, 30 min)
static PAGES: std::sync::Mutex<Vec<(String, Sent, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());
const PAGE_TTL: Duration = Duration::from_secs(30 * 60);

pub fn remember_page(page: &str, sent: Sent) {
    let mut v = lock(&PAGES);
    v.retain(|(p, s, at)| (p != page || s.private != sent.private) && at.elapsed() < PAGE_TTL);
    v.push((page.to_string(), sent, std::time::Instant::now()));
    let n = v.len();
    if n > 20 {
        v.drain(..n - 20);
    }
}

/// what the click sent, from that kind of window only
fn page_sent(page: &str, private: bool) -> Sent {
    lock(&PAGES).iter().find(|(p, s, at)| p == page && s.private == private && at.elapsed() < PAGE_TTL).map(|(_, s, _)| s.clone()).unwrap_or_default()
}

/// requests/tunnels the last yt-dlp run's relay passed on (E2E evidence for ADR-6)
pub static LAST_RELAY_SERVED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub struct Pending {
    pub page: String,
    pub info: gdm_media::Info,
    pub choices: Vec<gdm_media::Choice>,
    /// the user typed or confirmed the page: its row may reach its host on the LAN (W-02, `jobs.allow_private`)
    pub lan_ok: bool,
    /// looked up with a private window's session
    pub private: bool,
}

/// `job.json` in the parts folder: what to fetch, written when the row is made and when an address is resolved or
/// refreshed. It sits in the user's download folder, so it is untrusted when read back (`check_manifest`); the
/// page always comes from the row in GDM's database, never from here.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Manifest {
    pub container: String,
    pub video: bool,
    pub audio: bool,
    pub parts: Vec<Part>,
    /// the subtitle track put into the file (a video in mp4/mkv/webm only); fetched as `sub.<ext>` first
    #[serde(default)]
    pub sub: Option<SubPart>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SubPart {
    /// found again by (lang, auto) in a fresh probe when its address expires
    pub lang: String,
    pub auto: bool,
    pub name: String,
    /// srt | vtt
    pub ext: String,
    pub url: String,
}

impl SubPart {
    fn file(&self) -> String {
        format!("sub.{}", self.ext)
    }
}

/// a subtitle file larger than this is refused (a feature film's SRT is ~100 KB)
const MAX_SUB: usize = 8 << 20;
/// containers a subtitle track can go into, and the subtitle codec each gets
fn sub_codec(container: &str) -> Option<&'static str> {
    match container {
        "mp4" => Some("mov_text"),
        "mkv" => Some("srt"),
        "webm" => Some("webvtt"),
        _ => None,
    }
}

/// ISO 639-2 for the track's language tag (players show it); unknown codes get none, never the raw code
fn iso639_2(lang: &str) -> Option<&'static str> {
    let base = lang.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    let t = [
        ("km", "khm"),
        ("en", "eng"),
        ("th", "tha"),
        ("vi", "vie"),
        ("lo", "lao"),
        ("my", "mya"),
        ("zh", "zho"),
        ("ja", "jpn"),
        ("ko", "kor"),
        ("fr", "fra"),
        ("de", "deu"),
        ("es", "spa"),
        ("pt", "por"),
        ("ru", "rus"),
        ("ar", "ara"),
        ("hi", "hin"),
        ("id", "ind"),
        ("ms", "msa"),
        ("it", "ita"),
        ("tl", "tgl"),
        ("fil", "fil"),
    ];
    t.iter().find(|(a, _)| *a == base).map(|(_, b)| *b)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Part {
    pub file: String,
    /// yt-dlp's format id: found again in a fresh probe when the address expires
    pub format: String,
    /// yt-dlp's size estimate (progress only)
    pub est: Option<u64>,
    /// what yt-dlp says the stream's server wants to see (`send_headers` picks and checks them)
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub src: Src,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Src {
    Http {
        url: String,
    },
    Hls {
        url: String,
    },
    /// `CHUNK`-sized ranges fetched in parallel; total 0 = the server has no ranges: one whole GET
    Ranges {
        url: String,
        total: u64,
    },
    /// a live stream's playlist, recorded from now on (live.rs)
    Live {
        url: String,
    },
    /// fetched in order, appended to one file
    Segs {
        segs: Vec<Seg>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Seg {
    pub url: String,
    /// AES-128 key address and IV (never the key itself)
    pub key: Option<(String, [u8; 16])>,
    /// HLS `#EXT-X-BYTERANGE`: (offset, length) of this segment in its resource; None = all of it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<(u64, u64)>,
}

/// a media playlist as GDM fetches it
pub(crate) struct HlsList {
    /// (media sequence number, discontinuity number, segment)
    pub segs: Vec<(u64, u64, Seg)>,
    pub init: Option<Seg>,
    pub ended: bool,
    pub target: Duration,
    pub band: Option<u64>,
}

const CHUNK: u64 = 10 << 20;
const MAX_SEGMENT: u64 = 256 << 20;
const MAX_CONNS: usize = 16;
/// segments that came before their turn wait in memory: past this much, only the next one to write goes on
const AHEAD: u64 = if cfg!(test) { 256 << 10 } else { 64 << 20 };

impl Src {
    fn url(&self) -> Option<&str> {
        match self {
            Src::Http { url } | Src::Hls { url } | Src::Live { url } | Src::Ranges { url, .. } => Some(url),
            Src::Segs { segs } => segs.first().map(|s| s.url.as_str()),
        }
    }

    fn of(f: &gdm_media::Format) -> Src {
        if f.protocol.starts_with("m3u8") {
            Src::Hls { url: f.url.clone() }
        } else if f.protocol == "http_dash_segments" {
            // DASH: yt-dlp read the .mpd; GDM fetches init + segments itself, like HLS
            Src::Segs { segs: f.fragments.iter().map(|u| Seg { url: u.to_string(), key: None, range: None }).collect() }
        } else {
            Src::Http { url: f.url.clone() }
        }
    }
}

/// ffmpeg's argv for joining the parts (and the subtitle) into `out`. Every input is opened with its demuxer pinned
/// from the name GDM gave it (an HLS part: from its first bytes) and with the protocol and demuxer lists set again
/// for that input (ffmpeg resets per-file options at each -i), so hls/concat/image2/... (which can open other local
/// files) are never reached (security review G7). Streams by role: video from the first part, sound from the second
/// (or the first's own), the subtitle last; audio and video are copied, the subtitle gets the container's codec.
fn mux_args(inputs: &[(String, &str)], sub: Option<(&str, &SubPart)>, container: &str, out: &str) -> Result<Vec<String>, String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-loglevel", "error"].map(String::from).to_vec();
    let open = |a: &mut Vec<String>, demux: &str, path: &str| {
        a.extend(
            [
                "-protocol_whitelist",
                "file,pipe",
                "-format_whitelist",
                "mpegts,mov,mp4,m4a,matroska,webm,aac,mp3,ogg,flac,wav,avi,flv,srt,webvtt",
                "-f",
                demux,
                "-i",
                path,
            ]
            .map(String::from),
        );
    };
    for (path, demux) in inputs {
        open(&mut a, demux, path);
    }
    let Some((path, s)) = sub else {
        if inputs.len() == 2 {
            a.extend(["-map", "0:v:0", "-map", "1:a:0"].map(String::from));
        }
        a.extend(["-c", "copy", "-y", out].map(String::from));
        return Ok(a);
    };
    let codec = sub_codec(container).ok_or("media-manifest")?;
    open(&mut a, if s.ext == "srt" { "srt" } else { "webvtt" }, path);
    match inputs.len() {
        2 => a.extend(["-map", "0:v:0", "-map", "1:a:0"].map(String::from)),
        // one part: its picture, and its own sound when it has one (a progressive format)
        _ => a.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(String::from)),
    }
    a.extend(["-map".to_string(), format!("{}:s:0", inputs.len()), "-c".into(), "copy".into(), "-c:s".into(), codec.into()]);
    a.extend(["-metadata:s:s:0".to_string(), format!("title={}", s.name)]);
    if let Some(l) = iso639_2(&s.lang) {
        a.extend(["-metadata:s:s:0".to_string(), format!("language={l}")]);
    }
    a.extend(["-disposition:s:0", "default", "-y", out].map(String::from));
    Ok(a)
}

/// only the names `media_add` writes: video|audio + "." + a media ext (or ts/bin), one container ext
pub fn check_manifest(m: &Manifest) -> Result<(), String> {
    let ext_ok = |e: &str| gdm_media::MEDIA_EXTS.contains(&e) || e == "ts" || e == "bin";
    let file_ok = |f: &str| f.split_once('.').is_some_and(|(t, e)| (t == "video" || t == "audio") && ext_ok(e));
    let sub_ok = m.sub.as_ref().is_none_or(|s| {
        m.video
            && sub_codec(&m.container).is_some()
            && (s.ext == "srt" || s.ext == "vtt")
            && !s.lang.is_empty()
            && s.lang.len() <= 24
            && s.lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && s.name.chars().count() <= 60
            && !s.name.chars().any(char::is_control)
            && url::Url::parse(&s.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
    });
    let ok = sub_ok
        && gdm_media::MEDIA_EXTS.contains(&m.container.as_str())
        && (1..=2).contains(&m.parts.len())
        && m.parts.iter().all(|p| file_ok(&p.file))
        && (m.parts.len() == 1 || m.parts[0].file != m.parts[1].file);
    if ok {
        Ok(())
    } else {
        Err("media-manifest".into())
    }
}

/// Referer, Origin and User-Agent only, and only plain ones: many video servers answer 403 without the page's
/// Referer. Nothing else yt-dlp names is sent, and never a credential (M-08). Also applied to what job.json says.
pub(crate) fn send_headers(h: &[(String, String)]) -> Vec<(String, String)> {
    let page =
        |v: &str| url::Url::parse(v).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none());
    h.iter()
        .filter(|(k, v)| {
            v.len() <= 2048
                && gdm_core::reqwest::header::HeaderValue::from_str(v).is_ok()
                && match k.to_ascii_lowercase().as_str() {
                    "user-agent" => true,
                    "referer" | "origin" => page(v),
                    _ => false,
                }
        })
        .cloned()
        .collect()
}

/// the HTTP client for a video row (W-02 policy: the row's page host may be on the LAN, nothing else private).
/// `get` checks every address first, as the resolver never sees an IP literal.
#[derive(Clone)]
pub struct Net {
    client: gdm_core::reqwest::Client,
    policy: Arc<gdm_core::net::Policy>,
    /// sent with every request (one stream's, `Net::with`)
    headers: Vec<(String, String)>,
    /// the page's host: the only one [Allow] can grant (job_allow_private stores it)
    page_host: String,
}

impl Net {
    /// `lan_ok`: the row's `allow_private` names this page's host (W-02, `lan_ok_for`): only then may the page's
    /// own host be on the LAN
    pub fn new(page: &str, lan_ok: bool) -> Result<Net, String> {
        let page_host = url::Url::parse(page).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
        let allow = if lan_ok && !page_host.is_empty() { vec![page_host.clone()] } else { vec![] };
        let policy = Arc::new(gdm_core::net::Policy { allow_private: allow });
        Ok(Net { client: gdm_core::net::client(policy.clone(), false, Duration::from_secs(30))?, policy, headers: vec![], page_host })
    }

    /// the same client for one stream, with that stream's headers
    pub(crate) fn with(&self, headers: &[(String, String)]) -> Net {
        Net { headers: send_headers(headers), ..self.clone() }
    }

    pub fn get(&self, u: &str) -> Result<gdm_core::reqwest::RequestBuilder, String> {
        let u = url::Url::parse(u).map_err(|_| "bad-url")?;
        // the page's own host is refused in the engine's shape ("Forbidden: …"): the row offers the same [Allow],
        // which grants exactly that host (W-02). Any other private host is a plain refusal: [Allow] could not grant it
        self.policy.check_url(&u).map_err(|e| {
            if u.host_str().is_some_and(|h| h.eq_ignore_ascii_case(&self.page_host)) {
                format!("Forbidden: {e:?}")
            } else {
                format!("forbidden {e:?}")
            }
        })?;
        Ok(self.headers.iter().fold(self.client.get(u), |r, (k, v)| r.header(k.as_str(), v.as_str())))
    }
}

/// W-02: the row's `allow_private` names its page's host (an address changed later, to another host, is not
/// covered by a grant made for the old one)
pub(crate) fn lan_ok_for(page: &str, allowed: Option<&str>) -> bool {
    let host = url::Url::parse(page).ok().and_then(|u| u.host_str().map(String::from));
    matches!((host, allowed), (Some(h), Some(a)) if !a.is_empty() && h.eq_ignore_ascii_case(a))
}

/// 403/410 = the signed address expired (refresh it); 5xx/429 = try again
fn status_err(st: gdm_core::reqwest::StatusCode) -> Option<String> {
    match st.as_u16() {
        403 | 410 => Some(format!("expired http {st}")),
        429 => Some(format!("net: http {st}")),
        _ if st.is_server_error() => Some(format!("net: http {st}")),
        _ => None,
    }
}

/// the answer to a request without a Range is all of the file: a "206" must say that it is, and then be that long
/// (the size returned), or it would leave a hole
fn whole_size(r: &gdm_core::reqwest::Response) -> Result<Option<u64>, String> {
    if r.status().as_u16() != 206 {
        return Ok(None);
    }
    match gdm_core::http::content_range(r.headers()) {
        Some((0, b, Some(total))) if total == b + 1 => Ok(Some(total)),
        _ => Err("segment-range".into()),
    }
}

/// a server's words where a stream's bytes belong: its address counts as expired (`status_err`)
const WORDS_NOT_VIDEO: &str = "expired: words, not video";

pub fn parts_dir(job_dir: &Path, id: &str) -> PathBuf {
    job_dir.join(format!(".gdm-media-{id}"))
}

/// the parts folder when this row is a video job
pub fn parts_of(engine: &gdm_core::Engine, id: &str) -> Option<PathBuf> {
    let p = parts_dir(&engine.job(id).ok()?.dir, id);
    p.join("job.json").is_file().then_some(p)
}

/// removing a video row deletes what it fetched so far
pub fn forget(engine: &gdm_core::Engine, id: &str) {
    if let Some(p) = parts_of(engine, id) {
        let _ = std::fs::remove_dir_all(p);
    }
}

pub(crate) fn save_json(path: &Path, m: &Manifest) -> Result<(), String> {
    write_atomic(path, &serde_json::to_vec(m).map_err(|e| e.to_string())?)
}

pub(crate) fn write_atomic(path: &Path, b: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, b).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// a part whose address changed meaning (other size, other segment count) starts over
fn reset_part(dir: &Path, file: &str) {
    for f in [file.to_string(), format!("{file}.at"), format!("{file}.units")] {
        let _ = std::fs::remove_file(dir.join(f));
    }
}

/// what a part is by its own bytes (the page's word for it may be wrong), as one of the demuxers `mux` allows; None:
/// not known. HLS: MPEG-TS, fragmented MP4 (CMAF) or bare AAC / MP3 sound, each possibly behind ID3 tags
/// (RFC 8216 3.2-3.4)
fn demuxer(p: &Path) -> std::io::Result<Option<&'static str>> {
    use std::io::Read;
    let mut b = Vec::new();
    std::fs::File::open(p)?.take(1 << 20).read_to_end(&mut b)?;
    let mut at = 0;
    while let Some(h) = b.get(at..at + 10).filter(|h| h.starts_with(b"ID3")) {
        at += 10 + h[6..10].iter().fold(0, |n, x| n << 7 | usize::from(x & 0x7f));
    }
    let b = b.get(at..).unwrap_or(&[]);
    const MOV: [&[u8]; 9] = [b"ftyp", b"styp", b"moov", b"moof", b"sidx", b"free", b"skip", b"wide", b"mdat"];
    Ok(Some(match b {
        [_, _, _, _, t @ ..] if MOV.iter().any(|k| t.starts_with(k)) => "mov",
        [0x1a, 0x45, 0xdf, 0xa3, ..] => "matroska",
        [b'O', b'g', b'g', b'S', ..] => "ogg",
        [b'f', b'L', b'a', b'C', ..] => "flac",
        [b'F', b'L', b'V', ..] => "flv",
        [b'R', b'I', b'F', b'F', _, _, _, _, t @ ..] if t.starts_with(b"AVI ") => "avi",
        [b'R', b'I', b'F', b'F', _, _, _, _, t @ ..] if t.starts_with(b"WAVE") => "wav",
        [0xff, x, ..] if x & 0xf6 == 0xf0 => "aac",
        [0xff, x, ..] if x & 0xe0 == 0xe0 => "mp3",
        [0x47, ..] => "mpegts",
        _ => return Ok(None),
    }))
}

/// the demuxer that reads a file of this type
fn type_demuxer(ext: &str) -> &str {
    match ext {
        "mp4" | "m4a" | "mov" | "m4v" | "3gp" => "mov",
        "mkv" | "webm" => "matroska",
        "ogg" | "ogv" | "opus" => "ogg",
        e => e,
    }
}

/// Windows: a helper process and all it starts (yt-dlp's unpacked Python) are in a Job Object of their own, which
/// kills them when it is dropped: the run ended, was cancelled (killing only the first process left yt-dlp's child
/// working on), or GDM itself ended, however it did.
#[cfg(windows)]
struct Group(usize);

#[cfg(windows)]
impl Drop for Group {
    fn drop(&mut self) {
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(self.0 as _)) };
    }
}

/// ponytail: assigned right after spawn; a child started in those microseconds escapes (yt-dlp unpacks first)
#[cfg(windows)]
fn contain(child: &tokio::process::Child) -> Option<Group> {
    use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
    unsafe {
        let j = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
        let g = Group(j.0 as usize);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = std::mem::size_of_val(&info) as u32;
        SetInformationJobObject(j, JobObjectExtendedLimitInformation, &info as *const _ as *const _, size).ok()?;
        AssignProcessToJobObject(j, HANDLE(child.raw_handle()? as _)).ok()?;
        Some(g)
    }
}

fn work_dir(data: &Path) -> Result<PathBuf, String> {
    let d = data
        .join("media-work")
        .join(format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d)
}

/// run a held component with a minimal environment in `cwd`; stdout capped at `cap` bytes
pub async fn run_component(data: &Path, exe: &str, args: &[String], cwd: &Path, cap: usize, timeout: Duration) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt;
    let (held, path) = crate::components::hold(data, exe)?;
    let mut c = tokio::process::Command::new(&path);
    c.args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for k in ["SystemRoot", "SystemDrive", "WINDIR", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE"] {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    // yt-dlp's config/cache lookups land in the empty work folder (also --ignore-config / --no-cache-dir)
    c.env("TEMP", cwd).env("TMP", cwd).env("APPDATA", cwd).env("USERPROFILE", cwd).env("HOME", cwd);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = c.kill_on_drop(true).spawn().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let _group = contain(&child);
    drop(held); // the process has its own image open now (M-05)
    let mut out = child.stdout.take().ok_or("no stdout")?;
    let mut err = child.stderr.take().ok_or("no stderr")?;
    let err_task = tokio::spawn(async move {
        let mut e = Vec::new();
        let mut c = [0u8; 4096];
        while let Ok(n) = err.read(&mut c).await {
            if n == 0 {
                break;
            }
            if e.len() < 16 * 1024 {
                e.extend_from_slice(&c[..n]);
            }
        }
        e
    });
    let read = async {
        let mut buf = Vec::new();
        // on the heap: an array held across .await made this future, and every caller's, 64 KB bigger
        let mut chunk = vec![0u8; 65536];
        loop {
            let n = out.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if buf.len() + n > cap {
                return Err("output-too-large".to_string());
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let st = child.wait().await.map_err(|e| e.to_string())?;
        if !st.success() {
            let e = err_task.await.unwrap_or_default();
            // yt-dlp's "ERROR:" line, which it may explain on more lines below; else the last one (ffmpeg)
            let e = String::from_utf8_lossy(&e);
            let last = e.lines().rev().find(|l| l.starts_with("ERROR:")).or(e.lines().rev().find(|l| !l.trim().is_empty())).unwrap_or("");
            let last = last.chars().take(300).collect::<String>();
            return Err(format!("{exe} failed: {last}"));
        }
        Ok(buf)
    };
    tokio::time::timeout(timeout, read).await.map_err(|_| format!("{exe} timeout"))?
}

impl App {
    /// a policy relay for one yt-dlp run: the user's proxy routes (or direct), no private destinations
    async fn ytdlp_relay(&self, page_host: &str, lan_ok: bool) -> Result<(Arc<Relay>, Arc<gdm_core::net::Policy>, String), String> {
        let p = lock(&self.settings).proxy.clone();
        let router = crate::proxy::router(&p).unwrap_or_else(|| Arc::new(|_: &url::Url| vec![Route::Direct]));
        let r = Relay::start(router).await.map_err(|e| e.to_string())?;
        // W-02: the user typed or confirmed this page, so its own host may be on the LAN (a NAS); nothing else
        // private. A page the browser sent that nobody confirmed yet (lan_ok false) gets no exemption at all.
        let policy = Arc::new(gdm_core::net::Policy { allow_private: if lan_ok { vec![page_host.to_string()] } else { vec![] } });
        let (u, pw) = r.register(&policy);
        let proxy = format!("http://{u}:{pw}@{}", r.addr);
        Ok((r, policy, proxy))
    }

    /// extract-only yt-dlp for a page (with the cookie the extension sent for it, if still in memory)
    /// `from`: the page that plays `page` when that is a stream or a media file (the click's own, else the row's)
    pub(crate) async fn probe_info(&self, page: &str, lan_ok: bool, from: Option<&str>, private: bool) -> Result<gdm_media::Info, String> {
        if !crate::components::has(&self.data, &crate::components::exe("yt-dlp")) {
            return Err("need-component".into());
        }
        let url = url::Url::parse(page).map_err(|_| "bad-url")?;
        let host = url.host_str().ok_or("bad-url")?.to_string();
        let sent = page_sent(page, private);
        // only the page's site: yt-dlp repeats it to every host the stream names
        let referer = sent.referrer.as_deref().or(from).and_then(|p| gdm_core::net::referer(p, &url));
        let referer = referer.and_then(|r| Some(url::Url::parse(&r).ok()?.join("/").ok()?.to_string()));
        let (relay, _policy, proxy) = self.ytdlp_relay(&host, lan_ok).await?;
        let work = work_dir(&self.data)?;
        let cookies = match sent.cookie.filter(|c| !c.is_empty()).map(|c| gdm_media::CookieFile::create(&work, page, &c)).transpose() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&work);
                return Err(e);
            }
        };
        let out = match gdm_media::ytdlp_args_with(page, &proxy, cookies.as_ref(), referer.as_deref(), sent.ua.as_deref()) {
            Ok(args) => {
                run_component(&self.data, &crate::components::exe("yt-dlp"), &args, &work, gdm_media::MAX_JSON, Duration::from_secs(120)).await
            }
            Err(e) => Err(e),
        };
        drop(cookies);
        let _ = std::fs::remove_dir_all(&work);
        LAST_RELAY_SERVED.store(relay.served.load(std::sync::atomic::Ordering::Relaxed), std::sync::atomic::Ordering::Relaxed);
        drop(relay);
        let out = out.map_err(|e| gdm_media::ytdlp_why(&e).map(String::from).unwrap_or(e))?;
        let mut info = gdm_media::parse_info(&String::from_utf8_lossy(&out))?;
        // a stream's own title is its file's ("master"): the page's says what the video is
        if let Some(t) = sent.title.filter(|t| !t.trim().is_empty()) {
            info.title = t;
        }
        if info.drm {
            return Err("drm".into()); // M-04, D10: no DRM, ever
        }
        if info.is_live {
            // recorded from its HLS playlist (live.rs); a live stream of another kind cannot be
            info.formats.retain(|f| f.protocol.starts_with("m3u8"));
            info.subs.clear();
            if info.formats.is_empty() {
                return Err("live".into());
            }
        }
        Ok(info)
    }

    /// paste a page address: extract-only yt-dlp => the quality list (or a clear refusal)
    /// lan_ok: the page was typed or confirmed by the user (its host may be on the LAN, W-02)
    /// private: asked for from a private window (told all the way from the click, never guessed from what is remembered)
    pub async fn media_probe(self: &Arc<Self>, page: &str, lan_ok: bool, private: bool) -> Result<Probe, String> {
        // boxed: probe_info's state is ~65 KB, and Tauri builds a command's future on the main thread, already deep
        // in WebView2's message loop: unboxed, [Find video] overflowed the release build's main stack (0xC00000FD)
        let info = Box::pin(self.probe_info(page, lan_ok, None, private)).await?;
        let choices = gdm_media::choices(&info);
        if choices.is_empty() {
            return Err("no-formats".into());
        }
        let token = format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        let p = Probe {
            token: token.clone(),
            title: info.title.clone(),
            live: info.is_live,
            choices: choices
                .iter()
                .map(|c| ChoiceView { label: c.label.clone(), height: c.height, container: c.container.clone(), est_size: c.est_size })
                .collect(),
            subs: info.subs.iter().map(|s| SubView { name: s.name.clone(), lang: s.lang.clone(), auto: s.auto }).collect(),
        };
        lock(&self.media).insert(token, Pending { page: page.to_string(), info, choices, lan_ok, private });
        Ok(p)
    }

    /// the user picked a quality: a new row in the list, started like any download
    /// `sub`: an index into the probe's subtitle tracks, put into the file
    pub fn media_start(self: &Arc<Self>, token: &str, choice: usize, sub: Option<usize>) -> Result<(), String> {
        let p = lock(&self.media).remove(token).ok_or("no-probe")?;
        let c = p.choices.get(choice).cloned().ok_or("bad-choice")?;
        let id = self.media_add(&p, &c, sub)?;
        self.start(&id, gdm_core::Unverified::Ask);
        Ok(())
    }

    /// the row (the final name, in the video category folder, reserved like any download) and its parts folder
    pub fn media_add(&self, p: &Pending, c: &gdm_media::Choice, sub: Option<usize>) -> Result<String, String> {
        let sub = match sub {
            None => None,
            // only into a video file of a container that takes text subtitles
            Some(i) if c.video_id.is_some() && sub_codec(&c.container).is_some() => {
                let s = p.info.subs.get(i).ok_or("bad-sub")?;
                Some(SubPart { lang: s.lang.clone(), auto: s.auto, name: s.name.clone(), ext: s.ext.clone(), url: s.url.clone() })
            }
            Some(_) => return Err("bad-sub".into()),
        };
        let fmt = |id: &Option<String>| id.as_ref().and_then(|i| p.info.formats.iter().find(|f| &f.id == i).cloned());
        let mut parts = vec![];
        for (tag, f) in [("video", fmt(&c.video_id)), ("audio", fmt(&c.audio_id))] {
            let Some(f) = f else { continue };
            // HLS segments joined, whatever yt-dlp calls the format: always remuxed by ffmpeg
            let ext = if f.protocol.starts_with("m3u8") {
                "ts"
            } else if gdm_media::MEDIA_EXTS.contains(&f.ext.as_str()) {
                f.ext.as_str()
            } else {
                "bin"
            };
            parts.push(Part {
                file: format!("{tag}.{ext}"),
                format: f.id.clone(),
                est: f.filesize,
                headers: send_headers(&f.http_headers),
                src: Src::of(&f),
            });
        }
        if parts.is_empty() {
            return Err("no-formats".into());
        }
        let cat = self.category_dir(&self.category_for(&format!("x.{}", c.container)));
        std::fs::create_dir_all(&cat).map_err(|e| format!("dir: {e}"))?;
        let name = gdm_core::name::sanitize(&gdm_media::media_name(&p.info.title, &c.container)?);
        let id = self
            .engine
            .add_with_flags(
                gdm_core::NewJob {
                    url: p.page.clone(),
                    dir: cat,
                    name: Some(name),
                    referrer: page_sent(&p.page, p.private).referrer, // kept with the row: "open the page" and a later new look-up
                    typed: p.lan_ok,
                    ..Default::default()
                },
                gdm_core::store::MEDIA | if p.private { gdm_core::store::PRIVATE } else { 0 },
            )
            .map_err(|e| e.code())?;
        let m =
            Manifest { container: c.container.clone(), video: c.video_id.is_some(), audio: c.audio_id.is_some() || c.video_id.is_none(), parts, sub };
        let made = self.engine.job(&id).map_err(|e| e.code()).and_then(|j| {
            let d = parts_dir(&j.dir, &id);
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
            save_json(&d.join("job.json"), &m)
        });
        if let Err(e) = made {
            let _ = self.engine.remove(&id, false);
            return Err(e);
        }
        self.bump();
        Ok(id)
    }

    /// add + run to the end in the caller's task (tests)
    pub async fn media_job(self: &Arc<Self>, p: &Pending, c: &gdm_media::Choice, sub: Option<usize>) -> Result<String, String> {
        let id = self.media_add(p, c, sub)?;
        let parts = parts_of(&self.engine, &id).ok_or("no-parts")?;
        self.media_run(&id, &parts, None, Arc::default()).await.map(|o| o.name).map_err(|e| e.to_string())
    }

    /// one run of a video row (App::start runs this instead of the engine). Dropping it is a pause; a failure
    /// keeps the parts too, so Resume continues from them.
    pub async fn media_run(
        self: &Arc<Self>,
        id: &str,
        parts: &Path,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: Arc<gdm_core::seg::Live>,
    ) -> Result<gdm_core::Outcome, gdm_core::Fail> {
        let set = |state: &str, err: Option<&str>| {
            let _ = lock(&self.engine.store).set_state(id, state, err);
        };
        set("downloading", None);
        self.bump();
        let r = Box::pin(self.media_steps(id, parts, limit, &live)).await;
        match r {
            Ok(o) => Ok(o),
            // N-05: the antivirus took the file, as the engine says it
            Err(e) if e == "blocked" => {
                set("blocked", Some("Blocked: antivirus"));
                Err(gdm_core::Fail::Blocked(e))
            }
            Err(e) => {
                set("failed", Some(&e));
                Err(gdm_core::Fail::Io(e))
            }
        }
    }

    pub(crate) fn save_done(&self, id: &str, size: Option<u64>, done: u64) {
        let st = lock(&self.engine.store);
        let _ = st.conn.execute("UPDATE jobs SET size = ?2, done = ?3 WHERE id = ?1", (id, size.map(|s| s as i64), done as i64));
    }

    async fn media_steps(
        self: &Arc<Self>,
        id: &str,
        parts: &Path,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: &gdm_core::seg::Live,
    ) -> Result<gdm_core::Outcome, String> {
        let job = self.engine.job(id).map_err(|e| e.code())?;
        // W-02: a row from a page nobody confirmed reaches no private address, also after a refresh; the user's
        // "allow the local network" (job_allow_private) sets the column like for any download
        let lan_ok = lan_ok_for(&job.url, job.allow_private.as_deref());
        let private = self.is_private(id);
        let (page, from) = (job.url, job.referrer);
        let mp = parts.join("job.json");
        let mut m: Manifest = std::fs::read(&mp).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or("media-manifest")?;
        check_manifest(&m)?;
        let net = Net::new(&page, lan_ok)?;
        let now = gdm_core::store::now();
        let mut refreshed = false;
        // a recording looks its addresses up again by itself, and never starts over
        if !crate::live::is_live(&m) && m.parts.iter().any(|p| p.src.url().is_some_and(|u| gdm_media::url_expired(u, now))) {
            Box::pin(self.media_refresh(&page, from.as_deref(), lan_ok, private, &net, &mut m, parts)).await?;
            refreshed = true;
        }
        let mut files = loop {
            if crate::live::is_live(&m) {
                let page = crate::live::Page { url: &page, from: from.as_deref(), lan_ok, private };
                break Box::pin(self.media_live(id, &page, &net, parts, &mut m, limit.clone(), live)).await?;
            }
            match Box::pin(self.media_fetch(id, &net, parts, &mut m, limit.clone(), live)).await {
                Err(e) if e == "live" && crate::live::is_live(&m) => {}
                Err(e) if e.starts_with("expired") && refreshed => return Err("media-expired".into()),
                Err(e) if e.starts_with("expired") => {
                    Box::pin(self.media_refresh(&page, from.as_deref(), lan_ok, private, &net, &mut m, parts)).await?;
                    refreshed = true;
                }
                r => break r?,
            }
        };
        // one whole file that is what its name will say is kept as it came; another type (an MP4 called WebM, WebM
        // sound picked as .opus, bare AAC as .m4a) goes through ffmpeg. Bytes GDM does not know: kept, and
        // `check_streams` judges them
        let is = demuxer(&files[0]).map_err(|e| e.to_string())?;
        let as_is = !files[0].extension().is_some_and(|e| e == "ts") && is.is_none_or(|d| d == type_demuxer(&m.container));
        let out = if files.len() == 1 && m.sub.is_none() && as_is {
            files.remove(0)
        } else {
            let out = parts.join(format!("out.{}", m.container));
            self.mux(&files, m.sub.as_ref(), &m.container, &out, parts, crate::live::is_live(&m)).await?;
            out
        };
        self.check_streams(&out, parts, m.video, m.audio, m.sub.is_some()).await?;
        let o = self.publish(id, &out, &page)?;
        let _ = std::fs::remove_dir_all(parts);
        Ok(o)
    }

    /// an address expired (403/410 or a past `expire=`): yt-dlp reads the row's page again and the same format
    /// ids get their new addresses; a part whose size or segment count changed starts over. Format gone =>
    /// "media-expired" (the user opens the page again).
    #[allow(clippy::too_many_arguments)]
    async fn media_refresh(
        &self,
        page: &str,
        from: Option<&str>,
        lan_ok: bool,
        private: bool,
        net: &Net,
        m: &mut Manifest,
        dir: &Path,
    ) -> Result<(), String> {
        let info = Box::pin(self.probe_info(page, lan_ok, from, private)).await?;
        if let Some(s) = m.sub.as_mut().filter(|s| !dir.join(s.file()).exists()) {
            let f = info.subs.iter().find(|f| f.lang == s.lang && f.auto == s.auto).ok_or("media-expired")?;
            s.ext = f.ext.clone();
            s.url = f.url.clone();
        }
        for p in &mut m.parts {
            let f = info.formats.iter().find(|f| f.id == p.format).ok_or("media-expired")?;
            p.headers = send_headers(&f.http_headers);
            let net = &net.with(&p.headers);
            let fresh = match Src::of(f) {
                Src::Http { url } => Src::Ranges { total: Self::range_total(net, &url).await?, url },
                Src::Hls { url } => Src::Segs { segs: Self::hls_segments(net, &url).await? },
                s => s,
            };
            let same = match (&p.src, &fresh) {
                (Src::Ranges { total: a, .. }, Src::Ranges { total: b, .. }) => a == b,
                (Src::Segs { segs: a }, Src::Segs { segs: b }) => a.len() == b.len(),
                _ => false,
            };
            if !same {
                reset_part(dir, &p.file);
            }
            p.src = fresh;
        }
        save_json(&dir.join("job.json"), m)
    }

    /// resolve addresses not resolved yet, then fetch every part; returns the part files
    async fn media_fetch(
        &self,
        id: &str,
        net: &Net,
        dir: &Path,
        m: &mut Manifest,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: &gdm_core::seg::Live,
    ) -> Result<Vec<PathBuf>, String> {
        use std::sync::atomic::Ordering::Relaxed;
        // the subtitle first: small, and its failure then costs no video download
        if let Some(s) = &m.sub {
            Self::fetch_sub(net, dir, s).await?;
        }
        for i in 0..m.parts.len() {
            let net = &net.with(&m.parts[i].headers);
            m.parts[i].src = match &m.parts[i].src {
                Src::Http { url } => Src::Ranges { url: url.clone(), total: Self::range_total(net, url).await? },
                Src::Hls { url } => match Self::hls_segments(net, url).await {
                    Err(e) if e == "live" => Src::Live { url: url.clone() },
                    r => Src::Segs { segs: r? },
                },
                _ => continue,
            };
            save_json(&dir.join("job.json"), m)?;
        }
        if crate::live::is_live(m) {
            return Err("live".into());
        }
        let size = |p: &Part| match p.src {
            Src::Ranges { total, .. } if total > 0 => Some(total),
            _ => p.est,
        };
        let total = m.parts.iter().map(size).sum::<Option<u64>>();
        live.total.store(total.unwrap_or(0), Relaxed);
        live.ranged.store(true, Relaxed); // job.json keeps finished ranges and segments: a pause resumes
        let conns = lock(&self.settings).max_conns;
        let mut base = 0;
        let saved = std::sync::Mutex::new(std::time::Instant::now());
        let mut files = vec![];
        for p in &m.parts {
            let progress = |n: u64| {
                live.written.store(base + n, Relaxed);
                let mut s = lock(&saved);
                if s.elapsed() >= Duration::from_secs(2) {
                    *s = std::time::Instant::now();
                    self.save_done(id, total, base + n);
                }
            };
            base += Self::fetch_part(net, dir, p, limit.clone(), live, conns, &progress).await?;
            files.push(dir.join(&p.file));
        }
        self.save_done(id, Some(base), base);
        live.conns.store(0, Relaxed);
        Ok(files)
    }

    /// one part from where its record says; returns its length. Ranges run in parallel (the row's connection
    /// count, else the setting, at most 16), and so do segments, written in order into one file. Network errors: 3
    /// tries per unit.
    async fn fetch_part(
        net: &Net,
        dir: &Path,
        p: &Part,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        live: &gdm_core::seg::Live,
        conns: usize,
        progress: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<u64, String> {
        use std::sync::atomic::Ordering::Relaxed;
        let net = &net.with(&p.headers);
        let want = || {
            match live.want_conns.load(Relaxed) {
                0 => conns,
                n => n,
            }
            .clamp(1, MAX_CONNS)
        };
        match &p.src {
            Src::Ranges { url, total } if *total > 0 => Self::fetch_ranges(net, dir, &p.file, url, *total, limit, &want, live, progress).await,
            Src::Ranges { url, .. } => {
                live.conns.store(1, Relaxed);
                Self::fetch_whole(net, dir, &p.file, url, limit.as_deref(), progress).await
            }
            Src::Segs { segs } => Self::fetch_segs(net, dir, &p.file, segs, limit, &want, live, progress).await,
            _ => Err("unresolved".into()),
        }
    }

    /// ranges into a file preallocated to its full size, each at its own offset; `<file>.units` lists the
    /// finished ones (rewritten atomically after each, once its bytes are flushed). A file not at its full size
    /// was never ours to trust: every range again.
    #[allow(clippy::too_many_arguments)]
    async fn fetch_ranges(
        net: &Net,
        dir: &Path,
        file: &str,
        url: &str,
        total: u64,
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        want: &(dyn Fn() -> usize + Send + Sync),
        live: &gdm_core::seg::Live,
        progress: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<u64, String> {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        let path = dir.join(file);
        let rec = dir.join(format!("{file}.units"));
        let units = total.div_ceil(CHUNK) as usize;
        let span = |i: usize| (i as u64 * CHUNK, (total - i as u64 * CHUNK).min(CHUNK));
        let on_disk = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut done = std::fs::read_to_string(&rec).map(|s| gdm_media::parse_units(&s, units)).unwrap_or_default();
        if on_disk != total {
            // M-03/E-03: 20 GB at most, and never into the 1 GB free-space reserve
            let room = gdm_core::fsx::free_space(dir).saturating_sub(gdm_core::seg::RESERVE) + on_disk;
            if total > room.min(20 << 30) {
                return Err("too-large".into());
            }
            done.clear();
            let _ = std::fs::remove_file(&rec);
            let f = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&path).map_err(|e| e.to_string())?;
            f.set_len(total).map_err(|e| e.to_string())?;
        }
        let bytes = Arc::new(AtomicU64::new(done.iter().map(|&i| span(i).1).sum()));
        let mut todo: std::collections::VecDeque<usize> = (0..units).filter(|i| !done.contains(i)).collect();
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            while tasks.len() < want() {
                let Some(i) = todo.pop_front() else { break };
                let (net, url, path, bytes, limit) = (net.clone(), url.to_string(), path.clone(), bytes.clone(), limit.clone());
                let (start, len) = span(i);
                tasks.spawn(async move { Self::range_unit(&net, &url, &path, start, len, total, limit.as_deref(), &bytes).await.map(|()| i) });
            }
            live.conns.store(tasks.len(), Relaxed);
            progress(bytes.load(Relaxed));
            match tokio::time::timeout(Duration::from_millis(300), tasks.join_next()).await {
                Err(_) => {}
                Ok(None) => break,
                Ok(Some(Ok(Ok(i)))) => {
                    done.insert(i);
                    let list: Vec<String> = done.iter().map(|i| i.to_string()).collect();
                    write_atomic(&rec, list.join(" ").as_bytes())?;
                }
                Ok(Some(Ok(Err(e)))) => return Err(e),
                Ok(Some(Err(e))) => return Err(e.to_string()),
            }
        }
        progress(total);
        Ok(total)
    }

    /// one range written at its own offset and flushed; a failed try takes its bytes back off the count
    #[allow(clippy::too_many_arguments)]
    async fn range_unit(
        net: &Net,
        url: &str,
        path: &Path,
        start: u64,
        len: u64,
        total: u64,
        limit: Option<&gdm_core::limiter::JobLimit>,
        bytes: &std::sync::atomic::AtomicU64,
    ) -> Result<(), String> {
        use std::sync::atomic::Ordering::Relaxed;
        use tokio::io::{AsyncSeekExt, AsyncWriteExt};
        let mut tries = 0;
        loop {
            let mut got = 0u64;
            let r = async {
                let mut f = tokio::fs::OpenOptions::new().write(true).open(path).await.map_err(|e| e.to_string())?;
                f.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| e.to_string())?;
                let end = start + len - 1;
                let mut r = net.get(url)?.header("Range", format!("bytes={start}-{end}")).send().await.map_err(|e| format!("net: {e}"))?;
                let st = r.status();
                if let Some(e) = status_err(st) {
                    return Err(e);
                }
                let cr = r.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or("");
                if st.as_u16() != 206 || cr != format!("bytes {start}-{end}/{total}") {
                    return Err(format!("bad-range http {st}"));
                }
                while let Some(ch) = r.chunk().await.map_err(|e| format!("net: {e}"))? {
                    if got + ch.len() as u64 > len {
                        return Err("bad-range: too long".to_string());
                    }
                    if let Some(l) = limit {
                        l.take(ch.len() as u64).await;
                    }
                    f.write_all(&ch).await.map_err(|e| e.to_string())?;
                    got += ch.len() as u64;
                    bytes.fetch_add(ch.len() as u64, Relaxed);
                }
                if got != len {
                    return Err("net: short range".to_string());
                }
                f.flush().await.map_err(|e| e.to_string())?; // a write that failed late (disk full) is reported here only
                f.sync_data().await.map_err(|e| e.to_string())
            }
            .await;
            match r {
                Ok(()) => return Ok(()),
                Err(e) => {
                    bytes.fetch_sub(got, Relaxed);
                    if !(e.starts_with("net:") && tries < 2) {
                        return Err(e);
                    }
                    tries += 1;
                    tokio::time::sleep(Duration::from_secs(2 * tries)).await;
                }
            }
        }
    }

    /// where a file written in order goes on: (units done, their bytes, how large it may get). M-03/E-03: 20 GB at
    /// most, and never into the 1 GB free-space reserve
    fn resume_seq(dir: &Path, file: &str) -> (usize, u64, u64) {
        let saved = std::fs::read_to_string(dir.join(format!("{file}.at"))).ok().and_then(|s| gdm_media::parse_at(&s));
        let on_disk = std::fs::metadata(dir.join(file)).map(|m| m.len()).unwrap_or(0);
        let (n, len) = gdm_media::resume_at(saved, on_disk);
        (n, len, (20u64 << 30).min(len + gdm_core::fsx::free_space(dir).saturating_sub(gdm_core::seg::RESERVE)))
    }

    /// `run` until it works: twice more after a network error, a little later each time
    async fn thrice<T, F: std::future::Future<Output = Result<T, String>>>(run: impl Fn() -> F) -> Result<T, String> {
        for wait in [2, 4] {
            match run().await {
                Err(e) if e.starts_with("net:") => tokio::time::sleep(Duration::from_secs(wait)).await,
                r => return r,
            }
        }
        run().await
    }

    /// a file from a server without ranges: one whole GET, again from its start after an error
    async fn fetch_whole(
        net: &Net,
        dir: &Path,
        file: &str,
        url: &str,
        limit: Option<&gdm_core::limiter::JobLimit>,
        progress: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<u64, String> {
        use tokio::io::AsyncWriteExt;
        let (n, len, cap) = Self::resume_seq(dir, file);
        if n > 0 {
            return Ok(len);
        }
        let io = |e: std::io::Error| e.to_string();
        let len = Self::thrice(|| async {
            let mut f = tokio::fs::File::create(dir.join(file)).await.map_err(io)?;
            let mut r = net.get(url)?.send().await.map_err(|e| format!("net: {e}"))?;
            if let Some(e) = status_err(r.status()) {
                return Err(e);
            }
            if !r.status().is_success() {
                return Err(format!("segment http {}", r.status()));
            }
            let size = whole_size(&r)?;
            let (mut got, mut head) = (0u64, Vec::new());
            while let Some(ch) = r.chunk().await.map_err(|e| format!("net: {e}"))? {
                got += ch.len() as u64;
                if got > cap {
                    return Err("too-large".into());
                }
                if let Some(l) = limit {
                    l.take(ch.len() as u64).await;
                }
                head.extend_from_slice(&ch[..ch.len().min(gdm_core::name::WORDS - head.len())]);
                f.write_all(&ch).await.map_err(io)?;
                progress(got);
            }
            if size.is_some_and(|n| n != got) {
                return Err("segment-short".into());
            }
            if head.is_empty() || gdm_core::name::words(&head) {
                return Err(WORDS_NOT_VIDEO.into());
            }
            f.flush().await.map_err(io)?; // a write that failed late is reported here only
            f.sync_data().await.map_err(io)?;
            Ok(got)
        })
        .await?;
        write_atomic(&dir.join(format!("{file}.at")), format!("1 {len}").as_bytes())?;
        Ok(len)
    }

    /// segments fetched `want()` at once and written in order, those that came early waiting in memory; `<file>.at` =
    /// "<segments> <bytes>" once they are flushed. A server that cannot take several at once gets one at a time.
    #[allow(clippy::too_many_arguments)]
    async fn fetch_segs(
        net: &Net,
        dir: &Path,
        file: &str,
        segs: &[Seg],
        limit: Option<Arc<gdm_core::limiter::JobLimit>>,
        want: &(dyn Fn() -> usize + Send + Sync),
        live: &gdm_core::seg::Live,
        progress: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<u64, String> {
        use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
        use tokio::io::{AsyncSeekExt, AsyncWriteExt};
        let io = |e: std::io::Error| e.to_string();
        let (mut n, mut len, cap) = Self::resume_seq(dir, file);
        let mut f = tokio::fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join(file)).await.map_err(io)?;
        f.set_len(len).await.map_err(io)?;
        f.seek(std::io::SeekFrom::Start(len)).await.map_err(io)?;
        let mut keys: std::collections::HashMap<&str, Arc<Vec<u8>>> = Default::default();
        let mut todo: std::collections::BTreeSet<usize> = (n..segs.len()).collect();
        let mut early = std::collections::BTreeMap::<usize, (Vec<u8>, u64)>::new();
        let mut tasks = tokio::task::JoinSet::new();
        // the bytes in memory, and the segment whose turn it is
        let (held, turn) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicUsize::new(n)));
        let mut alone = false;
        while n < segs.len() {
            while tasks.len() < if alone { 1 } else { want() } && (held.load(Relaxed) < AHEAD || todo.first() == Some(&n)) {
                let Some(i) = todo.pop_first() else { break };
                let key = match &segs[i].key {
                    None => None,
                    Some((k, iv)) => {
                        if !keys.contains_key(k.as_str()) {
                            keys.insert(k, Arc::new(Self::thrice(|| Self::fetch_key(net, k)).await?));
                        }
                        Some((keys[k.as_str()].clone(), *iv))
                    }
                };
                let crowd = !alone && (want() > 1 || !tasks.is_empty());
                let (net, seg, limit, held, turn) = (net.clone(), segs[i].clone(), limit.clone(), held.clone(), turn.clone());
                tasks.spawn(async move {
                    let r = Self::thrice(|| Self::segment(&net, &seg, key.as_ref(), limit.as_deref(), &held, || turn.load(Relaxed) == i)).await;
                    (i, crowd, r)
                });
            }
            live.conns.store(tasks.len(), Relaxed);
            progress(len + held.load(Relaxed));
            match tokio::time::timeout(Duration::from_millis(300), tasks.join_next()).await {
                Err(_) | Ok(None) => {}
                Ok(Some(Ok((i, _, Ok(b))))) => {
                    early.insert(i, b);
                }
                // too many at once for this server (503, some say 403)? The others stop too (one of them could be
                // waiting for the very segment that has no place to run), what came stays, and the rest is asked for
                // one by one: the answer to a request that is alone counts
                Ok(Some(Ok((_, true, Err(e))))) if e.starts_with("net:") || e.starts_with("expired") => {
                    alone = true;
                    tasks.shutdown().await;
                    tokio::time::sleep(Duration::from_secs(2)).await; // until the server sees they are gone
                    todo = (n..segs.len()).filter(|i| !early.contains_key(i)).collect();
                    held.store(early.values().map(|(_, raw)| raw).sum(), Relaxed);
                }
                Ok(Some(Ok((_, _, Err(e))))) => return Err(e),
                Ok(Some(Err(e))) => return Err(e.to_string()),
            }
            let from = n;
            while let Some((b, raw)) = early.remove(&n) {
                if len + b.len() as u64 > cap {
                    return Err("too-large".into());
                }
                f.write_all(&b).await.map_err(io)?;
                len += b.len() as u64;
                held.fetch_sub(raw, Relaxed);
                n += 1;
                turn.store(n, Relaxed);
            }
            if n > from {
                f.flush().await.map_err(io)?; // a write that failed late is reported here only
                f.sync_data().await.map_err(io)?;
                write_atomic(&dir.join(format!("{file}.at")), format!("{n} {len}").as_bytes())?;
            }
        }
        progress(len);
        Ok(len)
    }

    /// one segment's bytes, decrypted when it has an AES-128 key (the key is never written or logged), and how many
    /// it counted into `held` (a failed try takes its own back off)
    pub(crate) async fn segment(
        net: &Net,
        seg: &Seg,
        key: Option<&(Arc<Vec<u8>>, [u8; 16])>,
        limit: Option<&gdm_core::limiter::JobLimit>,
        held: &std::sync::atomic::AtomicU64,
        my_turn: impl Fn() -> bool,
    ) -> Result<(Vec<u8>, u64), String> {
        use std::sync::atomic::Ordering::Relaxed;
        // a byte-range segment (one file cut into segments): exactly its bytes, from a server that sent that range
        let max = seg.range.map_or(MAX_SEGMENT, |(_, len)| len.min(MAX_SEGMENT));
        let mut b = Vec::new();
        let r = async {
            let mut rq = net.get(&seg.url)?;
            if let Some((o, len)) = seg.range {
                rq = rq.header("Range", format!("bytes={o}-{}", o + len - 1)).header("Accept-Encoding", "identity");
            }
            let mut r = rq.send().await.map_err(|e| format!("net: {e}"))?;
            let st = r.status();
            if let Some(e) = status_err(st) {
                return Err(e);
            }
            if !st.is_success() {
                return Err(format!("segment http {st}"));
            }
            // a 200 is the whole file, a range elsewhere is other bytes: neither is this segment
            let size = match seg.range {
                None => whole_size(&r)?,
                Some((o, len)) if st.as_u16() == 206 && gdm_core::http::content_range(r.headers()).is_some_and(|c| c.0 == o) => Some(len),
                Some(_) => return Err("segment-range".into()),
            };
            while let Some(ch) = r.chunk().await.map_err(|e| format!("net: {e}"))? {
                if (b.len() + ch.len()) as u64 > max {
                    return Err("too-large".into());
                }
                if let Some(l) = limit {
                    l.take(ch.len() as u64).await;
                }
                b.extend_from_slice(&ch);
                held.fetch_add(ch.len() as u64, Relaxed);
                while held.load(Relaxed) > AHEAD && !my_turn() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            if size.is_some_and(|n| b.len() as u64 != n) {
                return Err("segment-short".into()); // the connection ended before the range did
            }
            // an error text sent as "200 OK", or nothing, would be a hole in the middle of a "complete" video. Its type says
            // nothing: some sites call their real segments text/html. (A range was checked above.)
            if key.is_none() && seg.range.is_none() && (b.is_empty() || gdm_core::name::words(&b[..b.len().min(gdm_core::name::WORDS)])) {
                return Err(WORDS_NOT_VIDEO.into());
            }
            Ok(())
        }
        .await;
        let raw = b.len() as u64;
        let clear = r.and_then(|()| match key {
            Some((k, iv)) => gdm_media::decrypt_segment(k, iv, &b),
            None => Ok(b),
        });
        if clear.is_err() {
            held.fetch_sub(raw, Relaxed);
        }
        clear.map(|b| (b, raw))
    }

    /// the stream's size from a one-byte range; 0 = no ranges (fetched whole)
    /// the whole subtitle file (one GET, at most `MAX_SUB`): UTF-8 text with at least one cue ("-->"), else
    /// "subtitle-bad" (an error page, a binary); written once complete, so a later run skips it
    async fn fetch_sub(net: &Net, dir: &Path, s: &SubPart) -> Result<(), String> {
        let path = dir.join(s.file());
        if path.exists() {
            return Ok(());
        }
        let mut r = net.get(&s.url)?.send().await.map_err(|e| format!("net: {e}"))?;
        if let Some(e) = status_err(r.status()) {
            return Err(e);
        }
        if !r.status().is_success() {
            return Err("subtitle-http".into());
        }
        let mut b = vec![];
        while let Some(ch) = r.chunk().await.map_err(|e| format!("net: {e}"))? {
            b.extend_from_slice(&ch);
            if b.len() > MAX_SUB {
                return Err("subtitle-too-large".into());
            }
        }
        if !std::str::from_utf8(&b).is_ok_and(|t| t.contains("-->")) {
            return Err("subtitle-bad".into());
        }
        write_atomic(&path, &b)
    }

    async fn range_total(net: &Net, url: &str) -> Result<u64, String> {
        let r = net.get(url)?.header("Range", "bytes=0-0").send().await.map_err(|e| format!("net: {e}"))?;
        if let Some(e) = status_err(r.status()) {
            return Err(e);
        }
        if !r.status().is_success() {
            return Err(format!("http {}", r.status()));
        }
        let total = r.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('/').next()?.parse().ok());
        Ok(if r.status().as_u16() == 206 { total.unwrap_or(0) } else { 0 })
    }

    /// an AES-128 key: exactly 16 bytes, through the same client and policy as the playlist
    pub(crate) async fn fetch_key(net: &Net, uri: &str) -> Result<Vec<u8>, String> {
        let mut r = net.get(uri)?.send().await.map_err(|e| format!("net: {e}"))?;
        if let Some(e) = status_err(r.status()) {
            return Err(e);
        }
        if !r.status().is_success() {
            return Err(format!("key http {}", r.status()));
        }
        let mut k = Vec::with_capacity(16);
        while let Some(ch) = r.chunk().await.map_err(|e| format!("net: {e}"))? {
            if k.len() + ch.len() > 16 {
                return Err("bad-key".into());
            }
            k.extend_from_slice(&ch);
        }
        if k.len() != 16 {
            return Err("bad-key".into());
        }
        Ok(k)
    }

    /// HLS read by GDM itself (M-03 limits in the parser; DRM refused there): the best variant's init + segments
    async fn hls_segments(net: &Net, url: &str) -> Result<Vec<Seg>, String> {
        let l = Self::live_playlist(net, url, None).await?;
        if !l.ended {
            return Err("live".into());
        }
        Ok(l.init.into_iter().chain(l.segs.into_iter().map(|s| s.2)).collect())
    }

    /// the media playlist behind `url` as it is now. `band`: the bandwidth picked from a master before (another one is
    /// another picture: "no-variant"); None = the best
    pub(crate) async fn live_playlist(net: &Net, url: &str, band: Option<u64>) -> Result<HlsList, String> {
        let get_text = |u: url::Url| async move {
            let mut r = net.get(u.as_str())?.send().await.map_err(|e| format!("net: {e}"))?;
            if let Some(e) = status_err(r.status()) {
                return Err(e);
            }
            if !r.status().is_success() {
                return Err(format!("playlist http {}", r.status()));
            }
            let mut b = Vec::new();
            while let Some(ch) = r.chunk().await.map_err(|e| format!("net: {e}"))? {
                if b.len() + ch.len() > gdm_media::MAX_TEXT {
                    return Err("too-large".to_string());
                }
                b.extend_from_slice(&ch);
            }
            Ok::<_, String>(String::from_utf8_lossy(&b).into_owned())
        };
        let seg = |u: url::Url, k: Option<gdm_media::SegKey>, range| Seg { url: u.to_string(), key: k.map(|k| (k.uri.to_string(), k.iv)), range };
        let mut u = url::Url::parse(url).map_err(|_| "bad-url")?;
        let mut picked = band;
        for _depth in 0..gdm_media::MAX_DEPTH {
            match gdm_media::parse_m3u8(&get_text(u.clone()).await?, &u)? {
                gdm_media::Playlist::Master { variants } => {
                    let same = |v: &&gdm_media::Variant| band.is_none_or(|b| v.bandwidth.unwrap_or(0) == b);
                    let v = variants.iter().filter(same).max_by_key(|v| v.bandwidth.unwrap_or(0)).ok_or("no-variant")?;
                    (u, picked) = (v.uri.clone(), Some(v.bandwidth.unwrap_or(0)));
                }
                gdm_media::Playlist::Media { segments, init, endlist, keys, init_key, ranges, init_range, seq0, discs, target_duration, .. } => {
                    let segs = segments.into_iter().zip(keys).zip(ranges).zip(discs).zip(seq0..);
                    return Ok(HlsList {
                        segs: segs.map(|((((u, k), r), d), n)| (n, d, seg(u, k, r))).collect(),
                        init: init.map(|i| seg(i, init_key, init_range)),
                        ended: endlist,
                        target: Duration::from_secs_f64(target_duration.filter(|t| (0.0..=60.0).contains(t)).unwrap_or(6.0)),
                        band: picked,
                    });
                }
            }
        }
        Err("playlist-depth".into())
    }

    async fn mux(&self, inputs: &[PathBuf], sub: Option<&SubPart>, container: &str, out: &Path, cwd: &Path, live: bool) -> Result<(), String> {
        let mut pinned = vec![];
        for i in inputs {
            // an HLS part that starts with none of the known marks: the TS reader finds its own sync
            let ts = i.extension().is_some_and(|e| e == "ts");
            let demux = demuxer(i).map_err(|e| e.to_string())?.or(ts.then_some("mpegts")).ok_or("unsupported-input")?;
            pinned.push((i.display().to_string(), demux));
        }
        let sub = sub.map(|s| (cwd.join(s.file()).display().to_string(), s));
        let mut args = mux_args(&pinned, sub.as_ref().map(|(p, s)| (p.as_str(), *s)), container, &out.display().to_string())?;
        // a recording's picture and sound each began at the segment that was newest then: ffmpeg starts every input at
        // zero, so the sound is moved by what lies between them (live streams of one kind share a clock)
        if let (true, [v, a]) = (live, pinned.as_slice()) {
            if v.1 == a.1 {
                let at = crate::live::offset(&self.start_time(v, cwd).await?, &self.start_time(a, cwd).await?);
                let second = args.iter().rposition(|x| x == "-i").and_then(|i| args[..i].iter().rposition(|x| *x == v.0));
                if let (Some(d), Some(i)) = (at, second) {
                    args.splice(i + 1..i + 1, ["-itsoffset".to_string(), format!("{d:.3}")]);
                }
            }
        }
        run_component(&self.data, &crate::components::exe("ffmpeg"), &args, cwd, 1 << 20, Duration::from_secs(3600)).await.map(|_| ())
    }

    async fn start_time(&self, (path, demux): &(String, &str), cwd: &Path) -> Result<String, String> {
        let args = ["-v", "error", "-protocol_whitelist", "file,pipe", "-f", demux, "-show_entries", "format=start_time", "-of", "csv=p=0", path];
        let out =
            run_component(&self.data, &crate::components::exe("ffprobe"), &args.map(String::from), cwd, 1 << 16, Duration::from_secs(60)).await?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// M-06: the result really has the streams it should (no silent video without sound)
    async fn check_streams(&self, f: &Path, cwd: &Path, video: bool, audio: bool, sub: bool) -> Result<(), String> {
        if !crate::components::has(&self.data, &crate::components::exe("ffprobe")) {
            return Err("need-component".into());
        }
        // the file may be the one part as the site sent it: no playlist or concat demuxer may read it (council 2026-12-23)
        let only = "mov,mp4,m4a,matroska,webm,mpegts,aac,mp3,ogg,flac,wav,avi,flv";
        let args: Vec<String> =
            ["-v", "error", "-protocol_whitelist", "file,pipe", "-format_whitelist", only, "-show_entries", "stream=codec_type", "-of", "csv=p=0"]
                .map(String::from)
                .into_iter()
                .chain([f.display().to_string()])
                .collect();
        let out = String::from_utf8_lossy(
            &run_component(&self.data, &crate::components::exe("ffprobe"), &args, cwd, 1 << 16, Duration::from_secs(60)).await?,
        )
        .to_string();
        // csv lines look like "video" or "video," (side data columns)
        let has = |k: &str| out.lines().any(|l| l.split(',').next().is_some_and(|c| c.trim() == k));
        if (video && !has("video")) || (audio && !has("audio")) || (sub && !has("subtitle")) {
            return Err(format!("missing-stream (found: {})", out.split_whitespace().collect::<Vec<_>>().join(",")));
        }
        Ok(())
    }

    /// final name (M-02 allowlist + sanitizer), a free name in the category folder, MOTW + antivirus (N-05),
    /// then the row is finished (protection checked as the engine's record_finished does)
    pub(crate) fn publish(&self, id: &str, out: &Path, page: &str) -> Result<gdm_core::Outcome, String> {
        use gdm_core::{finalize::Protection, fsx};
        let job = self.engine.job(id).map_err(|e| e.code())?;
        let (cat, base) = (job.dir.as_path(), job.name.as_str());
        let mut name = base.to_string();
        let mut n = 0;
        // fail closed (like finalize): the work folder is GDM's own data folder on a normal volume, so a folder
        // that cannot be held or a mark that cannot be written stops the publish instead of skipping MOTW / AV
        let (Some(parent), Some(leaf)) = (out.parent(), out.file_name().and_then(|l| l.to_str())) else { return Err("bad work path".into()) };
        let d = gdm_core::fsx::Dir::open(parent).map_err(|e| format!("work folder: {e}"))?;
        let saved = gdm_core::fsx::attachment_save(&d, leaf, base, page, None);
        if !out.exists() {
            return Err("blocked".into()); // the antivirus removed it
        }
        saved?;
        // the file the user wants replaced goes only while it is still that one; a file that is under the name
        // otherwise, or comes there at the last moment, is never written over
        let home = fsx::Dir::open(cat).map_err(|e| format!("folder: {e}"))?;
        let old = job.replaces.as_ref().and_then(|want| gdm_core::finalize::aside(&home, base, want));
        while let Err(e) = fsx::move_file(out, &cat.join(&name)) {
            if !home.exists(&name) || n >= 10_000 {
                if let Some(o) = &old {
                    gdm_core::finalize::back(&home, base, o);
                }
                return Err(e.to_string());
            }
            n += 1;
            name = gdm_core::name::with_counter(base, n);
        }
        if let Some(o) = old {
            gdm_core::finalize::gone(&home, base, o);
        }
        let path = cat.join(&name);
        let f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let sha = gdm_core::finalize::sha_handle(&f).map_err(|e| e.to_string())?;
        let size = f.metadata().map_err(|e| e.to_string())?.len();
        let zone = fsx::Dir::open(cat).ok().and_then(|d| fsx::zone_identifier(&d, &name));
        #[cfg(windows)]
        let protection = if gdm_core::finalize::zone_internet(zone.as_deref()) { Ok(()) } else { Err("no Zone.Identifier".to_string()) };
        #[cfg(unix)]
        let protection = fsx::os_protected(&f, zone.as_deref());
        let (state, prot, protection) = match protection {
            Ok(()) => ("complete", "protected", Protection::Protected),
            Err(why) => ("unprotected", "unprotected", Protection::Unprotected(why)),
        };
        {
            let mut st = lock(&self.engine.store);
            st.finish(id, state, &name, &sha, prot)?;
            let _ = st.conn.execute("UPDATE jobs SET size = ?2, done = ?2 WHERE id = ?1", (id, size as i64));
        }
        let transfer = gdm_core::seg::Done {
            total: size,
            final_url: page.into(),
            validator: None,
            ranged: false,
            peak_conns: 1,
            transfer: Duration::ZERO,
            flushes: 0,
            flush_time: Duration::ZERO,
            disposition: None,
            content_type: String::new(),
        };
        Ok(gdm_core::Outcome { name, path, sha256: sha, protection, unverified: false, transfer })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gdm-mres-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// a part cut off mid-segment (pause, crash, update) resumes at the first segment not fully written:
    /// the half segment is dropped, the whole ones are not fetched again
    #[tokio::test(flavor = "multi_thread")]
    async fn segments_resume_from_the_record() {
        let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
        let segs: Vec<Vec<u8>> = (0..4u8).map(|i| vec![0x80 + i; 1000 + i as usize * 77]).map(|s| [b"G\x40\0".to_vec(), s].concat()).collect();
        for (i, s) in segs.iter().enumerate() {
            fx.add_blob(&format!("s{i}.ts"), s.clone());
        }
        let d = tmp("segs");
        let part = Part {
            file: "video.ts".into(),
            format: "x".into(),
            est: None,
            headers: vec![],
            src: Src::Segs { segs: (0..4).map(|i| Seg { url: fx.url(&format!("/static/s{i}.ts")), key: None, range: None }).collect() },
        };
        let whole: Vec<u8> = segs.concat();
        let two = segs[0].len() + segs[1].len();
        std::fs::write(d.join("video.ts"), &whole[..two + 300]).unwrap();
        std::fs::write(d.join("video.ts.at"), format!("2 {two}")).unwrap();
        let net = Net::new(&fx.url("/"), true).unwrap();
        fx.clear_log();
        let len = App::fetch_part(&net, &d, &part, None, &Default::default(), 8, &|_| {}).await.unwrap();
        assert_eq!(len, whole.len() as u64);
        assert_eq!(std::fs::read(d.join("video.ts")).unwrap(), whole);
        let mut got: Vec<String> = fx.log().into_iter().map(|r| r.target).collect();
        got.sort();
        assert_eq!(got, ["/static/s2.ts", "/static/s3.ts"]);
        assert_eq!(gdm_media::parse_at(&std::fs::read_to_string(d.join("video.ts.at")).unwrap()), Some((4, len)));

        // "200 OK" with an error's words instead of the third segment: they never go into the video, its address
        // counts as expired, and the segments already here stay
        for words in [String::new(), "Token expired\n".to_string(), format!("<html>{}</html>", "sign in ".repeat(5000))] {
            fx.add_blob("s2.ts", words.into_bytes());
            std::fs::write(d.join("video.ts.at"), format!("2 {two}")).unwrap();
            let e = App::fetch_part(&net, &d, &part, None, &Default::default(), 8, &|_| {}).await.unwrap_err();
            assert!(e.starts_with("expired"), "{e}");
            assert_eq!(gdm_media::parse_at(&std::fs::read_to_string(d.join("video.ts.at")).unwrap()), Some((2, two as u64)));
        }
        fx.add_blob("s2.ts", segs[2].clone());
        App::fetch_part(&net, &d, &part, None, &Default::default(), 8, &|_| {}).await.unwrap();
        assert_eq!(std::fs::read(d.join("video.ts")).unwrap(), whole);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// segments come several at once and land in order, the slowest first one included; a server that takes one
    /// connection at a time (503 or 403 to the others) still gives the whole video
    #[tokio::test(flavor = "multi_thread")]
    async fn segments_come_in_parallel_and_land_in_order() {
        let bytes = |seed: u64, n: usize| {
            let mut b = vec![0u8; n];
            gdm_fixture::fill(seed, 0, &mut b);
            b
        };
        let whole: Vec<u8> = (0..12).flat_map(|i| bytes(i, 100_000)).collect();
        for (route, peak) in
            [("/file?rate=100000", 8), ("/alone?code=503", 8), ("/alone?code=403", 8), ("/once?code=403", 8), ("/file?rate=400000", 1)]
        {
            let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
            // the first is the slowest: every other one waits for it
            let url = |i: u64| fx.url(&format!("{}&size=100000&seed={i}", if i == 0 { route.replace("100000", "50000") } else { route.into() }));
            let d = tmp(&format!("par{}{peak}", route.replace(['/', '?', '='], "")));
            let src = Src::Segs { segs: (0..12).map(|i| Seg { url: url(i), key: None, range: None }).collect() };
            let part = Part { file: "video.ts".into(), format: "x".into(), est: None, headers: vec![], src };
            let net = Net::new(&fx.url("/"), true).unwrap();
            let most = std::sync::atomic::AtomicU64::new(0);
            let at = std::time::Instant::now();
            let seen = |n: u64| assert!(n >= most.fetch_max(n, std::sync::atomic::Ordering::Relaxed) || route.contains("code"), "progress went back");
            let live = Default::default();
            let run = App::fetch_part(&net, &d, &part, None, &live, peak, &seen);
            let len = tokio::time::timeout(Duration::from_secs(60), run).await.unwrap_or_else(|_| panic!("{route}: stuck")).unwrap();
            assert!(std::fs::read(d.join("video.ts")).unwrap() == whole, "{route}: other bytes");
            assert_eq!((len, most.into_inner()), (1_200_000, 1_200_000), "{route}");
            if route.contains("rate") {
                assert_eq!(fx.peak_inflight(), peak, "{route}");
            }
            if route == "/file?rate=100000" {
                assert!(at.elapsed() < Duration::from_secs(6), "one at a time takes 13 s: {:?}", at.elapsed());
            }
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// "206" with a piece of the file, which nobody asked for, is not the segment, nor the file
    #[tokio::test(flavor = "multi_thread")]
    async fn a_piece_nobody_asked_for_is_refused() {
        let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
        let net = Net::new(&fx.url("/"), true).unwrap();
        // a piece of a known size, of one it does not tell, and (the control) all of it
        for (q, whole) in [("cap=1000", false), ("cap=1000&star=1", false), ("cap=1000&star=1&says=100000", false), ("cap=100000", true)] {
            let url = fx.url(&format!("/unasked?size=100000&seed=1&{q}"));
            for src in [Src::Segs { segs: vec![Seg { url: url.clone(), key: None, range: None }] }, Src::Ranges { url: url.clone(), total: 0 }] {
                let d = tmp("unasked");
                let part = Part { file: "video.ts".into(), format: "x".into(), est: None, headers: vec![], src };
                let r = App::fetch_part(&net, &d, &part, None, &Default::default(), 8, &|_| {}).await;
                let why = if q.contains("says") { "segment-short" } else { "segment-range" };
                assert_eq!(r, if whole { Ok(100_000) } else { Err(why.into()) }, "{q}");
                let _ = std::fs::remove_dir_all(&d);
            }
        }
    }

    /// AES-128 HLS end to end: the playlist's keys (an explicit IV, then the media-sequence IV) go with their
    /// segments, the key is fetched once, every segment is written decrypted
    #[tokio::test(flavor = "multi_thread")]
    async fn aes128_hls_is_decrypted() {
        use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
        let key = [0x5au8; 16];
        fx.add_blob("k.bin", key.to_vec());
        let plain: Vec<Vec<u8>> = (0..3u8).map(|i| vec![b'p' + i; 1500 + i as usize * 41]).collect();
        // seg 0: explicit IV 0x..01; segs 1, 2 (second key line without IV): IV = media sequence number (7 + n)
        let ivs: [u128; 3] = [1, 8, 9];
        for (i, p) in plain.iter().enumerate() {
            let enc = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &ivs[i].to_be_bytes().into()).encrypt_padded_vec_mut::<Pkcs7>(p);
            fx.add_blob(&format!("e{i}.ts"), enc);
        }
        let m3u8 = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\",IV=0x00000000000000000000000000000001\n#EXTINF:6,\ne0.ts\n#EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\"\n#EXTINF:6,\ne1.ts\n#EXTINF:6,\ne2.ts\n#EXT-X-ENDLIST\n";
        fx.add_blob("v.m3u8", m3u8.as_bytes().to_vec());
        let url = fx.url("/static/v.m3u8");
        let net = Net::new(&url, true).unwrap();
        let segs = App::hls_segments(&net, &url).await.unwrap();
        assert_eq!(segs.len(), 3);
        assert!(segs.iter().all(|s| s.key.is_some()), "every segment carries its key");
        let d = tmp("aes");
        let part = Part { file: "video.ts".into(), format: "x".into(), est: None, headers: vec![], src: Src::Segs { segs } };
        fx.clear_log();
        let len = App::fetch_part(&net, &d, &part, None, &Default::default(), 8, &|_| {}).await.unwrap();
        assert_eq!(std::fs::read(d.join("video.ts")).unwrap(), plain.concat());
        assert_eq!(len, plain.concat().len() as u64);
        let keys = fx.log().into_iter().filter(|r| r.target.ends_with("k.bin")).count();
        assert_eq!(keys, 1, "the key is fetched once");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// HLS cut by byte ranges (one file, RFC 8216 §4.3.2.2): the init's range, then each segment's (one with no
    /// offset follows the previous one), each asked for with Range and written in playlist order; a server that
    /// answers a range with the whole file is refused, never written
    #[tokio::test(flavor = "multi_thread")]
    async fn byte_range_hls_takes_exactly_each_range() {
        let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
        let all: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        fx.add_blob("all.mp4", all.clone());
        let m3u8 =
            "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MAP:URI=\"all.mp4\",BYTERANGE=\"100@0\"\n#EXTINF:6,\n#EXT-X-BYTERANGE:900@100\nall.mp4\n\
                    #EXTINF:6,\n#EXT-X-BYTERANGE:1000\nall.mp4\n#EXTINF:6,\n#EXT-X-BYTERANGE:7@4000\nall.mp4\n#EXT-X-ENDLIST\n";
        fx.add_blob("br.m3u8", m3u8.as_bytes().to_vec());
        let url = fx.url("/static/br.m3u8");
        let net = Net::new(&url, true).unwrap();
        let segs = App::hls_segments(&net, &url).await.unwrap();
        assert_eq!(segs.iter().map(|s| s.range).collect::<Vec<_>>(), [Some((0, 100)), Some((100, 900)), Some((1000, 1000)), Some((4000, 7))]);
        let d = tmp("byterange");
        let part = Part { file: "video.mp4".into(), format: "x".into(), est: None, headers: vec![], src: Src::Segs { segs } };
        fx.clear_log();
        let len = App::fetch_part(&net, &d, &part, None, &Default::default(), 8, &|_| {}).await.unwrap();
        let want = [&all[..2000], &all[4000..4007]].concat();
        assert_eq!(std::fs::read(d.join("video.mp4")).unwrap(), want);
        assert_eq!(len, want.len() as u64);
        let asked: Vec<String> = fx.log().iter().filter_map(|q| q.headers.iter().find(|(k, _)| k == "range").map(|(_, v)| v.clone())).collect();
        // asked for several at once, in any order
        let asked: std::collections::BTreeSet<&str> = asked.iter().map(String::as_str).collect();
        assert_eq!(asked, ["bytes=0-99", "bytes=100-999", "bytes=1000-1999", "bytes=4000-4006"].into());
        let _ = std::fs::remove_dir_all(&d);

        // a server without ranges (200, the whole file) is not this segment
        let no = Part {
            file: "v2.mp4".into(),
            format: "x".into(),
            est: None,
            headers: vec![],
            src: Src::Segs { segs: vec![Seg { url: fx.url("/norange?size=5000&seed=1"), key: None, range: Some((100, 900)) }] },
        };
        let d = tmp("byterange-no");
        let e = App::fetch_part(&net, &d, &no, None, &Default::default(), 8, &|_| {}).await.unwrap_err();
        assert!(e.contains("segment-range"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// a plain http stream: its size from a one-byte range, then 10 MiB ranges several at a time, each written at
    /// its own offset; resume fetches only the ranges not in the record
    #[tokio::test(flavor = "multi_thread")]
    async fn ranges_in_parallel_resume_from_the_record() {
        let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
        let size = 4 * CHUNK + 12345;
        let url = fx.url(&format!("/file?size={size}&seed=7&rate=40000000"));
        let net = Net::new(&url, true).unwrap();
        assert_eq!(App::range_total(&net, &url).await.unwrap(), size);
        let d = tmp("ranges");
        let part = Part { file: "video.mp4".into(), format: "x".into(), est: None, headers: vec![], src: Src::Ranges { url, total: size } };
        let mut body = vec![9u8; size as usize];
        for i in [0u64, 3] {
            let (a, b) = ((i * CHUNK) as usize, ((i + 1) * CHUNK) as usize);
            gdm_fixture::fill(7, i * CHUNK, &mut body[a..b]);
        }
        std::fs::write(d.join("video.mp4"), &body).unwrap();
        std::fs::write(d.join("video.mp4.units"), "3 0").unwrap();
        fx.clear_log();
        let live = gdm_core::seg::Live::default();
        live.want_conns.store(4, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(App::fetch_part(&net, &d, &part, None, &live, 8, &|_| {}).await.unwrap(), size);
        let sha = gdm_core::finalize::sha_handle(&std::fs::File::open(d.join("video.mp4")).unwrap()).unwrap();
        assert_eq!(sha, gdm_fixture::expected_sha256(7, size));
        let mut ranges: Vec<String> = fx.log().iter().filter_map(|r| r.headers.iter().find(|(k, _)| k == "range").map(|(_, v)| v.clone())).collect();
        ranges.sort();
        let want = |i: u64| format!("bytes={}-{}", i * CHUNK, ((i + 1) * CHUNK).min(size) - 1);
        assert_eq!(ranges, [want(1), want(2), want(4)]);
        assert!(fx.peak_inflight() >= 2, "ranges run in parallel");
        assert_eq!(gdm_media::parse_units(&std::fs::read_to_string(d.join("video.mp4.units")).unwrap(), 5).len(), 5);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// ffmpeg argv: every input gets its own protocol and demuxer lists (ffmpeg resets them at each -i), streams
    /// are mapped by role, the subtitle gets the container's codec and a known language tag only
    #[test]
    fn mux_args_whitelist_every_input_and_map_by_role() {
        let v = ("v.mp4".to_string(), "mov");
        let au = ("a.m4a".to_string(), "mov");
        let count = |a: &[String], k: &str| a.iter().filter(|x| *x == k).count();
        let a = mux_args(&[v.clone(), au.clone()], None, "mp4", "o.mp4").unwrap();
        assert_eq!((count(&a, "-protocol_whitelist"), count(&a, "-format_whitelist"), count(&a, "-i")), (2, 2, 2));
        assert!(a.join(" ").ends_with("-map 0:v:0 -map 1:a:0 -c copy -y o.mp4"), "{a:?}");
        let one = mux_args(std::slice::from_ref(&v), None, "mp4", "o.mp4").unwrap();
        assert!(!one.iter().any(|x| x == "-map"), "one part without a subtitle: as before");

        let s = SubPart { lang: "km".into(), auto: false, name: "ខ្មែរ".into(), ext: "vtt".into(), url: "https://s/k.vtt".into() };
        let a = mux_args(&[v.clone(), au], Some(("sub.vtt", &s)), "mp4", "o.mp4").unwrap().join(" ");
        assert!(a.contains("-f webvtt -i sub.vtt"), "{a}");
        assert!(a.contains("-map 0:v:0 -map 1:a:0 -map 2:s:0 -c copy -c:s mov_text"), "{a}");
        assert!(a.contains("title=ខ្មែរ") && a.contains("language=khm") && a.contains("-disposition:s:0 default"), "{a}");
        let a =
            mux_args(std::slice::from_ref(&v), Some(("sub.srt", &SubPart { ext: "srt".into(), lang: "xx-zz".into(), ..s.clone() })), "mkv", "o.mkv")
                .unwrap();
        let j = a.join(" ");
        assert!(j.contains("-f srt -i sub.srt") && j.contains("-map 0:v:0 -map 0:a:0? -map 1:s:0") && j.contains("-c:s srt"), "{j}");
        assert!(!j.contains("language="), "no tag for a code GDM does not know");
        assert_eq!(count(&a, "-format_whitelist"), 2);
        assert!(mux_args(&[v], Some(("sub.srt", &s)), "m4a", "o.m4a").is_err(), "no subtitle codec for audio files");
    }

    /// a long Khmer title is cut between whole letters (it was cut at 150 code points, inside one)
    #[test]
    fn a_long_title_is_cut_between_whole_letters() {
        let letter = "ស្ត្រី";
        let n = gdm_core::name::sanitize(&gdm_media::media_name(&letter.repeat(100), "mp4").unwrap());
        let stem = n.strip_suffix(".mp4").unwrap();
        assert!(stem.len() > letter.len() && stem.replace(letter, "").is_empty(), "{n}");
    }

    /// job.json sits in the user's folder: a tampered one never names another file, and its addresses still go
    /// through the network policy (an IP literal on the LAN that is not the row's page host is refused)
    #[tokio::test(flavor = "multi_thread")]
    async fn tampered_manifest_is_refused() {
        let ok = |file: &str, container: &str| Manifest {
            container: container.into(),
            video: true,
            audio: false,
            parts: vec![Part { file: file.into(), format: "x".into(), est: None, headers: vec![], src: Src::Http { url: "https://a/b".into() } }],
            sub: None,
        };
        assert!(check_manifest(&ok("video.mp4", "mp4")).is_ok());
        // a subtitle: only srt/vtt, a plain code and name, http(s), into a video of mp4/mkv/webm
        let sub = SubPart { lang: "km".into(), auto: false, name: "ខ្មែរ".into(), ext: "srt".into(), url: "https://s/k.srt".into() };
        let with = |s: SubPart, container: &str, video: bool| Manifest { sub: Some(s), video, ..ok("video.mp4", container) };
        assert!(check_manifest(&with(sub.clone(), "mp4", true)).is_ok());
        for bad in [
            with(SubPart { ext: "exe".into(), ..sub.clone() }, "mp4", true),
            with(SubPart { lang: "../x".into(), ..sub.clone() }, "mp4", true),
            with(SubPart { name: "a\u{7}".into(), ..sub.clone() }, "mp4", true),
            with(SubPart { url: "file:///C:/x.srt".into(), ..sub.clone() }, "mp4", true),
            with(sub.clone(), "m4a", true),
            with(sub.clone(), "mp4", false),
        ] {
            assert_eq!(check_manifest(&bad).unwrap_err(), "media-manifest", "{bad:?}");
        }
        // a job.json from before subtitles still reads
        let old: Manifest = serde_json::from_str(r#"{"container":"mp4","video":true,"audio":false,"parts":[]}"#).unwrap();
        assert!(old.sub.is_none());
        assert!(check_manifest(&ok("audio.ts", "mkv")).is_ok());
        for (f, c) in [
            ("../video.mp4", "mp4"),
            ("video.exe", "mp4"),
            (r"C:\x\video.mp4", "mp4"),
            ("video.mp4.exe", "mp4"),
            ("x.mp4", "mp4"),
            ("video.mp4", "exe"),
        ] {
            assert_eq!(check_manifest(&ok(f, c)).unwrap_err(), "media-manifest", "{f} {c}");
        }
        let net = Net::new("https://example.com/watch", true).unwrap();
        assert!(net.get("http://192.168.1.1/x").unwrap_err().starts_with("forbidden "), "not the page host: no [Allow]");
        // W-02: a row nobody confirmed reaches not even its own private host; a confirmed one does
        let e = Net::new("http://192.168.1.9/watch", false).unwrap().get("http://192.168.1.9/v.mp4").unwrap_err();
        assert!(e.starts_with("Forbidden: ") && e.contains("192.168.1.9 -> ") && e.contains("(private"), "{e}");
        assert!(Net::new("http://192.168.1.9/watch", true).unwrap().get("http://192.168.1.9/v.mp4").is_ok());
        // another private host than the page's: a plain refusal ([Allow] grants only the page host)
        let e = Net::new("http://192.168.1.9/watch", true).unwrap().get("http://10.0.0.7/v.mp4").unwrap_err();
        assert!(e.starts_with("forbidden "), "{e}");
        assert!(lan_ok_for("http://NAS.local/w", Some("nas.local")));
        assert!(!lan_ok_for("http://other.local/w", Some("nas.local")), "a grant stays with its host");
        assert!(!lan_ok_for("http://nas.local/w", Some("")) && !lan_ok_for("http://nas.local/w", None));
        assert!(net.get("file:///C:/x").is_err());

        let d = tmp("tamper");
        let a = App::open(&d.join("data")).unwrap();
        let dl = d.join("dl");
        std::fs::create_dir_all(&dl).unwrap();
        let id = a.engine.add(gdm_core::NewJob { url: "https://example.com/watch".into(), dir: dl, ..Default::default() }).unwrap();
        let parts = parts_dir(&a.engine.job(&id).unwrap().dir, &id);
        std::fs::create_dir_all(&parts).unwrap();
        save_json(&parts.join("job.json"), &ok(r"..\..\evil.exe", "mp4")).unwrap();
        assert!(parts_of(&a.engine, &id).is_some());
        let e = a.media_run(&id, &parts, None, Arc::default()).await.unwrap_err();
        assert_eq!(e, gdm_core::Fail::Io("media-manifest".into()));
        assert_eq!(a.engine.job(&id).unwrap().error_code.as_deref(), Some("media-manifest"));
        drop(a);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Referer, Origin and User-Agent reach the stream's server; nothing else does, also not from a tampered job.json
    #[tokio::test(flavor = "multi_thread")]
    async fn stream_headers_are_sent_and_only_the_safe_ones() {
        let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
        fx.add_blob("s0.ts", vec![7; 100]);
        let h = |k: &str, v: &str| (k.to_string(), v.to_string());
        let d = tmp("hdr");
        let part = Part {
            file: "video.ts".into(),
            format: "x".into(),
            est: None,
            headers: vec![
                h("Referer", "https://site.example/watch"),
                h("User-Agent", "UA-1"),
                h("Origin", "file:///C:/x"),
                h("Cookie", "sid=1"),
                h("Authorization", "Bearer x"),
                h("X-Other", "y"),
                h("Accept", "a\r\nb"),
            ],
            src: Src::Segs { segs: vec![Seg { url: fx.url("/static/s0.ts"), key: None, range: None }] },
        };
        App::fetch_part(&Net::new(&fx.url("/"), true).unwrap(), &d, &part, None, &Default::default(), 1, &|_| {}).await.unwrap();
        let log = fx.log();
        let sent = |k: &str| log[0].headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!((sent("referer"), sent("user-agent")), (Some("https://site.example/watch"), Some("UA-1")));
        for k in ["origin", "cookie", "authorization", "x-other"] {
            assert_eq!(sent(k), None, "{k}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn parts_are_told_apart_by_their_first_bytes() {
        let d = tmp("demux");
        let f = d.join("video.ts");
        let id3 = |n: u8, rest: &[u8]| [b"ID3\x04\0\0\0\0\0", &[n][..], &vec![0; n as usize], rest].concat();
        for (b, want) in [
            (b"\0\0\0\x18ftypiso5".to_vec(), Some("mov")),
            (b"\0\0\0\x18moof".to_vec(), Some("mov")),
            (vec![0x47, 0x40, 0x11, 0x10], Some("mpegts")),
            (id3(20, &[0xff, 0xf1, 0x50]), Some("aac")),
            (id3(5, &id3(9, &[0xff, 0xfb, 0x90])), Some("mp3")),
            (b"\x1a\x45\xdf\xa3".to_vec(), Some("matroska")),
            (b"RIFF\0\0\0\0AVI LIST".to_vec(), Some("avi")),
            (b"RIFF\0\0\0\0WAVEfmt ".to_vec(), Some("wav")),
            (b"#EXTM3U\nfile:///C:/x".to_vec(), None),
            (id3(99, &[])[..40].to_vec(), None),
            (vec![], None),
        ] {
            std::fs::write(&f, &b).unwrap();
            assert_eq!(demuxer(&f).unwrap(), want, "{b:x?}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Windows: ending a run ends all it started, not only the first process (yt-dlp.exe starts itself again)
    #[cfg(windows)]
    #[tokio::test]
    async fn a_cancelled_helper_takes_its_children_along() {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let ps = "$p = Start-Process ping -ArgumentList '-n','60','127.0.0.1' -NoNewWindow -PassThru; $p.Id; Wait-Process $p.Id";
        let mut c = tokio::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", ps])
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let g = contain(&c).expect("a job object");
        let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
        let pid = loop {
            let l = lines.next_line().await.unwrap().expect("the child's id");
            if let Ok(n) = l.trim().parse::<u32>() {
                break n;
            }
        };
        let alive = || {
            let o = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().unwrap();
            String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\""))
        };
        assert!(alive());
        drop(g);
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!alive(), "the child went on after the run was cancelled");
    }
}
