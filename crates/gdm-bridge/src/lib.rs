// SPDX-License-Identifier: RPL-1.5
//! Browser <-> gdm-bridge <-> gdm.exe protocol (B-01, B-03) and the per-user pipe (B-02).
//! The protocol has no dir/path/hook/auto-start field at all: the browser can only propose a URL with its
//! referrer, a suggested name, size, mime and the cookie for that URL. Unknown fields reject the message.
use serde::{Deserialize, Serialize};

pub const HOST: &str = "com.goldeniq.gdm";
/// B-03: rejected before allocating. 1 MiB: a form's body (MAX_FORM) with its cookie and addresses fits
pub const MAX_MSG: u32 = 1024 * 1024;
/// a form sent again by GDM (POST download): at most 512 KiB (ASP.NET __VIEWSTATE forms pass 64 KiB)
pub const MAX_FORM: usize = 512 * 1024;
/// the form types GDM sends again, exactly as the browser did; multipart (it may hold a file) never
pub fn form_type(ctype: &str) -> bool {
    let base = ctype.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    ctype.len() <= 128 && !ctype.chars().any(|c| c.is_control()) && matches!(base.as_str(), "application/x-www-form-urlencoded" | "text/plain")
}
pub const MAX_URL: usize = 8 * 1024;
pub const MAX_NAME: usize = 1024;
pub const MAX_COOKIE: usize = 32 * 1024;
pub const MAX_LINKS: usize = 500;
pub const MAX_UA: usize = 512;

/// Extension ids (B-01). The stores assign their own: the owner fills CWS_ID / EDGE_ID when the store item
/// is reserved (uploaded, not yet published), BEFORE building the app that ships with it. Both the bridge
/// allow-list and the app's "Install extension" links read them; an empty id is never allowed.
pub const DEV_ID: &str = "khgpllebdmknoollimkfkggepiembabi"; // unpacked build (key in extension/build.mjs)
pub const CWS_ID: &str = ""; // Chrome Web Store (also Brave, Vivaldi, Opera with its Chrome add-on)
pub const EDGE_ID: &str = ""; // Edge Add-ons
pub const FIREFOX_IDS: &[&str] = &["gdm@goldeniq.dev"]; // fixed in the manifest, AMO keeps it
pub const AMO_LISTED: bool = false; // true once the Firefox add-on is published on AMO

pub mod added;
pub mod browsers;

pub fn chrome_ids() -> impl Iterator<Item = &'static str> {
    [DEV_ID, CWS_ID, EDGE_ID].into_iter().filter(|i| !i.is_empty())
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "t", rename_all = "lowercase", deny_unknown_fields)]
pub enum Msg {
    /// popup/onboarding: "connected" (J2.2); the reply carries the catch settings the extension applies
    /// `quiet`: asked by a page loading (video/selection button) or the browser starting, not by the user: the
    /// bridge does not start a GDM the user quit (E3). A download, the popup and a click still start it.
    Hello {
        browser: String,
        ver: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quiet: bool,
    },
    /// one caught download (B-05: the reply is the ack; no ack within 3 s => the browser keeps it)
    Handoff {
        hid: String,
        url: String,
        referrer: Option<String>,
        name: Option<String>,
        size: Option<u64>,
        mime: Option<String>,
        cookie: Option<String>,
        /// the browser's User-Agent (IDM parity: a cookie such as Cloudflare's cf_clearance only works with it)
        ua: Option<String>,
        /// from a private window: never joined with a usual window's download of the same link (their cookies stay
        /// apart), never the answer to a refresh, and not in the popup's recent list
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private: bool,
    },
    /// a download that came from a form on a site the user let GDM take them from (IDM parity): GDM sends the form
    /// ONCE itself and says through PostState whether its copy started, before the browser's copy is cancelled.
    /// Never sent twice for one download (no retry on a lost answer: a second POST could repeat an action)
    HandoffPost {
        hid: String,
        url: String,
        referrer: Option<String>,
        name: Option<String>,
        size: Option<u64>,
        mime: Option<String>,
        cookie: Option<String>,
        ua: Option<String>,
        /// the form's Content-Type as the browser sent it (form_type)
        ctype: String,
        /// the form's bytes, base64 (at most MAX_FORM decoded)
        body: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private: bool,
    },
    /// how a HandoffPost went: "waiting", "taken" (GDM's copy is on disk: the browser's may go) or "refused"
    PostState { hid: String },
    /// the browser had already finished this download when we tried to cancel it: drop GDM's copy
    Dup { hid: String },
    /// context menu "download all links" (P1 #15): shown for selection, nothing starts by itself
    /// `cookie` (the browser's, like a handoff) belongs to the origin of `urls[0]`: GDM gives it only to the
    /// links of that same origin, never to another site's links
    Links {
        urls: Vec<String>,
        referrer: Option<String>,
        cookie: Option<String>,
        ua: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private: bool,
    },
    /// popup: recent downloads
    Status {},
    /// popup "download a video from this page" (D5, opt-in per site): GDM asks in its own window (D10)
    /// cookie: that page's own cookie, from the user's click on its video button (yt-dlp, that host only)
    /// referrer, title: `page` is a stream or a media file: the page that plays it, and that page's title for the
    /// file's name (IDM parity: a playlist is called "master.m3u8" and its server may refuse it without the page)
    Video {
        page: String,
        #[serde(default)]
        cookie: Option<String>,
        #[serde(default)]
        referrer: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        ua: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        private: bool,
    },
    /// popup "Use this browser's proxy in GDM" (IDM's "get from browser"): the browser's own proxy setting, read
    /// with chrome.proxy after the user's click. GDM shows it and applies it only when the user says so.
    /// mode: "manual" (http and/or socks host:port, bypass in GDM's list form) | "system"
    Proxy {
        mode: String,
        #[serde(default)]
        http: String,
        #[serde(default)]
        socks: String,
        #[serde(default)]
        bypass: Vec<String>,
    },
    /// gdm.exe command line (I-02). Never accepted from a browser: `parse` (the bridge's decoder) refuses it,
    /// and the pipe server accepts it only from a client process whose image is gdm.exe itself.
    Cli {
        /// d (IDM /d, `add`), s (IDM /s, `start-queue`), list
        cmd: String,
        url: Option<String>,
        /// /p: an existing folder (checked by handle in gdm.exe; dangerous folders refused)
        dir: Option<String>,
        /// /f
        name: Option<String>,
        /// /a: add to the main queue, do not start
        add_only: bool,
        /// /n: no questions (no Download Info dialog)
        silent: bool,
        /// /q: exit GDM after this download, only when this call started GDM
        quit_after: bool,
    },
}

/// what reaches gdm.exe: the message plus the caller the bridge verified from argv (B-01)
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub origin: String,
    pub msg: Msg,
}

fn http_url(s: &str) -> bool {
    s.len() <= MAX_URL && (s.starts_with("https://") || s.starts_with("http://")) && !s.chars().any(|c| c.is_control())
}

/// a link to download: http(s), or ftp(s) (a page's links, the command line)
fn link_url(s: &str) -> bool {
    http_url(s) || (s.len() <= MAX_URL && (s.starts_with("ftp://") || s.starts_with("ftps://")) && !s.chars().any(|c| c.is_control()))
}

impl Msg {
    pub fn validate(&self) -> Result<(), &'static str> {
        let short = |s: &str, n: usize| s.len() <= n && !s.chars().any(|c| c.is_control());
        let ok = match self {
            Msg::Hello { browser, ver, .. } => short(browser, 32) && short(ver, 32),
            Msg::Handoff { hid, url, referrer, name, mime, cookie, ua, .. } => {
                short(hid, 64)
                    && http_url(url)
                    && referrer.as_deref().is_none_or(http_url)
                    && name.as_deref().is_none_or(|s| short(s, MAX_NAME))
                    && mime.as_deref().is_none_or(|s| short(s, 256))
                    && cookie.as_deref().is_none_or(|s| short(s, MAX_COOKIE))
                    && ua.as_deref().is_none_or(|s| short(s, MAX_UA))
            }
            Msg::HandoffPost { hid, url, referrer, name, mime, cookie, ua, ctype, body, .. } => {
                short(hid, 64)
                    && http_url(url)
                    && referrer.as_deref().is_none_or(http_url)
                    && name.as_deref().is_none_or(|s| short(s, MAX_NAME))
                    && mime.as_deref().is_none_or(|s| short(s, 256))
                    && cookie.as_deref().is_none_or(|s| short(s, MAX_COOKIE))
                    && ua.as_deref().is_none_or(|s| short(s, MAX_UA))
                    && form_type(ctype)
                    && body.len() <= MAX_FORM.div_ceil(3) * 4
                    && body.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
            }
            Msg::PostState { hid } | Msg::Dup { hid } => short(hid, 64),
            Msg::Links { urls, referrer, cookie, ua, .. } => {
                !urls.is_empty()
                    && urls.len() <= MAX_LINKS
                    && urls.iter().all(|u| link_url(u))
                    && referrer.as_deref().is_none_or(http_url)
                    && cookie.as_deref().is_none_or(|s| short(s, MAX_COOKIE))
                    && ua.as_deref().is_none_or(|s| short(s, MAX_UA))
            }
            Msg::Status {} => true,
            Msg::Video { page, cookie, referrer, title, ua, .. } => {
                http_url(page)
                    && cookie.as_ref().is_none_or(|c| c.len() <= 16 * 1024)
                    && referrer.as_deref().is_none_or(http_url)
                    && title.as_deref().is_none_or(|s| short(s, MAX_NAME))
                    && ua.as_deref().is_none_or(|s| short(s, MAX_UA))
            }
            Msg::Proxy { mode, http, socks, bypass } => {
                // host:port only: letters, digits, . - : [ ] (an IPv6 literal); a pattern adds * and < > (<local>)
                let hp = |s: &str| s.len() <= 262 && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c));
                let pat = |s: &str| !s.is_empty() && s.len() <= 253 && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]*<>_".contains(c));
                match mode.as_str() {
                    "system" => http.is_empty() && socks.is_empty() && bypass.is_empty(),
                    "manual" => {
                        (!http.is_empty() || !socks.is_empty()) && hp(http) && hp(socks) && bypass.len() <= 100 && bypass.iter().all(|b| pat(b))
                    }
                    _ => false,
                }
            }
            Msg::Cli { cmd, url, dir, name, .. } => {
                matches!(cmd.as_str(), "d" | "s" | "list")
                    && (cmd != "d" || url.as_deref().is_some_and(link_url))
                    && dir.as_deref().is_none_or(|d| short(d, 1024))
                    && name.as_deref().is_none_or(|n| short(n, MAX_NAME))
            }
        };
        ok.then_some(()).ok_or("rejected")
    }
}

/// strict parse: typed, unknown fields refused, recursion limited by serde_json (128), limits checked
pub fn parse(b: &[u8]) -> Result<Msg, String> {
    if b.len() > MAX_MSG as usize {
        return Err("too large".into());
    }
    let m: Msg = serde_json::from_slice(b).map_err(|e| e.to_string())?;
    if matches!(m, Msg::Cli { .. }) {
        return Err("rejected".into()); // the browser can never speak for the command line (I-02)
    }
    m.validate()?;
    Ok(m)
}

/// Chrome/Edge pass the caller origin as argv[1]; Firefox passes the manifest path and the extension id
pub fn caller(args: &[String]) -> Option<String> {
    let a1 = args.get(1)?;
    if let Some(id) = a1.strip_prefix("chrome-extension://").and_then(|s| s.strip_suffix('/')) {
        return chrome_ids().any(|i| i == id).then(|| a1.clone());
    }
    if a1.to_ascii_lowercase().ends_with(".json") {
        let id = args.get(2)?;
        return FIREFOX_IDS.contains(&id.as_str()).then(|| id.clone());
    }
    None
}

// ---- the verified local channel to gdm.exe: Windows named pipe (SID in the name, server image checked) or a
// Unix socket in a private folder (peer uid + executable checked); same contract, B-02 ----
#[cfg(windows)]
#[path = "ipc_windows.rs"]
mod ipc;
#[cfg(unix)]
#[path = "ipc_unix.rs"]
mod ipc;
pub use ipc::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// the browser's proxy: host:port and GDM's bypass forms only, nothing that could smuggle a URL or a command
    #[test]
    fn proxy_from_the_browser_is_checked() {
        let m = |mode: &str, http: &str, socks: &str, bypass: &[&str]| Msg::Proxy {
            mode: mode.into(),
            http: http.into(),
            socks: socks.into(),
            bypass: bypass.iter().map(|s| s.to_string()).collect(),
        };
        assert!(m("manual", "127.0.0.1:8080", "", &["<local>", "*.corp.example", "192.168.*"]).validate().is_ok());
        assert!(m("manual", "", "[::1]:1080", &[]).validate().is_ok());
        assert!(m("system", "", "", &[]).validate().is_ok());
        for bad in [
            m("manual", "", "", &[]),
            m("manual", "http://evil/x", "", &[]),
            m("manual", "a b:1", "", &[]),
            m("manual", "h:1", "", &["a\nb"]),
            m("manual", "h:1", "", &[""]),
            m("system", "h:1", "", &[]),
            m("pac", "", "", &[]),
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert!(m("manual", "h:1", "", &vec!["*.a"; 101]).validate().is_err());
    }
    #[test]
    fn b01_unknown_or_path_fields_rejected() {
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"https://e.com/a.exe","dir":"C:/Startup"}"#).is_err());
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"https://e.com/a.exe","path":"x"}"#).is_err());
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"https://e.com/a.exe","auto_start":true}"#).is_err());
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"file:///C:/x"}"#).is_err());
        // ftp(s): a page's links and the command line, never a browser hand-off (browsers download no FTP)
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"ftp://e.com/a.iso"}"#).is_err());
        assert!(parse(br#"{"t":"links","urls":["ftp://e.com/a.iso","ftps://e.com/b.iso"]}"#).is_ok());
        assert!(parse(br#"{"t":"links","urls":["ftp://e.com/a\r\nDELE x"]}"#).is_err());
        assert!(parse(br#"{"t":"links","urls":["gopher://e.com/a"]}"#).is_err());
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"https://e.com/a\r\nX: y"}"#).is_err());
        assert!(parse(br#"{"t":"hook","cmd":"calc"}"#).is_err());
        let cli = br#"{"t":"cli","cmd":"d","url":"https://e.com/a.exe","dir":"C:/Users/x/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Startup","name":null,"add_only":false,"silent":true,"quit_after":false}"#;
        assert!(serde_json::from_slice::<Msg>(cli).is_ok_and(|m| m.validate().is_ok()), "a well-formed CLI message");
        assert!(parse(cli).is_err(), "I-02: the browser bridge never forwards a CLI message");
        assert!(parse(br#"{"t":"video","page":"https://e.com/watch"}"#).is_ok(), "D5 page video message");
        let from = r#"{"t":"video","page":"https://cdn.e/m.m3u8","referrer":"https://e.com/watch","title":"វីដេអូ","ua":"Mozilla/5.0"}"#;
        assert!(parse(from.as_bytes()).is_ok(), "a stream with the page that plays it");
        assert!(parse(from.replace("https://e.com/watch", "file:///C:/x").as_bytes()).is_err());
        assert!(parse(from.replace("Mozilla", "a\\r\\nCookie: y").as_bytes()).is_err(), "UA header injection");
        assert!(parse(br#"{"t":"video","page":"file:///C:/x"}"#).is_err() && parse(br#"{"t":"video","page":"https://e.com/","auto":true}"#).is_err());
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"https://e.com/a.zip","name":"a.zip","size":5}"#).is_ok());
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"https://e.com/a.zip","ua":"Mozilla/5.0"}"#).is_ok(), "browser UA");
        assert!(parse(br#"{"t":"handoff","hid":"1","url":"https://e.com/a.zip","ua":"x\r\nCookie: y"}"#).is_err(), "UA header injection");
        assert!(parse(br#"{"t":"links","urls":["https://e.com/a"],"cookie":"s=1","ua":"Mozilla/5.0"}"#).is_ok(), "link menu cookie");
        assert!(parse(br#"{"t":"links","urls":["https://e.com/a"],"referrer":null}"#).is_ok(), "old extensions (no cookie/ua) still work");
        assert_eq!(
            parse(br#"{"t":"hello","browser":"chrome","ver":"1","quiet":true}"#),
            Ok(Msg::Hello { browser: "chrome".into(), ver: "1".into(), quiet: true }),
            "E3 quiet hello"
        );
        assert!(
            parse(br#"{"t":"hello","browser":"chrome","ver":"1"}"#).is_ok_and(|m| matches!(m, Msg::Hello { quiet: false, .. })),
            "a plain hello starts GDM as before"
        );
    }
    #[test]
    fn b03_limits_and_depth() {
        let long = format!(r#"{{"t":"handoff","hid":"1","url":"https://e.com/{}"}}"#, "a".repeat(MAX_URL));
        assert!(parse(long.as_bytes()).is_err());
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert!(parse(deep.as_bytes()).is_err(), "deep JSON refused without overflow");
        assert!(parse(&vec![b' '; MAX_MSG as usize + 1]).is_err());
        let many = format!(r#"{{"t":"links","urls":[{}]}}"#, vec![r#""https://e.com/a""#; MAX_LINKS + 1].join(","));
        assert!(parse(many.as_bytes()).is_err());
    }
    #[test]
    fn post_handoff_is_bounded_and_never_multipart() {
        let m = |ct: &str, body: &str| {
            format!(
                r#"{{"t":"handoffpost","hid":"h","url":"https://e.com/dl","ctype":"{ct}","body":"{body}","cookie":"{}"}}"#,
                "c".repeat(MAX_COOKIE)
            )
        };
        let full = "A".repeat(MAX_FORM.div_ceil(3) * 4);
        assert!(parse(m("application/x-www-form-urlencoded", &full).as_bytes()).is_ok(), "the largest form with the largest cookie fits MAX_MSG");
        assert!(parse(m("text/plain; charset=UTF-8", "dD15DQo=").as_bytes()).is_ok());
        assert!(parse(m("application/x-www-form-urlencoded", &format!("{full}AAAA")).as_bytes()).is_err(), "over MAX_FORM");
        assert!(parse(m("multipart/form-data; boundary=x", "eA==").as_bytes()).is_err(), "multipart may carry a file: never");
        assert!(parse(m("application/json", "e30=").as_bytes()).is_err());
        assert!(parse(m("application/x-www-form-urlencoded", "a b").as_bytes()).is_err(), "base64 only");
        assert!(parse(br#"{"t":"handoffpost","hid":"h","url":"ftp://e.com/dl","ctype":"text/plain","body":""}"#).is_err());
        assert!(parse(br#"{"t":"poststate","hid":"h"}"#).is_ok());
    }
    /// B-03 randomized decoder campaign (not coverage-guided; cargo-fuzz runs in CI): random bytes and
    /// mutations of valid messages never panic, and every accepted message respects the limits.
    /// GDM_FUZZ_ITERS (default 20 000) sets the size; G6 evidence ran 5 000 000.
    #[test]
    fn b03_randomized_decoder() {
        let n: u64 = std::env::var("GDM_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
        let seeds: [&[u8]; 4] = [
            br#"{"t":"handoff","hid":"1","url":"https://e.com/a.zip","referrer":null,"name":"a.zip","size":5,"mime":"x","cookie":"a=b"}"#,
            br#"{"t":"links","urls":["https://e.com/a","http://e.com/b"],"referrer":"https://e.com/"}"#,
            br#"{"t":"hello","browser":"chrome","ver":"0.9.0"}"#,
            br#"{"t":"dup","hid":"x"}"#,
        ];
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut accepted = 0u64;
        for i in 0..n {
            let mut b: Vec<u8> = if i % 4 == 0 { (0..(rnd() % 512)).map(|_| rnd() as u8).collect() } else { seeds[(rnd() % 4) as usize].to_vec() };
            for _ in 0..(rnd() % 6) {
                if b.is_empty() {
                    break;
                }
                let k = (rnd() as usize) % b.len();
                match rnd() % 4 {
                    0 => b[k] = rnd() as u8,
                    1 => drop(b.remove(k)),
                    2 => b.insert(k, [b'"', b'{', b'}', b'[', b']', b',', b':', 0x5C, 0xC3, 0x80][(rnd() % 10) as usize]),
                    _ => {
                        let r: Vec<u8> = b[k..].iter().take(64).copied().collect();
                        b.splice(k..k, r);
                    }
                }
            }
            if let Ok(m) = parse(&b) {
                accepted += 1;
                assert!(m.validate().is_ok());
                if let Msg::Handoff { url, name, cookie, .. } = &m {
                    assert!(url.len() <= MAX_URL && (url.starts_with("http://") || url.starts_with("https://")));
                    assert!(name.as_deref().is_none_or(|v| v.len() <= MAX_NAME) && cookie.as_deref().is_none_or(|v| v.len() <= MAX_COOKIE));
                }
            }
        }
        println!("b03 randomized: {n} inputs, {accepted} accepted, 0 panics");
    }

    #[test]
    fn b01_caller_allow_list() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(caller(&a(&["gdm-bridge", &format!("chrome-extension://{DEV_ID}/")])).is_some());
        assert!(caller(&a(&["gdm-bridge", "chrome-extension:///"])).is_none(), "an unset store id is never allowed");
        assert!(caller(&a(&["gdm-bridge", "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"])).is_none());
        assert!(caller(&a(&["gdm-bridge", "C:\\x\\firefox.json", FIREFOX_IDS[0]])).is_some());
        assert!(caller(&a(&["gdm-bridge", "C:\\x\\firefox.json", "evil@x"])).is_none());
        assert!(caller(&a(&["gdm-bridge"])).is_none());
    }
}
