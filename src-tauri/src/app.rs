// SPDX-License-Identifier: RPL-1.5
//! App state between the UI, the bridge pipe and gdm-core: settings, categories, running jobs (live progress,
//! pause = drop the run), the Download Info queue, toasts. Commands address jobs by ID only (X-01, X-02).
use gdm_core::store::{Counts, ListQ, Row, Store};
use gdm_core::{limiter, seg::Live, Engine, Fail, NewJob, Unverified};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// what a Windows login grant names: the origin (scheme, host, port; "https://share.corp.example"), so a grant
/// made over https never goes to the same host over http or another port; http(s) only
pub fn windows_origin(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())?;
    Some(u.origin().ascii_serialization())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Category {
    pub id: String,
    pub name_km: String,
    pub name_en: String,
    /// sub-folder of the download folder ("" = the folder itself)
    pub sub: String,
    pub exts: Vec<String>,
    /// site patterns (`*.example.com`) whose downloads go to this category whatever the type (P1 #19)
    #[serde(default)]
    pub sites: Vec<String>,
    /// "remember this folder for the category": an absolute folder chosen in the native picker only
    #[serde(default)]
    pub dir: String,
    /// one of ICONS ("" = the default for the id)
    #[serde(default)]
    pub icon: String,
}

/// the icons the UI draws for a smart folder (design/mockups/icons.js names)
pub const ICONS: &[&str] =
    &["folder", "file-zip", "file-doc", "file-audio", "app-window", "file-video", "file-image", "hash", "globe", "link", "download-simple"];
pub const MAX_CATEGORIES: usize = 64;

fn default_icon(id: &str) -> &'static str {
    match id {
        "compressed" => "file-zip",
        "documents" => "file-doc",
        "music" => "file-audio",
        "programs" => "app-window",
        "video" => "file-video",
        "images" => "file-image",
        _ => "folder",
    }
}

fn valid_cat_id(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn tidy_name(n: &str) -> Result<String, String> {
    let n = n.trim();
    if n.is_empty() || n.chars().count() > 40 || n.chars().any(char::is_control) {
        return Err("bad-name".into());
    }
    Ok(n.to_string())
}

/// a sub-folder name of the download folder; "" stays "" (sanitize alone would make it "download")
fn tidy_sub(sub: &str) -> String {
    if sub.trim().is_empty() {
        return String::new();
    }
    let s = gdm_core::name::sanitize(sub).replace(['\\', '/'], "");
    if s == "_" {
        String::new()
    } else {
        s
    }
}

/// Smart Folders (docs/v2/contract.md §5): ids unique [a-z0-9-]{1,32}, `general` present and first, at most 64,
/// names 1..40, a type in one folder only (first wins), none in `general`; a folder path is never taken from the
/// patch (only the native picker sets it), and a new folder's sub-folder is its sanitized name
pub fn check_categories(cats: Vec<Category>, old: &[Category]) -> Result<Vec<Category>, String> {
    if cats.len() > MAX_CATEGORIES {
        return Err("too-many".into());
    }
    let mut ids = std::collections::HashSet::new();
    let mut seen_ext = std::collections::HashSet::new();
    let mut out: Vec<Category> = Vec::with_capacity(cats.len() + 1);
    for mut c in cats {
        if !valid_cat_id(&c.id) || !ids.insert(c.id.clone()) {
            return Err("bad-id".into());
        }
        c.name_km = tidy_name(&c.name_km)?;
        c.name_en = tidy_name(&c.name_en)?;
        let prev = old.iter().find(|o| o.id == c.id);
        c.sub = match prev {
            None if c.id != "general" => tidy_sub(&c.name_en.replace(['/', '\\', ':'], " ")),
            _ => tidy_sub(&c.sub),
        };
        c.dir = prev.map(|o| o.dir.clone()).unwrap_or_default();
        if !ICONS.contains(&c.icon.as_str()) {
            c.icon = default_icon(&c.id).into();
        }
        let exts = std::mem::take(&mut c.exts);
        if c.id != "general" {
            c.exts = exts
                .iter()
                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| !e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
                .filter(|e| seen_ext.insert(e.clone()))
                .collect();
        }
        c.sites = c
            .sites
            .iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| !p.is_empty() && p.len() <= 253 && !p.contains(['/', ' ']))
            .take(64)
            .collect();
        out.push(c);
    }
    match out.iter().position(|c| c.id == "general") {
        Some(0) => {}
        Some(i) => {
            let g = out.remove(i);
            out.insert(0, g);
        }
        None => {
            if out.len() >= MAX_CATEGORIES {
                return Err("too-many".into());
            }
            let mut g = default_categories().swap_remove(0);
            g.dir = old.iter().find(|o| o.id == "general").map(|o| o.dir.clone()).unwrap_or_default();
            out.insert(0, g);
        }
    }
    Ok(out)
}

fn cat(id: &str, km: &str, en: &str, sub: &str, exts: &str) -> Category {
    Category {
        id: id.into(),
        name_km: km.into(),
        name_en: en.into(),
        sub: sub.into(),
        exts: exts.split(' ').filter(|s| !s.is_empty()).map(String::from).collect(),
        sites: vec![],
        dir: String::new(),
        icon: default_icon(id).into(),
    }
}

/// IDM 6.43's six categories (idm.md §1.6, §22), sub-folders of Downloads, with the types people download
/// worldwide today (2026-11-14, owner): modern compressors (zstd, lz4, xz/tar compounds), Korean ALZip/Egg
/// and Hangul (alz egg hwp hwpx), Chinese WPS Office (wps et dps), Japanese Ichitaro (jtd; lzh was already
/// IDM's), e-books and comics, Android/iOS/macOS/Linux packages, disk and VM images, lossless audio, disc and
/// camera video. Split volumes sort with their archive (name::type_extension: .7z.001, .r00, .z01).
pub fn default_categories() -> Vec<Category> {
    vec![
        cat("general", "ផ្សេងៗ", "Other", "", ""),
        cat("compressed", "ឯកសារបង្ហាប់", "Compressed", "Compressed", CAT_COMPRESSED),
        cat("documents", "ឯកសារ", "Documents", "Documents", CAT_DOCUMENTS),
        cat("images", "រូបភាព", "Images", "Images", CAT_IMAGES),
        cat("music", "តន្ត្រី", "Music", "Music", CAT_MUSIC),
        cat("programs", "កម្មវិធី", "Programs", "Programs", CAT_PROGRAMS),
        cat("video", "វីដេអូ", "Video", "Video", CAT_VIDEO),
    ]
}

const CAT_COMPRESSED: &str =
    "zip rar 7z arj gz gzip bz2 xz tar tgz sit sitx sea ace lzh z zst lz lz4 lzma tbz tbz2 txz tzst cab wim cpio alz egg pea zpaq arc";
const CAT_DOCUMENTS: &str = "pdf doc docx ppt pptx pps xls xlsx odt ods odp epub rtf odg djvu mobi azw azw3 fb2 cbz cbr chm xps oxps hwp hwpx wps et dps jtd pages numbers key";
const CAT_MUSIC: &str = "mp3 wav wma mpa ram ra aac aif aiff m4a ogg flac opus ape wv dsf dff mka m4b mid midi amr ac3 dts tta";
const CAT_PROGRAMS: &str = "exe msi msu msix msixbundle appx appxbundle apk xapk apks apkm aab ipa dmg pkg deb rpm appimage flatpakref snap iso img bin esd vhd vhdx vmdk qcow2 ova";
const CAT_VIDEO: &str = "avi mpg mpe mpeg asf wmv mov qt rm rmvb mp4 m4v flv webm ogv mkv 3gp 3g2 ts m2ts mts vob f4v m2v mxf ogm divx wtv";
/// 2026-12-11 (owner: every file has a place): images are among the most downloaded types and IDM has no folder for them
const CAT_IMAGES: &str = "jpg jpeg png gif webp bmp tif tiff svg ico heic heif avif jxl psd raw dng cr2 cr3 nef arw orf rw2 raf";

/// the built-in table's folder for a type (gdm_core::filetypes), except the types a default folder lists: those
/// belong to the user once shown as chips, so one removed from its folder goes to Other, not back by the table
pub fn builtin_category(ext: &str) -> Option<&'static str> {
    static LISTED: std::sync::OnceLock<std::collections::HashSet<&'static str>> = std::sync::OnceLock::new();
    let listed = LISTED
        .get_or_init(|| [CAT_COMPRESSED, CAT_DOCUMENTS, CAT_IMAGES, CAT_MUSIC, CAT_PROGRAMS, CAT_VIDEO].iter().flat_map(|l| l.split(' ')).collect());
    if listed.contains(ext) {
        return None;
    }
    gdm_core::name::builtin_category(ext)
}

/// the types the built-in table knows beyond the folders' own lists, by folder id (Smart Folders "+ N more types")
pub fn known_types() -> std::collections::BTreeMap<&'static str, Vec<&'static str>> {
    let mut m = std::collections::BTreeMap::<&str, Vec<&str>>::new();
    for (e, _) in gdm_core::filetypes::EXT_CATEGORY {
        if let Some(c) = builtin_category(e) {
            m.entry(c).or_default().push(e);
        }
    }
    m
}

/// the defaults before 2026-11-14: a saved list still equal to one of these was never edited, so it gets the
/// new default (upgrade_defaults); an edited list is the user's and is left alone
const OLD_CATEGORIES: &[(&str, &str)] = &[
    ("compressed", "zip rar 7z arj gz bz2 xz tar tgz sit sitx sea ace lzh z"),
    ("documents", "pdf doc docx ppt pptx pps xls xlsx odt ods odp epub"),
    ("music", "mp3 wav wma mpa ram ra aac aif m4a ogg flac opus"),
    ("programs", "exe msi msu msix appx apk iso img bin"),
    ("video", "avi mpg mpe mpeg asf wmv mov qt rm rmvb mp4 m4v flv webm ogv mkv 3gp ts"),
];
const OLD_CATCH_EXTS: &str = "3gp 7z aac ace aif apk arj asf avi bin bz2 exe gz gzip img iso lzh m4a m4v mkv mov mp3 mp4 mpa mpe mpeg mpg msi msu ogg ogv pdf plj pps ppt qt ra rar rm rmvb sea sit sitx tar tif tiff wav wma wmv xz z zip";

fn same_set(list: &[String], words: &str) -> bool {
    let a: std::collections::BTreeSet<&str> = list.iter().map(String::as_str).collect();
    a == words.split(' ').collect()
}

/// lists still at an old default follow the new default; idempotent (runs at every start)
pub fn upgrade_defaults(s: &mut Settings) {
    if same_set(&s.catch_exts, OLD_CATCH_EXTS) {
        s.catch_exts = CATCH_EXTS.split(' ').map(String::from).collect();
    }
    // settings from before the "every file" policy: a list the user never changed follows the new default
    if !matches!(s.catch_mode.as_str(), "all" | "list") {
        s.catch_mode = if same_set(&s.catch_exts, CATCH_EXTS) { "all" } else { "list" }.into();
    }
    // the Images folder (2026-12-11) joins older settings once, taking only types no folder of the user lists
    if !s.categories.iter().any(|c| c.id == "images") && s.categories.len() < MAX_CATEGORIES {
        let mut img = default_categories().into_iter().find(|c| c.id == "images").unwrap_or_else(|| cat("images", "", "", "", ""));
        img.exts.retain(|e| !s.categories.iter().any(|c| c.exts.contains(e)));
        let at = s.categories.iter().position(|c| c.id == "documents").map_or(s.categories.len(), |i| i + 1);
        s.categories.insert(at, img);
    }
    let fresh = default_categories();
    for c in &mut s.categories {
        if OLD_CATEGORIES.iter().any(|(id, old)| *id == c.id && same_set(&c.exts, old)) {
            if let Some(f) = fresh.iter().find(|f| f.id == c.id) {
                c.exts = f.exts.clone();
            }
        }
    }
    // settings saved before 2026-12-11 turned general's "" sub into "download" (sanitize("")): files went to Downloads\download
    for c in s.categories.iter_mut().filter(|c| c.id == "general" && c.sub == "download") {
        c.sub.clear();
    }
    // a hand-edited or older settings file is repaired the same way a save is (general first, icons, one folder per type)
    let old = s.categories.clone();
    s.categories = check_categories(old.clone(), &old).unwrap_or_else(|_| default_categories());
}

/// what the browser hands to GDM (catch rules, §22): IDM's default "File Types" list (its R0* R1* RAR volumes
/// are covered by name::type_extension, which also brings .7z.001/.z01 volumes) plus the big downloads of
/// today. Conservative on purpose: nothing a browser shows inline (txt, csv, images, html) and no "ts" (also
/// TypeScript source); sorting-only types (key, pages...) stay out.
pub const CATCH_EXTS: &str = "3gp 7z aac ace aif apk arj asf avi bin bz2 exe gz gzip img iso lzh m4a m4v mkv mov mp3 mp4 mpa mpe mpeg mpg msi msu ogg ogv pdf plj pps ppt qt ra rar rm rmvb sea sit sitx tar tif tiff wav wma wmv xz z zip zst lz4 tgz txz tbz2 cab wim alz egg dmg pkg deb rpm appimage xapk apks apkm aab ipa msix msixbundle appx esd vhd vhdx vmdk qcow2 ova webm flv m2ts mts vob f4v flac opus ape m4b epub mobi azw3 djvu cbz cbr";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SiteAgent {
    pub host: String,
    pub ua: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct HostLimit {
    pub host: String,
    pub conns: usize,
}

/// proxy (§04 Proxy row, IDM Options > Proxy/Socks): none | system (Internet Options: manual, PAC, WPAD) | manual
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ProxySettings {
    pub mode: String,
    /// manual HTTP/HTTPS proxy host:port ("" = none)
    pub http: String,
    /// manual SOCKS5 host:port ("" = none)
    pub socks: String,
    pub bypass: Vec<String>,
    /// login to the proxy: none | basic (user here, password in Credential Manager "GDM/proxy") | windows (SSPI)
    pub auth: String,
    pub user: String,
    /// the proxy host:port the login belongs to: credentials (Basic or Windows SSPI) go to that proxy only,
    /// never to one a PAC/WPAD answer names (security review G7)
    pub auth_host: String,
}

impl Default for ProxySettings {
    fn default() -> Self {
        ProxySettings {
            mode: "none".into(),
            http: String::new(),
            socks: String::new(),
            bypass: vec!["<local>".into()],
            auth: "none".into(),
            user: String::new(),
            auth_host: String::new(),
        }
    }
}

/// a site grabber template of the user (IDM "Save current settings as a template"): the wizard without its start
/// page, folder and login
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct GrabTemplate {
    pub name: String,
    pub cfg: gdm_core::grab::Config,
    pub keep: bool,
    pub hide_dup: bool,
    pub start_now: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub lang: String,
    /// system | dark | light
    pub theme: String,
    pub onboarded: bool,
    pub download_dir: String,
    pub max_conns: usize,
    pub limit_on: bool,
    pub limit_kbps: u64,
    pub catch_enabled: bool,
    pub catch_exts: Vec<String>,
    /// all = every download that is a file (not a page); list = only the types in catch_exts (IDM's way).
    /// Missing in older settings ("" here), then set by upgrade_defaults
    #[serde(default)]
    pub catch_mode: String,
    pub catch_min_kb: u64,
    /// site patterns never caught (C-01); `*` wildcard
    pub catch_skip: Vec<String>,
    pub force_key: String,
    pub bypass_key: String,
    pub show_info: bool,
    /// the "Download video" button over a playing video on any page (owner 2026-12-14: IDM parity, on by default;
    /// a new name so installs that saved the old opt-in default `video_button: false` get it too)
    pub video_hover: bool,
    pub clipboard: bool,
    /// auto | notify | off (§07)
    pub update_mode: String,
    pub update_channel: String,
    pub silent: bool,
    pub autostart: bool,
    pub columns: Vec<String>,
    pub grab_templates: Vec<GrabTemplate>,
    pub categories: Vec<Category>,
    pub highest_seen: String,
    pub last_check: i64,
    pub update_failures: u32,
    pub queues: Vec<crate::queue::Queue>,
    /// "run a program when done" per queue id: written ONLY by the `hook_set` command (Q-01)
    pub hooks: HashMap<String, crate::hook::Hook>,
    /// download quota (F11): at most quota_mb every quota_hours in total (0 = none)
    pub quota_mb: u64,
    pub quota_hours: u32,
    /// L-02: connections across all downloads (default 48)
    pub total_conns: usize,
    /// per-server connection limits (IDM "Exceptions"): host pattern (`*.example.com`) -> connections
    pub host_limits: Vec<HostLimit>,
    pub proxy: ProxySettings,
    /// User-Agent for every download ("" = GDM's own) and per site (P1 #8)
    pub user_agent: String,
    pub site_agents: Vec<SiteAgent>,
    /// P1 #10: check `<file>.sha256` published next to a download (same origin)
    pub hash_sidecar: bool,
    /// site logins (P-01): address prefix + user; the password is in Credential Manager only
    pub site_logins: Vec<crate::creds::SiteLogin>,
    /// web servers the user allowed to get their Windows login (NTLM / Negotiate, IDM parity), as origins
    /// (`windows_origin`); set only by [Use my Windows login] on a row, removed in Settings › Site logins
    pub windows_logins: Vec<String>,
    /// sound per event (complete | failed | queue): "" = off, "system:<alias>" = built-in, else a WAV path
    pub sounds: HashMap<String, String>,
    /// v2 small windows: after [Download] the capture window becomes the progress view (off: it closes)
    pub show_progress: bool,
    /// IDM "Show minimized": the progress view starts minimized to the taskbar (the done view still comes up)
    pub progress_min: bool,
    /// v2 small windows: the "Download complete" view opens (off: the OS notification only)
    pub show_done: bool,
    /// IDM's drop target: a small always-on-top tile that takes links dragged from a browser (off by default)
    pub drop_target: bool,
    /// where the user left the tile (physical px); used only while it still fits on a screen
    pub drop_pos: Option<(i32, i32)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            lang: "km".into(),
            theme: "system".into(),
            onboarded: false,
            download_dir: downloads_dir().display().to_string(),
            max_conns: 8,
            limit_on: false,
            limit_kbps: 0,
            catch_enabled: true,
            catch_exts: CATCH_EXTS.split(' ').map(String::from).collect(),
            catch_mode: "all".into(),
            catch_min_kb: 1024,
            catch_skip: vec!["*.reddit.com/compression-dictionary*".into()],
            force_key: "ctrl".into(),
            bypass_key: "alt".into(),
            show_info: true,
            video_hover: true,
            clipboard: false,
            update_mode: "auto".into(),
            update_channel: "stable".into(),
            silent: false,
            // owner 2026-12-10: ready at once like IDM (a cold start measured ~4 s); in the tray, --background
            autostart: true,
            columns: ["name", "size", "status", "speed", "eta", "added"].map(String::from).to_vec(),
            grab_templates: vec![],
            categories: default_categories(),
            highest_seen: env!("CARGO_PKG_VERSION").into(),
            last_check: 0,
            update_failures: 0,
            queues: crate::queue::default_queues(),
            hooks: HashMap::new(),
            sounds: HashMap::new(),
            quota_mb: 0,
            quota_hours: 1,
            total_conns: gdm_core::TOTAL_CONNS,
            host_limits: vec![],
            site_logins: vec![],
            windows_logins: vec![],
            proxy: ProxySettings::default(),
            user_agent: String::new(),
            site_agents: vec![],
            hash_sidecar: true,
            show_progress: true,
            progress_min: false,
            show_done: true,
            drop_target: false,
            drop_pos: None,
        }
    }
}

/// the user's Downloads folder: Windows' Known Folder (it may have been moved to another drive), on Linux the
/// XDG download folder (user-dirs.dirs), else ~/Downloads
pub fn downloads_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(p) = crate::cli::known(&windows::Win32::UI::Shell::FOLDERID_Downloads) {
        return p;
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).filter(|p| p.is_absolute());
    #[cfg(all(unix, not(target_vendor = "apple")))]
    if let Some(p) = home.as_deref().and_then(xdg_download_dir) {
        return p;
    }
    home.or_else(|| std::env::current_dir().ok()).unwrap_or_default().join("Downloads")
}

/// XDG_DOWNLOAD_DIR from the environment or ~/.config/user-dirs.dirs (`XDG_DOWNLOAD_DIR="$HOME/Downloads"`)
#[cfg(all(unix, not(target_vendor = "apple")))]
fn xdg_download_dir(home: &Path) -> Option<PathBuf> {
    let from_file = || {
        let cfg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
        let text = std::fs::read_to_string(cfg.join("user-dirs.dirs")).ok()?;
        text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR=")).map(|v| v.trim().trim_matches('"').to_string())
    };
    let v = std::env::var("XDG_DOWNLOAD_DIR").ok().or_else(from_file)?;
    let p = match v.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(v),
    };
    (p.is_absolute() && p != home).then_some(p)
}

/// the folder a file goes to: a site pattern first (when the address is known), then a folder that lists its
/// type, then the built-in table's folder if the user still has it, else `general`
pub fn pick_category<'a>(cats: &'a [Category], name: &str, url: Option<&str>) -> &'a Category {
    let host = url.and_then(|u| url::Url::parse(u).ok()).and_then(|u| u.host_str().map(String::from));
    pick_category_kind(cats, &ext_of(name), host.as_deref())
}

/// pick_category from what it depends on: the site's host, then the user's folders, then the built-in table
pub fn pick_category_kind<'a>(cats: &'a [Category], e: &str, host: Option<&str>) -> &'a Category {
    let by_site = host.and_then(|h| cats.iter().find(|c| c.sites.iter().any(|p| gdm_core::host_match(p, h))));
    let builtin = || builtin_category(e).and_then(|id| cats.iter().find(|c| c.id == id));
    by_site.or_else(|| cats.iter().find(|c| !e.is_empty() && c.exts.iter().any(|x| x == e))).or_else(builtin).unwrap_or(&cats[0])
}

/// a folder that may not exist yet (created when the download starts) compares by its nearest existing parent,
/// so macOS /var vs /private/var (a symlink) or a junction still match
pub(crate) fn same_dir(a: &Path, b: &Path) -> bool {
    fn canon(p: &Path) -> PathBuf {
        p.ancestors()
            .find_map(|up| std::fs::canonicalize(up).ok().map(|c| c.join(p.strip_prefix(up).unwrap_or(Path::new("")))))
            .unwrap_or_else(|| p.to_path_buf())
    }
    canon(a) == canon(b)
}

/// the type a name sorts by (split volumes take their archive's type); danger uses name::dangerous
pub fn ext_of(name: &str) -> String {
    gdm_core::name::type_extension(name)
}

/// the per-user data folder (db, settings, backups): %LOCALAPPDATA%\<identifier>, the folder the NSIS
/// uninstaller's "delete the application data" box removes (T-03: the user chooses; downloads stay)
pub fn data_dir() -> PathBuf {
    // a debug build (`pnpm tauri dev`) never opens the installed GDM's downloads (same suffix as run())
    const ID: &str = if cfg!(debug_assertions) { "GoldenIQ.GalaxyDownloadManager.dev" } else { "GoldenIQ.GalaxyDownloadManager" };
    if let Some(d) = std::env::var_os("GDM_DATA") {
        return PathBuf::from(d);
    }
    // never the shared temp folder: on Linux /tmp is shared by every user, who could plant settings (hooks)
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_vendor = "apple")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"));
    #[cfg(all(unix, not(target_vendor = "apple")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")));
    base.unwrap_or_else(|| PathBuf::from(".")).join(ID)
}

/// macOS / Linux: the data folder is created 0700 and must belong to this user (settings hold hooks that run
/// programs); a folder someone else made is refused, never used
#[cfg(unix)]
pub fn private_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| e.to_string())?;
    let m = std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
        return Err(format!("{} is not a folder of this user", dir.display()));
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Serialize, Clone, Debug)]
pub struct Toast {
    pub n: u64,
    /// complete | unprotected | blocked | failed | info
    pub kind: String,
    pub id: String,
    pub name: String,
    pub dangerous: bool,
}

struct RunCtl {
    handle: tauri::async_runtime::JoinHandle<()>,
    live: Arc<Live>,
    job_limit: Arc<limiter::Bucket>,
    speed: f64,
    last: (Instant, u64),
}

#[derive(Serialize, Clone, Debug)]
pub struct LiveView {
    pub id: String,
    pub done: u64,
    pub total: u64,
    pub speed: f64,
    pub conns: usize,
    pub segs: Vec<[u64; 3]>,
    pub resumable: bool,
    /// a live stream is being recorded: pausing it stops and saves
    pub rec: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct RowView {
    #[serde(flatten)]
    pub row: gdm_core::store::Row,
    pub category: String,
    pub dangerous: bool,
    pub ext: String,
}

/// rows a bulk action applies to (Ctrl+A on a million rows is a query, not a million ids)
#[derive(Deserialize, Clone, Debug)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Sel {
    Ids { ids: Vec<String> },
    All { lq: ListQ, except: Vec<String> },
}

pub struct App {
    pub engine: Arc<Engine>,
    pub data: PathBuf,
    pub settings: Mutex<Settings>,
    runs: Mutex<HashMap<String, RunCtl>>,
    pub rev: AtomicU64,
    pub pending: Mutex<Vec<String>>,
    toasts: Mutex<VecDeque<Toast>>,
    toast_n: AtomicU64,
    pub browsers_seen: Mutex<HashMap<String, i64>>,
    handoffs: Mutex<VecDeque<Instant>>,
    /// handoff id -> job id (B-05: the browser finished first => drop our copy)
    pub handoff_jobs: Mutex<HashMap<String, (String, Instant)>>,
    pub banner: Mutex<Option<String>>,
    pub notify: Mutex<Option<Notify>>,
    pub qstate: Mutex<HashMap<String, crate::queue::QState>>,
    /// a finish action is being carried out: nothing new starts (Q-02)
    pub finishing: std::sync::atomic::AtomicBool,
    pub power: Mutex<crate::queue::Power>,
    /// Q-02 countdown before a power action (60 s; tests shorten it)
    pub countdown_ms: AtomicU64,
    /// first wait before a queue retries a failed file (30 s, then x4, x20; tests shorten it)
    pub retry_ms: AtomicU64,
    /// queue speed buckets (queue id -> bucket)
    pub qbuckets: Mutex<HashMap<String, Arc<limiter::Bucket>>>,
    /// jobs whose 401 already led to one Digest attempt
    /// (with the bytes it had then: after more progress a new 401 means the nonce expired, and it may try again)
    pub digest_tried: Mutex<HashMap<String, u64>>,
    /// smart folders deleted this session: Undo gets its folder back from here, never from the page
    gone_cats: Mutex<Vec<Category>>,
    /// parsed import waiting for the user's [Add] after the preview (I-03)
    pub import_pending: Mutex<Option<ImportPending>>,
    /// CLI /q: exit GDM after these downloads succeed
    pub quit_after: Mutex<std::collections::HashSet<String>>,
    /// IDM "Options on completion": what this PC does when a download is done (job id -> exit | sleep | hibernate |
    /// shutdown), for this run of GDM only
    pub after: Mutex<HashMap<String, String>>,
    /// the action of a download that is done: it waits until nothing downloads, then counts down
    pub after_due: Mutex<Option<String>>,
    pub quota: Mutex<crate::quota::QuotaState>,
    /// refresh candidates waiting for the user's confirmation (F06)
    pub refresh: Mutex<HashMap<String, crate::refresh::Candidate>>,
    /// yt-dlp results waiting for the user's quality choice (F07)
    pub media: Mutex<HashMap<String, crate::media::Pending>>,
    /// job id -> the folder the native picker gave its download window (IDM "Remember last save path":
    /// only this path, never one the page sends, becomes a smart folder's folder)
    pub picked: Mutex<HashMap<String, PathBuf>>,
    /// read-only connection for the list (ui_store)
    ui: Mutex<Option<Store>>,
    /// the smart folders the stored `cat` column was last worked out with
    cats_applied: Mutex<Option<Vec<Category>>>,
    /// sidebar numbers and the list revision they belong to
    counts: Mutex<Option<(u64, Counts)>>,
    filling: std::sync::atomic::AtomicBool,
    /// the store's background integrity check (gdm_core::store::CHECK_FAILED = show the banner)
    pub check: Arc<std::sync::atomic::AtomicU8>,
}

pub type ImportPending = (Vec<crate::import::Item>, Option<serde_json::Value>);

pub type Notify = Arc<dyn Fn(&Toast) + Send + Sync>;

pub const HANDOFFS_PER_MIN: usize = 30;

impl App {
    pub fn open(data: &Path) -> Result<Arc<App>, String> {
        std::fs::create_dir_all(data).map_err(|e| e.to_string())?;
        let sp = data.join("settings.json");
        let mut settings: Settings = match std::fs::read(&sp) {
            Err(_) => Settings::default(),
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                // a damaged settings file is kept for the user, never silently overwritten (UX rule 2)
                let _ = std::fs::rename(&sp, data.join(format!("settings.json.bad-{}", gdm_core::store::now())));
                Settings::default()
            }),
        };
        upgrade_defaults(&mut settings);
        let engine = Engine::open(&data.join("gdm.db"), gdm_core::seg::Config { cap: settings.max_conns.clamp(1, 32), ..Default::default() })
            .map_err(|e| e.to_string())?;
        let banner = engine
            .report
            .restored_from
            .as_ref()
            .map(|p| format!("restored:{}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        let banner = banner.or(engine.report.read_only.then(|| "readonly".to_string()));
        let engine_check = lock(&engine.store).check.clone();
        let app = Arc::new(App {
            engine: Arc::new(engine),
            data: data.to_path_buf(),
            settings: Mutex::new(settings),
            runs: Default::default(),
            rev: AtomicU64::new(1),
            pending: Default::default(),
            toasts: Default::default(),
            toast_n: AtomicU64::new(0),
            browsers_seen: Mutex::new(
                std::fs::read(data.join("browsers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
            ),
            handoffs: Default::default(),
            handoff_jobs: Default::default(),
            banner: Mutex::new(banner),
            notify: Mutex::new(None),
            qstate: Default::default(),
            finishing: Default::default(),
            power: Mutex::new(crate::queue::real_power()),
            countdown_ms: AtomicU64::new(crate::queue::COUNTDOWN.as_millis() as u64),
            retry_ms: AtomicU64::new(30_000),
            qbuckets: Default::default(),
            digest_tried: Default::default(),
            gone_cats: Default::default(),
            import_pending: Default::default(),
            quit_after: Default::default(),
            after: Default::default(),
            after_due: Default::default(),
            quota: Default::default(),
            refresh: Default::default(),
            media: Default::default(),
            picked: Default::default(),
            ui: Default::default(),
            cats_applied: Default::default(),
            counts: Default::default(),
            filling: Default::default(),
            check: engine_check,
        });
        app.apply_limit();
        // the smart folder of every row (once after the v6 migration: 1M rows take seconds, off the start path)
        let a = app.clone();
        std::thread::spawn(move || a.fill_cats(usize::MAX));
        if app.engine.report.restored_from.is_some() || app.engine.report.quarantined.is_some() {
            // a backup older than the newest folders lists only some of them: the .part files in the download and
            // category folders come back too
            let cats = lock(&app.settings).categories.clone();
            let mut dirs = vec![PathBuf::from(&lock(&app.settings).download_dir)];
            dirs.extend(cats.iter().map(|c| app.category_dir(c)));
            let _ = app.engine.recover_sidecars(&dirs);
        }
        Ok(app)
    }

    pub fn save_settings(&self) -> Result<(), String> {
        // one writer at a time (the drop target's move, the update timer, commands): two writing the same .tmp at
        // once could leave a mixed file, set aside as .bad at the next start with every setting lost. The copy is
        // taken inside the lock, so the last writer stores the newest settings
        static SAVE: Mutex<()> = Mutex::new(());
        let _g = lock(&SAVE);
        let s = serde_json::to_vec_pretty(&*lock(&self.settings)).map_err(|e| e.to_string())?;
        let tmp = self.data.join("settings.json.tmp");
        std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.data.join("settings.json")).map_err(|e| e.to_string())
    }

    /// settings_set: merge a partial settings object into a validated copy (not applied yet). Paths, hooks
    /// (Q-01) and updater state are never taken from the patch.
    pub fn merge_settings(&self, patch: serde_json::Value) -> Result<Settings, String> {
        let serde_json::Value::Object(p) = patch else { return Err("bad".into()) };
        let mut cur = serde_json::to_value(&*lock(&self.settings)).map_err(|e| e.to_string())?;
        for (k, v) in p {
            // paths, hooks (Q-01) and updater state are never set through this command
            if matches!(k.as_str(), "download_dir" | "highest_seen" | "last_check" | "update_failures" | "hooks" | "site_logins" | "windows_logins") {
                continue;
            }
            cur[k] = v;
        }
        let mut s: Settings = serde_json::from_value(cur).map_err(|e| e.to_string())?;
        s.max_conns = s.max_conns.clamp(1, 32);
        {
            let old = lock(&self.settings);
            if !matches!(s.catch_mode.as_str(), "all" | "list") {
                s.catch_mode = old.catch_mode.clone();
            }
            s.hooks = old.hooks.clone();
            let mut gone = lock(&self.gone_cats);
            let mut known = old.categories.clone();
            known.extend(gone.iter().filter(|g| s.categories.iter().any(|c| c.id == g.id && c.dir == g.dir && c.sub == g.sub)).cloned());
            s.categories = check_categories(std::mem::take(&mut s.categories), &known)?;
            let left: Vec<Category> = old.categories.iter().filter(|o| !s.categories.iter().any(|c| c.id == o.id)).cloned().collect();
            gone.retain(|g| !left.iter().any(|l| l.id == g.id));
            gone.extend(left);
            let extra = gone.len().saturating_sub(MAX_CATEGORIES);
            gone.drain(..extra);
            drop(gone);
            s.user_agent = s.user_agent.chars().filter(|c| !c.is_control()).take(512).collect();
            s.site_agents.retain(|a| !a.host.trim().is_empty() && !a.ua.chars().any(|c| c.is_control()) && a.ua.len() <= 512);
            for g in &mut s.grab_templates {
                g.name = g.name.chars().filter(|c| !c.is_control()).take(60).collect::<String>().trim().to_string();
                g.cfg.start.clear();
                g.cfg.replace = false; // asked for each time: a template never brings it to another site unseen
            }
            let mut names = std::collections::HashSet::new();
            s.grab_templates.retain(|g| !g.name.is_empty() && names.insert(g.name.to_lowercase()));
            s.grab_templates.truncate(50);
            s.site_logins = old.site_logins.clone();
            s.windows_logins = old.windows_logins.clone();
            // a sound is off, a built-in one, or the WAV already picked in the file dialog (never a path from the UI)
            for (ev, v) in s.sounds.iter_mut() {
                let keep = v.is_empty() || v.strip_prefix("system:").is_some_and(|a| crate::os::SYSTEM_SOUNDS.contains(&a));
                if !keep && old.sounds.get(ev) != Some(v) {
                    *v = old.sounds.get(ev).cloned().unwrap_or_default();
                }
            }
            s.sounds.retain(|k, _| matches!(k.as_str(), "complete" | "failed" | "queue" | "qstart" | "qstop"));
            // queues: the two built-in ones always exist; ids are kept; user queues get q-<n>
            let mut seen = std::collections::HashSet::new();
            s.queues.retain(|q| seen.insert(q.id.clone()) && crate::queue::valid_id(&q.id));
            for d in crate::queue::default_queues() {
                if !s.queues.iter().any(|q| q.id == d.id) {
                    s.queues.push(d);
                }
            }
            for q in &mut s.queues {
                q.max_active = q.max_active.clamp(1, 32);
                q.retries = q.retries.min(1000);
                q.name = q.name.chars().filter(|c| !c.is_control()).take(64).collect();
                if q.id == "main" {
                    q.sync = false;
                }
                if q.id == "sync" {
                    q.sync = true;
                }
                if !matches!(q.on_done.as_str(), "none" | "exit" | "sleep" | "hibernate" | "shutdown") {
                    q.on_done = "none".into();
                }
            }
        }
        Ok(s)
    }

    pub fn apply_limit(&self) {
        let s = lock(&self.settings);
        self.engine.global.set_rate(if s.limit_on { s.limit_kbps * 1024 } else { 0 });
        crate::proxy::apply(&s.proxy);
        let prof: Vec<(String, usize)> =
            s.host_limits.iter().filter(|h| !h.host.trim().is_empty()).map(|h| (h.host.trim().to_string(), h.conns.clamp(1, 32))).collect();
        {
            let mut c = self.engine.conns.lock().unwrap_or_else(|p| p.into_inner());
            c.set(s.total_conns, prof);
            c.user_agent = s.user_agent.clone();
            c.site_agents = s.site_agents.iter().map(|a| (a.host.trim().to_string(), a.ua.clone())).collect();
        }
        self.engine.hash_sidecar.store(s.hash_sidecar, Ordering::Relaxed);
        let mut b = lock(&self.qbuckets);
        for q in &s.queues {
            b.entry(q.id.clone()).or_insert_with(|| limiter::Bucket::new(0)).set_rate(q.speed_kbps * 1024);
        }
    }

    /// a browser's extension said hello; a new one is written to browsers.json so Settings › Browsers is right
    /// after a restart (at most 16 names: the name comes from the extension)
    pub fn browser_seen(&self, browser: String) {
        let mut m = lock(&self.browsers_seen);
        if m.insert(browser, gdm_core::store::now()).is_none() && m.len() <= 16 {
            let _ = std::fs::write(self.data.join("browsers.json"), serde_json::to_vec(&*m).unwrap_or_default());
        }
    }

    pub fn bump(&self) {
        self.rev.fetch_add(1, Ordering::Relaxed);
    }

    pub fn category_for(&self, name: &str) -> Category {
        pick_category(&lock(&self.settings).categories, name, None).clone()
    }

    /// the smart folder a download goes to by itself: a site pattern decides first (P1 #19), then the file type
    pub fn category_for_url(&self, name: &str, url: &str) -> Category {
        pick_category(&lock(&self.settings).categories, name, Some(url)).clone()
    }

    pub fn category_dir(&self, c: &Category) -> PathBuf {
        if !c.dir.is_empty() {
            return PathBuf::from(&c.dir); // remembered folder (picked in the native dialog)
        }
        let base = PathBuf::from(&lock(&self.settings).download_dir);
        if c.sub.is_empty() {
            base
        } else {
            base.join(&c.sub)
        }
    }

    /// list rows as the window shows them. The smart folder is worked out from the current settings (a page is
    /// at most 1 000 rows); the stored `cat` only serves the filters and counts
    pub fn view_rows(&self, rows: Vec<Row>) -> Vec<RowView> {
        let cats = lock(&self.settings).categories.clone();
        rows.into_iter()
            .map(|row| {
                let category = pick_category(&cats, &row.name, Some(&row.url)).id.clone();
                RowView { category, dangerous: gdm_core::name::dangerous(&row.name), ext: ext_of(&row.name), row }
            })
            .collect()
    }

    /// on the main connection: the read-only one may be busy with a long search, and tick runs on the main thread
    pub fn rows_by_id(&self, ids: &[String]) -> Result<Vec<RowView>, String> {
        let rows = lock(&self.engine.store).rows(ids)?;
        Ok(self.view_rows(rows))
    }

    /// through the read-only connection: paging and counting never wait for (or hold up) the engine's writes (WAL)
    pub fn with_ui<T>(&self, f: impl FnOnce(&Store) -> Result<T, String>) -> Result<T, String> {
        let mut g = lock(&self.ui);
        if g.is_none() {
            *g = Some(lock(&self.engine.store).reader()?);
        }
        f(g.as_ref().expect("opened above"))
    }

    /// store the smart folder of rows that have none yet (new jobs, a new name or address), at most `max` rows,
    /// then, when the smart folders changed, move the rows whose (type, site) now belongs elsewhere. Returns
    /// whether anything changed.
    pub fn fill_cats(&self, max: usize) -> Result<bool, String> {
        // one fill at a time: a page request during the big first fill does not wait for it
        if self.filling.swap(true, Ordering::SeqCst) {
            return Ok(false);
        }
        let r = self.fill_cats_now(max);
        self.filling.store(false, Ordering::SeqCst);
        r
    }

    fn fill_cat_batches(&self, cats: &[Category], left: &mut usize, changed: &mut bool, bulk: bool) -> Result<(), String> {
        while *left > 0 {
            let todo = lock(&self.engine.store).uncategorized((*left).min(500))?;
            if todo.is_empty() {
                break;
            }
            *left = left.saturating_sub(todo.len());
            let v: Vec<_> = todo
                .into_iter()
                .map(|(rowid, name, url)| {
                    let host = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(String::from));
                    (rowid, ext_of(&name), host, pick_category(cats, &name, Some(&url)).id.clone())
                })
                .collect();
            lock(&self.engine.store).set_cats(&v)?;
            *changed = true;
            if bulk {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(())
    }

    fn fill_cats_now(&self, max: usize) -> Result<bool, String> {
        let cats = lock(&self.settings).categories.clone();
        let mut changed = false;
        let mut left = max;
        // the first fill after the v6 migration (every row): the sort indexes are built after it, not kept up to date
        let bulk = max > 50_000 && lock(&self.engine.store).uncategorized_over(50_000)?;
        if bulk {
            lock(&self.engine.store).cat_indexes(false)?;
        }
        let filled = self.fill_cat_batches(&cats, &mut left, &mut changed, bulk);
        // the sort indexes come back even when a batch failed, or every later list stays slow
        if max > 50_000 {
            lock(&self.engine.store).cat_indexes(true)?;
        }
        filled?;
        if *lock(&self.cats_applied) != Some(cats.clone()) {
            let kinds = lock(&self.engine.store).kinds()?;
            let v: Vec<_> = kinds
                .into_iter()
                .map(|(ext, host)| {
                    let id = pick_category_kind(&cats, &ext, host.as_deref()).id.clone();
                    (ext, host, id)
                })
                .collect();
            changed |= lock(&self.engine.store).recat(&v)? > 0;
            *lock(&self.cats_applied) = Some(cats);
        }
        if changed {
            self.bump();
        }
        Ok(changed)
    }

    /// the sidebar numbers, computed again only when the list changed
    pub fn counts(&self) -> Result<Counts, String> {
        let rev = self.rev.load(Ordering::Relaxed);
        if let Some((r, c)) = lock(&self.counts).as_ref() {
            if *r == rev {
                return Ok(c.clone());
            }
        }
        let c = self.with_ui(|s| s.counts())?;
        *lock(&self.counts) = Some((rev, c.clone()));
        Ok(c)
    }

    /// how many rows a list view holds (the sidebar numbers answer it when there is no search)
    pub fn count(&self, lq: &ListQ) -> Result<u64, String> {
        if lq.q.as_deref().is_none_or(|q| q.trim().is_empty()) {
            let c = self.counts()?;
            match lq.view.as_str() {
                "all" | "" => return Ok(c.all),
                "unfinished" => return Ok(c.unfinished),
                "done" => return Ok(c.done),
                v if v.starts_with("cat:") => return Ok(c.cats.get(&v[4..]).copied().unwrap_or(0)),
                _ => {}
            }
        }
        self.with_ui(|s| s.count(lq))
    }

    /// (id, state) of a selection: the ids picked, or every row of a list view but the ones Ctrl+clicked off
    pub fn sel_ids(&self, sel: &Sel) -> Result<Vec<(String, String)>, String> {
        match sel {
            Sel::Ids { ids } => Ok(lock(&self.engine.store).rows(ids)?.into_iter().map(|r| (r.id, r.state)).collect()),
            Sel::All { lq, except } => {
                let except: std::collections::HashSet<&String> = except.iter().collect();
                Ok(self.with_ui(|s| s.ids(lq, 0, -1))?.into_iter().filter(|(id, _)| !except.contains(id)).collect())
            }
        }
    }

    /// forget many finished jobs: one transaction per 2 000 rows, the lock let go in between (the engine keeps
    /// writing) and the list redrawn after each
    pub fn forget_finished(&self, ids: &[String]) -> Result<(), String> {
        for chunk in ids.chunks(2000) {
            lock(&self.engine.store).delete_jobs(chunk)?;
            self.bump();
        }
        Ok(())
    }

    pub fn live(&self) -> Vec<LiveView> {
        let mut runs = lock(&self.runs);
        runs.iter_mut()
            .map(|(id, c)| {
                let done = c.live.written.load(Ordering::Relaxed);
                let now = Instant::now();
                let dt = now.duration_since(c.last.0).as_secs_f64();
                if dt >= 0.25 {
                    // speed: EMA with a 5 s time constant (UX rule 5)
                    let inst = done.saturating_sub(c.last.1) as f64 / dt;
                    let a = 1.0 - (-dt / 5.0).exp();
                    c.speed = if c.speed == 0.0 { inst } else { c.speed + a * (inst - c.speed) };
                    c.last = (now, done);
                }
                LiveView {
                    id: id.clone(),
                    done,
                    total: c.live.total.load(Ordering::Relaxed),
                    speed: c.speed,
                    conns: c.live.conns.load(Ordering::Relaxed),
                    segs: lock(&c.live.segs).clone(),
                    resumable: c.live.ranged.load(Ordering::Relaxed),
                    rec: c.live.rec.load(Ordering::Relaxed),
                }
            })
            .collect()
    }

    pub fn running(&self) -> usize {
        lock(&self.runs).len()
    }

    pub fn is_running(&self, id: &str) -> bool {
        lock(&self.runs).contains_key(id)
    }

    pub fn start(self: &Arc<Self>, id: &str, decision: Unverified) {
        if self.finishing.load(Ordering::SeqCst) {
            return; // Q-02: a shutdown/sleep is being carried out
        }
        if !lock(&self.digest_tried).contains_key(id) {
            self.apply_login(id);
        }
        self.start_keep_auth(id, decision);
    }

    /// `start` without (re)applying the Basic site login (after a switch to Digest)
    pub fn start_keep_auth(self: &Arc<Self>, id: &str, decision: Unverified) {
        if self.finishing.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(j) = self.engine.job(id) {
            let _ = std::fs::create_dir_all(&j.dir); // a category folder is made when its first download starts
        }
        let queue = lock(&self.engine.store).queue_of(id);
        let qb = queue.and_then(|q| lock(&self.qbuckets).get(&q).cloned());
        let mut runs = lock(&self.runs);
        if runs.contains_key(id) {
            return;
        }
        let live = Arc::new(Live::default());
        let job_limit = limiter::Bucket::new(0);
        let limit = Arc::new(limiter::JobLimit { job: job_limit.clone(), queue: qb, global: self.engine.global.clone() });
        let (me, id2, l2) = (self.clone(), id.to_string(), live.clone());
        let handle = tauri::async_runtime::spawn(async move {
            let ftp = me.engine.job(&id2).is_ok_and(|j| crate::ftp::is_ftp(&j.url));
            let post = crate::post::is_post(&me.engine, &id2);
            let r = match crate::media::parts_of(&me.engine, &id2) {
                Some(parts) => me.media_run(&id2, &parts, Some(limit), l2).await,
                None if ftp => me.ftp_run(&id2, Some(limit), l2).await,
                None if post => me.post_run(&id2, Some(limit), l2).await,
                None => me.engine.run_live(&id2, decision, Some(limit), Some(l2)).await,
            };
            if r.is_ok() {
                // a grabber's saved pages wait for it from now on, before the job stops counting as running (the
                // queue's action when done flushes them first)
                crate::offline::job_done(&me, &id2);
            }
            lock(&me.runs).remove(&id2);
            if post && crate::post::refused(&id2) {
                // the browser kept the form's file: GDM never had it, so the row goes without a word
                let _ = me.remove(&id2, false).await;
                return;
            }
            me.finished(&id2, r);
        });
        runs.insert(id.to_string(), RunCtl { handle, live, job_limit, speed: 0.0, last: (Instant::now(), 0) });
        drop(runs);
        self.bump();
    }

    fn finished(self: &Arc<Self>, id: &str, r: Result<gdm_core::Outcome, Fail>) {
        self.bump();
        // a site login got 401 with Basic: if the server asks for Digest, or for a Windows login (NTLM / Negotiate,
        // a NAS with its own accounts), switch and try once more
        let j = self.engine.job(id).ok().filter(|_| matches!(r, Err(Fail::Auth)));
        if j.as_ref().is_some_and(|j| lock(&self.digest_tried).get(id).is_none_or(|had| j.done > *had)) {
            let login = j.as_ref().and_then(|j| crate::creds::matching(&lock(&self.settings).site_logins, &j.url).cloned());
            if let (Some(j), Some(l)) = (j.clone(), login) {
                lock(&self.digest_tried).insert(id.to_string(), j.done);
                let (me, id2) = (self.clone(), id.to_string());
                tauri::async_runtime::spawn(async move {
                    if let (Some(raw), Some((user, pass))) = (me.engine.auth_challenge(&id2).await, crate::creds::load(&l.id)) {
                        let switched = if gdm_core::winauth::offered(&raw).is_some() {
                            me.engine.set_windows(&id2, &j.url, Some((user, pass))).is_ok()
                        } else {
                            gdm_auth::parse_challenge(&raw).is_ok_and(|ch| me.engine.set_digest(&id2, &j.url, ch, &user, &pass).is_ok())
                        };
                        if switched {
                            me.start_keep_auth(&id2, Unverified::Ask);
                            return;
                        }
                    }
                    me.finished(&id2, Err(Fail::Auth)); // neither here: the login is wrong, and the user is told
                });
                return;
            }
        }
        // no site login, and the server asks for a Windows login it was not given: the row says so, with [Use my
        // Windows login] (a grant per server, never automatic: an NTLM answer can be relayed or cracked)
        if let Some(j) = j.filter(|j| {
            let s = lock(&self.settings);
            crate::creds::matching(&s.site_logins, &j.url).is_none() && !windows_origin(&j.url).is_some_and(|h| s.windows_logins.contains(&h))
        }) {
            let (me, id2) = (self.clone(), id.to_string());
            tauri::async_runtime::spawn(async move {
                if me.engine.auth_challenge(&id2).await.is_some_and(|raw| gdm_core::winauth::offered(&raw).is_some()) {
                    let still = me
                        .engine
                        .job(&id2)
                        .is_ok_and(|n| n.state == "paused" && n.error_code.as_deref().is_some_and(|c| c.starts_with("Auth")) && n.url == j.url);
                    if still {
                        let _ = lock(&me.engine.store).set_state(&id2, "paused", Some("Auth: windows-login"));
                        me.bump();
                    }
                }
            });
        }
        let queue = lock(&self.engine.store).queue_of(id);
        if let Some(q) = queue {
            let sync = self.queue_defs().iter().any(|d| d.id == q && d.sync);
            match &r {
                Ok(o) => {
                    let mut qs = lock(&self.qstate);
                    let s = qs.entry(q.clone()).or_default();
                    s.last_file = Some(o.path.clone());
                    s.completed += 1;
                    drop(qs);
                    if !sync {
                        let _ = lock(&self.engine.store).set_queue(&[id.to_string()], None);
                        // main queue: done files leave
                    }
                }
                Err(_) => {
                    let failed = self.engine.job(id).map(|j| j.state == "failed").unwrap_or(false);
                    if failed {
                        let n = lock(&self.engine.store).requeue_failed(id).unwrap_or(1);
                        let wait = crate::queue::retry_wait(n, self.retry_ms.load(Ordering::Relaxed));
                        lock(&self.qstate).entry(q.clone()).or_default().retry_at.insert(id.to_string(), Instant::now() + wait);
                    }
                }
            }
        }
        if r.is_ok() && lock(&self.quit_after).remove(id) && self.running() == 0 {
            crate::request_quit(); // CLI /q
        }
        if r.is_ok() {
            if let Some(what) = lock(&self.after).remove(id) {
                // queue_tick: once nothing downloads any more. Two downloads asked for different things: the one that
                // turns off more (a PC asked to shut down must not stay in sleep)
                let rank = |a: &str| crate::queue::ACTIONS.iter().position(|x| *x == a);
                let mut due = lock(&self.after_due);
                if due.as_deref().is_none_or(|d| rank(d) < rank(&what)) {
                    *due = Some(what);
                }
            }
        }
        // §04 "virus scan with your own scanner" (IDM Virus checking): the program set in Settings (hooks["scan"],
        // UI-only like Q-01) runs with {file} after every finished download
        if let Ok(o) = &r {
            let scan = lock(&self.settings).hooks.get("scan").cloned();
            if let Some(h) = scan {
                if let Err(e) = crate::hook::run(&h, &o.path) {
                    self.push_toast("error", id, &format!("scanner: {e}"));
                }
            }
        }
        match &r {
            Ok(_) => self.play("complete"),
            Err(Fail::Io(m)) if m.contains("already running") => {}
            Err(_) => self.play("failed"),
        }
        let toast = match &r {
            Ok(o) => Some((if o.protection == gdm_core::finalize::Protection::Protected { "complete" } else { "unprotected" }, o.name.clone())),
            Err(Fail::Blocked(_)) => self.engine.job(id).ok().map(|j| ("blocked", j.name)),
            Err(Fail::HashMismatch) => self.engine.job(id).ok().map(|j| ("failed", j.name)),
            // any other stop (disk full, gone, login, timeout...) is said too: with the window in the tray the user
            // would otherwise never learn that a long download stopped. A pause never reaches here (task aborted).
            Err(Fail::Io(m)) if m.contains("already running") => None,
            Err(Fail::NeedsDecision(_)) => None, // the row asks in place
            Err(_) => self.engine.job(id).ok().map(|j| ("error", j.name)),
        };
        lock(&self.pending).retain(|p| p != id || r.is_err());
        if let Some((kind, name)) = toast {
            self.push_toast(kind, id, &name);
        }
    }

    pub fn push_toast(&self, kind: &str, id: &str, name: &str) {
        let t = Toast {
            n: self.toast_n.fetch_add(1, Ordering::Relaxed) + 1,
            kind: kind.into(),
            id: id.into(),
            name: name.into(),
            dangerous: gdm_core::name::dangerous(name),
        };
        // silent mode (P1 #25) hides success only; a blocked file is always shown (plan-ux scenario 4)
        if lock(&self.settings).silent && (kind == "complete" || kind == "unprotected") {
            return;
        }
        // called outside the lock: it may open the done window, which waits for the main thread, while the main
        // thread (a sync command) waits for this lock to push its own toast
        let f = lock(&self.notify).clone();
        if let Some(f) = f {
            f(&t);
        }
        let mut q = lock(&self.toasts);
        q.push_back(t);
        while q.len() > 20 {
            q.pop_front();
        }
    }

    /// P-01: a site login for the job's address => Authorization for that origin (password from Credential
    /// Manager, held in memory for this run only)
    pub fn apply_login(&self, id: &str) {
        let Ok(j) = self.engine.job(id) else { return };
        // the job's own address decides; a final URL on another origin (redirect) gets no login (W-01)
        let url = j.url.clone();
        let same = |a: &str, b: &str| match (url::Url::parse(a), url::Url::parse(b)) {
            (Ok(x), Ok(y)) => gdm_core::net::origin(&x) == gdm_core::net::origin(&y),
            _ => false,
        };
        if j.final_url.as_deref().is_some_and(|f| !same(f, &url)) {
            return;
        }
        let l = crate::creds::matching(&lock(&self.settings).site_logins, &url).cloned();
        let login = l.and_then(|l| crate::creds::load(&l.id));
        if let Some((user, pass)) = &login {
            let _ = self.engine.set_authorization(id, &url, &crate::creds::basic(user, pass));
        }
        // the grant is read and used under one lock, as `windows_forget` takes it back: a start cannot undo a forget
        let s = lock(&self.settings);
        if windows_origin(&url).is_some_and(|h| s.windows_logins.contains(&h)) {
            // a server the user gave the Windows login: the site login's account when there is one, else theirs
            let _ = self.engine.set_windows(id, &url, login);
        } else {
            self.engine.clear_windows(Some(id), &url); // a grant taken back since the last start
        }
    }

    /// [Use my Windows login] on a row whose server asked for it: this server (host) gets it from now on
    pub fn windows_allow(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let j = self.engine.job(id).map_err(|e| e.code())?;
        let host = windows_origin(&j.url).ok_or("bad-url")?;
        {
            let mut s = lock(&self.settings);
            if !s.windows_logins.contains(&host) {
                s.windows_logins.push(host);
            }
        }
        self.save_settings()?;
        self.engine.set_windows(id, &j.url, None).map_err(|e| e.code())?;
        self.start_keep_auth(id, Unverified::Ask);
        Ok(())
    }

    /// Settings › Site logins: a server no longer gets the Windows login, from the next request of its downloads
    pub fn windows_forget(&self, origin: &str) -> Result<(), String> {
        {
            let mut s = lock(&self.settings);
            s.windows_logins.retain(|h| h != origin);
            self.engine.clear_windows(None, origin);
        }
        self.save_settings()
    }

    /// add or replace the login for a prefix (the password goes to Credential Manager, never to settings)
    pub fn login_set(&self, prefix: &str, user: &str, password: &str) -> Result<crate::creds::SiteLogin, String> {
        let prefix = crate::creds::norm_prefix(prefix).ok_or("bad-url")?;
        if user.is_empty() || user.len() > 256 || user.contains(':') || user.chars().any(|c| c.is_control()) || password.len() > 1024 {
            return Err("bad-login".into());
        }
        let id = {
            let s = lock(&self.settings);
            s.site_logins.iter().find(|l| l.prefix == prefix).map(|l| l.id.clone()).unwrap_or_else(|| {
                let n = (1..).find(|n| !s.site_logins.iter().any(|l| l.id == format!("l-{n}"))).unwrap_or(1);
                format!("l-{n}")
            })
        };
        crate::creds::save(&id, user, password)?;
        let l = crate::creds::SiteLogin { id: id.clone(), prefix, user: user.to_string() };
        {
            let mut s = lock(&self.settings);
            s.site_logins.retain(|x| x.id != id);
            s.site_logins.push(l.clone());
        }
        lock(&self.digest_tried).clear(); // a corrected password is used at the next start, not after a restart
        self.save_settings()?;
        Ok(l)
    }

    pub fn login_delete(&self, id: &str) -> Result<(), String> {
        if !crate::creds::valid_id(id) {
            return Err("bad-id".into());
        }
        crate::creds::delete(id);
        lock(&self.settings).site_logins.retain(|l| l.id != id);
        self.save_settings()
    }

    pub fn play(&self, event: &str) {
        let snd = lock(&self.settings).sounds.get(event).cloned().unwrap_or_default();
        crate::os::play(&snd);
    }

    pub fn toasts_after(&self, n: u64) -> Vec<Toast> {
        lock(&self.toasts).iter().filter(|t| t.n > n).cloned().collect()
    }

    /// pause = cancel the run; the engine claims nothing past the last checkpoint (E-04)
    pub async fn pause(self: &Arc<Self>, id: &str) {
        let c = lock(&self.runs).remove(id);
        if let Some(c) = c {
            c.handle.abort();
            let _ = c.handle.await;
        }
        let _ = self.engine.stopped(id);
        self.bump();
    }

    /// a pause the user asked for (button, Pause all, tray, quit): marked "User" so a running queue does not start
    /// it again by itself; any start clears the mark. Queue stop, quota and update pauses stay plain.
    /// A live recording ends and is saved instead: what is on air meanwhile cannot be fetched later.
    pub async fn pause_user(self: &Arc<Self>, id: &str) {
        if let Some(c) = lock(&self.runs).get(id).filter(|c| c.live.rec.load(Ordering::Relaxed) && c.live.written.load(Ordering::Relaxed) > 0) {
            c.live.stop.store(true, Ordering::Relaxed);
            return;
        }
        self.pause_marked(id).await;
    }

    async fn pause_marked(self: &Arc<Self>, id: &str) {
        self.pause(id).await;
        if self.engine.job(id).is_ok_and(|j| j.state == "paused" && j.error_code.is_none()) {
            let _ = lock(&self.engine.store).set_state(id, "paused", Some("User"));
        }
    }

    /// [Resume all] and the restart after sleep: what the user (or nothing) paused, never a failed download
    pub fn resume_paused(self: &Arc<Self>) -> Result<(), String> {
        // the first term matches the partial index of unfinished rows (jobs_open): a million finished rows are not read
        let ids = lock(&self.engine.store)
            .ids_where("state NOT IN ('complete', 'unprotected') AND state = 'paused' AND (error_code IS NULL OR error_code = 'User')")?;
        for id in ids {
            self.start(&id, Unverified::Ask);
        }
        Ok(())
    }

    /// GDM closes: everything stops at once and stays "paused by the user", a recording too (Resume goes on)
    pub async fn pause_quit(self: &Arc<Self>) {
        let ids: Vec<String> = lock(&self.runs).keys().cloned().collect();
        for id in ids {
            self.pause_marked(&id).await;
        }
    }

    pub async fn pause_all(self: &Arc<Self>, user: bool) {
        let ids: Vec<String> = lock(&self.runs).keys().cloned().collect();
        for id in ids {
            if user {
                self.pause_user(&id).await;
            } else {
                self.pause(&id).await;
            }
        }
    }

    pub fn set_conns(&self, id: &str, n: usize) {
        if let Some(c) = lock(&self.runs).get(id) {
            c.live.want_conns.store(n.min(32), Ordering::Relaxed);
        }
    }

    pub fn set_job_limit(&self, id: &str, kbps: u64) {
        if let Some(c) = lock(&self.runs).get(id) {
            c.job_limit.set_rate(kbps * 1024);
        }
    }

    pub fn job_limit(&self, id: &str) -> u64 {
        lock(&self.runs).get(id).map_or(0, |c| c.job_limit.rate() / 1024)
    }

    pub async fn remove(self: &Arc<Self>, id: &str, delete_file: bool) -> Result<(), String> {
        self.pause(id).await;
        lock(&self.pending).retain(|p| p != id);
        crate::media::forget(&self.engine, id);
        crate::ftp::forget(&self.engine, id);
        crate::post::forget(&self.engine, id);
        lock(&self.after).remove(id);
        let r = self.engine.remove(id, delete_file).map_err(|e| e.code());
        self.bump();
        r
    }

    /// the newest job for this address that has not finished: a second click or copy of the same link must not
    /// make a second job (a finished one may be downloaded again)
    pub fn unfinished_job(&self, url: &str) -> Option<String> {
        self.unfinished_from(url, false)
    }

    /// `private`: among the downloads of private windows, or (false) among the others: they never share a session
    pub fn unfinished_from(&self, url: &str, private: bool) -> Option<String> {
        let u = url::Url::parse(url).ok()?.to_string();
        lock(&self.engine.store)
            .conn
            .query_row(
                // a form's download (POST) is never the same as a link to that address: two forms to one address
                // are two files, and a link must never be answered with a form that cannot be sent again
                "SELECT id FROM jobs WHERE url = ?1 AND state NOT IN ('complete', 'unprotected', 'blocked') AND flags & ?2 = 0
                   AND (flags & ?3 != 0) = ?4
                 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                (&u, gdm_core::store::POST_ONCE, gdm_core::store::PRIVATE, private),
                |r| r.get(0),
            )
            .ok()
    }

    /// the download came from a private window of the browser (marked as the row is made); unknown counts as private
    pub fn is_private(&self, id: &str) -> bool {
        let st = lock(&self.engine.store);
        st.conn.query_row("SELECT flags & ?2 != 0 FROM jobs WHERE id = ?1", (id, gdm_core::store::PRIVATE), |r| r.get(0)).unwrap_or(true)
    }

    /// add + start (the Download Info flow starts downloading while the dialog is open, like IDM; C-03). An
    /// unfinished job for the same address is returned instead of a second one.
    pub fn add_and_start(
        self: &Arc<Self>,
        nj_url: &str,
        name: Option<String>,
        referrer: Option<String>,
        creds: Vec<(String, String)>,
        typed: bool,
        start: bool,
    ) -> Result<String, String> {
        self.add_from(nj_url, name, referrer, creds, typed, start, false)
    }

    /// `add_and_start` for a link that may come from a private window
    #[allow(clippy::too_many_arguments)]
    pub fn add_from(
        self: &Arc<Self>,
        nj_url: &str,
        name: Option<String>,
        referrer: Option<String>,
        creds: Vec<(String, String)>,
        typed: bool,
        start: bool,
        private: bool,
    ) -> Result<String, String> {
        let u = url::Url::parse(nj_url).map_err(|_| "bad-url".to_string())?;
        if let Some(id) = self.unfinished_from(nj_url, private) {
            return Ok(id);
        }
        let guess = name.clone().unwrap_or_else(|| gdm_core::name::file_name(None, &u));
        let c = self.category_for_url(&guess, nj_url);
        let dir = self.category_dir(&c);
        // the engine checks the folder (no junction) and the free name now; a folder made only for this check goes
        // again until the download starts (a copied link must not leave empty category folders behind)
        let made = !dir.exists();
        std::fs::create_dir_all(&dir).map_err(|e| format!("dir: {e}"))?;
        let nj =
            NewJob { url: nj_url.into(), dir: dir.clone(), name, referrer, creds, cookies: Default::default(), sha256: None, typed, replace: false };
        let id = self.engine.add_with_flags(nj, if private { gdm_core::store::PRIVATE } else { 0 });
        if made && (!start || id.is_err()) {
            let _ = std::fs::remove_dir(&dir);
        }
        let id = id.map_err(|e| e.code())?;
        if start {
            self.start(&id, Unverified::Ask);
        } else {
            let _ = self.engine.stopped(&id);
        }
        self.bump();
        Ok(id)
    }

    /// import / batch / CLI lists: jobs go to their category folders, nothing starts by itself (I-03, I-04);
    /// all rows in one transaction
    pub fn add_items(&self, items: &[crate::import::Item], queue: Option<&str>) -> Result<Vec<String>, String> {
        let mut list = Vec::with_capacity(items.len());
        let mut dirs = std::collections::HashSet::new();
        for it in items {
            let u = url::Url::parse(&it.url).map_err(|_| "bad-url".to_string())?;
            let guess = it.name.clone().unwrap_or_else(|| gdm_core::name::file_name(None, &u));
            let dir = self.category_dir(&self.category_for_url(&guess, &it.url));
            if dirs.insert(dir.clone()) {
                std::fs::create_dir_all(&dir).map_err(|e| format!("dir: {e}"))?;
            }
            list.push(NewJob { url: it.url.clone(), dir, name: it.name.clone(), referrer: it.referrer.clone(), ..Default::default() });
        }
        let ids = self.engine.add_many(list, true).map_err(|e| e.code())?;
        {
            let st = lock(&self.engine.store);
            for (id, it) in ids.iter().zip(items) {
                if let Some(d) = &it.description {
                    let _ = st.set_description(id, Some(d));
                }
            }
        }
        if queue.is_some() {
            self.queue_put(&ids, queue)?;
        }
        self.bump();
        Ok(ids)
    }

    /// restore a settings backup (import): only low-risk keys; restored queues never shut down, wake the PC,
    /// run a hook or start by schedule until the user turns that on again (security review G7)
    pub fn restore_settings(&self, backup: serde_json::Value) -> Result<Settings, String> {
        const KEYS: &[&str] = &[
            "lang",
            "theme",
            "max_conns",
            "limit_on",
            "limit_kbps",
            "catch_exts",
            "catch_min_kb",
            "columns",
            "grab_templates",
            "categories",
            "show_info",
            "show_progress",
            "progress_min",
            "show_done",
            "force_key",
            "bypass_key",
            "queues",
        ];
        let serde_json::Value::Object(o) = backup else { return Err("bad".into()) };
        let patch: serde_json::Map<String, serde_json::Value> = o.into_iter().filter(|(k, _)| KEYS.contains(&k.as_str())).collect();
        let mut s = self.merge_settings(serde_json::Value::Object(patch))?;
        for q in &mut s.queues {
            q.on_done = "none".into();
            q.force = false;
            q.wake = false;
            q.run_hook = false;
            q.schedule.enabled = false;
        }
        Ok(s)
    }

    /// export JSON: the list + a settings backup without hooks, updater state or secrets (P-01)
    pub fn export_json(&self) -> Result<Vec<u8>, String> {
        let jobs = lock(&self.engine.store)
            .list(None, crate::import::MAX_ITEMS)?
            .into_iter()
            .map(|r| crate::import::Item { url: r.url, name: Some(r.name), referrer: None, description: r.description })
            .collect();
        let mut set = serde_json::to_value(&*lock(&self.settings)).map_err(|e| e.to_string())?;
        if let Some(o) = set.as_object_mut() {
            for k in ["hooks", "highest_seen", "last_check", "update_failures", "download_dir", "sounds", "site_logins", "windows_logins"] {
                o.remove(k);
            }
            // no folder paths in an export (PRIVACY.md): remembered category folders are dropped
            if let Some(cats) = o.get_mut("categories").and_then(|c| c.as_array_mut()) {
                for c in cats {
                    if let Some(c) = c.as_object_mut() {
                        c.remove("dir");
                    }
                }
            }
        }
        let e = crate::import::Export { gdm_export: 1, app_version: env!("CARGO_PKG_VERSION").into(), jobs, settings: Some(set) };
        serde_json::to_vec_pretty(&e).map_err(|e| e.to_string())
    }

    /// B-04: at most 30 handoffs a minute start by themselves; the rest wait in the Info dialog unstarted
    pub fn handoff_allowed(&self) -> bool {
        let mut q = lock(&self.handoffs);
        let now = Instant::now();
        while q.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60)) {
            q.pop_front();
        }
        q.push_back(now);
        q.len() <= HANDOFFS_PER_MIN
    }

    /// Download Info [Start] with possibly a new name or category: unchanged => keep downloading;
    /// changed => cancel the prepared job (its .part is deleted) and add it again under the new name/folder.
    /// A job that already finished keeps its file: a change is ignored (re-adding downloaded a second copy).
    /// `dir`: a folder for this job only (already checked by the caller), over the category's folder
    pub async fn info_confirm(
        self: &Arc<Self>,
        id: &str,
        name: Option<String>,
        category: Option<String>,
        later: bool,
        dir: Option<PathBuf>,
    ) -> Result<String, String> {
        lock(&self.pending).retain(|p| p != id);
        let j = self.engine.job(id).map_err(|e| e.code())?;
        let cats = lock(&self.settings).categories.clone();
        let name_changed = name.as_deref().is_some_and(|n| gdm_core::name::sanitize(n) != j.name);
        // the folder decides, not the id: a type just moved to the chosen folder ("Always put .x in ...") still moves the job
        let cat_changed = dir.is_none()
            && category.as_deref().and_then(|c| cats.iter().find(|x| x.id == c)).is_some_and(|c| !same_dir(&self.category_dir(c), &j.dir));
        let dir_changed = dir.as_ref().is_some_and(|d| !same_dir(d, &j.dir));
        let finished = matches!(j.state.as_str(), "complete" | "unprotected");
        let mut id = id.to_string();
        if (name_changed || cat_changed || dir_changed) && !finished {
            let new_name = name.unwrap_or(j.name.clone());
            let c = category.and_then(|c| cats.iter().find(|x| x.id == c).cloned()).unwrap_or_else(|| self.category_for_url(&new_name, &j.url));
            let dir = dir.unwrap_or_else(|| self.category_dir(&c));
            std::fs::create_dir_all(&dir).map_err(|e| format!("dir: {e}"))?;
            // its small window follows the new id; until then the tick's gc must not free it (the old row is gone)
            crate::popup::hold(&id);
            let old = id.clone();
            let added = self.relocate(&id, dir, new_name).await;
            crate::popup::rebind(&old, added.as_deref().unwrap_or(&old));
            id = added?;
            if !later {
                self.start(&id, Unverified::Ask);
            }
        } else if later {
            self.pause(&id).await;
        } else if !self.is_running(&id) && !matches!(j.state.as_str(), "complete" | "unprotected") {
            self.start(&id, Unverified::Ask);
        }
        self.bump();
        Ok(id)
    }

    /// [Cancel] in Download Info: stop and delete what was downloaded in advance
    pub async fn info_cancel(self: &Arc<Self>, id: &str) -> Result<(), String> {
        lock(&self.pending).retain(|p| p != id);
        let st = self.engine.job(id).map(|j| j.state).unwrap_or_default();
        if st == "complete" || st == "unprotected" {
            return Ok(()); // already finished while the dialog was open: keep the user's file
        }
        self.remove(id, false).await
    }

    /// something downloads or a queue is at work (also between two retries or sync rounds: that state is only in
    /// memory, so an update now would end the queue)
    pub fn busy(&self) -> bool {
        self.running() > 0 || lock(&self.qstate).values().any(|s| s.active || s.deadline.is_some())
    }

    /// the computer must stay awake: a download runs, or a queue waits for a retry (not for a sync round hours away)
    pub fn working(&self) -> bool {
        self.running() > 0 || lock(&self.qstate).values().any(|s| s.active && s.next_round.is_none())
    }

    /// stop every download for the updater, marked as interrupted: the new GDM goes on with them by itself
    pub async fn pause_for_update(self: &Arc<Self>) {
        let ids: Vec<String> = lock(&self.runs).keys().cloned().collect();
        self.pause_all(false).await;
        for id in ids {
            if self.engine.job(&id).is_ok_and(|j| j.state == "paused" && j.error_code.is_none()) {
                let _ = lock(&self.engine.store).set_state(&id, "downloading", None);
            }
        }
    }

    /// another folder or name for an unfinished job: a new row with its queue and description, and only then is the
    /// old one removed (a folder that is refused must not cost the user the download)
    pub async fn relocate(self: &Arc<Self>, id: &str, dir: PathBuf, name: String) -> Result<String, String> {
        let j = self.engine.job(id).map_err(|e| e.code())?;
        // the browser's cookie follows the job (read before a rename in place removes the old one); a login is
        // applied again by `start` (never copied)
        let (creds, cookies) = self.engine.carried(id, &j.url);
        let (queue, about) = {
            let s = lock(&self.engine.store);
            (s.queue_of(id), s.rows(&[id.to_string()])?.pop().and_then(|r| r.description))
        };
        // a form's row stays one (its flag set as the row is made): never fetched with a GET
        let post = crate::post::is_post(&self.engine, id);
        let private = self.is_private(id);
        // only the letter case changes: the old row holds that very name, so it goes first (the folder is known good)
        let after = lock(&self.after).remove(id);
        let in_place = same_dir(&dir, &j.dir) && name.to_lowercase() == j.name.to_lowercase();
        if in_place {
            self.remove(id, false).await?;
        }
        let flags = if post { gdm_core::store::POST_ONCE } else { 0 } | if private { gdm_core::store::PRIVATE } else { 0 };
        let nid = self
            .engine
            .add_with_flags(
                NewJob {
                    url: j.url,
                    dir,
                    name: Some(name),
                    referrer: j.referrer,
                    creds,
                    cookies,
                    sha256: j.sha256_expected,
                    typed: j.allow_private.is_some(),
                    replace: false,
                },
                flags,
            )
            .map_err(|e| e.code())?;
        {
            let mut s = lock(&self.engine.store);
            if queue.is_some() {
                s.set_queue(std::slice::from_ref(&nid), queue.as_deref())?;
            }
            if about.is_some() {
                s.set_description(&nid, about.as_deref())?;
            }
        }
        if let Some(what) = after {
            lock(&self.after).insert(nid.clone(), what);
        }
        if !in_place {
            self.remove(id, false).await?;
        }
        Ok(nid)
    }

    /// jobs a crash or an update interrupted resume by themselves (§07 Installing: resume after restart)
    pub fn resume_interrupted(self: &Arc<Self>) {
        let ids = lock(&self.engine.store).ids_where("state IN ('downloading', 'finalizing')").unwrap_or_default();
        for id in ids {
            self.start(&id, Unverified::Ask);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a folder that lists the type > the built-in table (if that folder still exists) > Other
    #[test]
    fn builtin_table_only_decides_what_no_folder_lists() {
        let id = |cats: &[Category], n: &str| pick_category(cats, n, None).id.clone();
        let mut cats = default_categories();
        assert_eq!(id(&cats, "photo.jp2"), "images", "not in any list: the table");
        assert_eq!(id(&cats, "Notebook.IPYNB"), "documents");
        assert_eq!(id(&cats, "install.ps1"), "programs");
        assert_eq!(id(&cats, "x.gguf"), "general", "unknown: Other");
        assert_eq!(id(&cats, "noext"), "general");
        cats.push(Category { id: "f-1".into(), exts: vec!["jp2".into()], ..cat("f-1", "Mine", "Mine", "Mine", "") });
        assert_eq!(id(&cats, "photo.jp2"), "f-1", "the user's folder wins");
        let s = Category { sites: vec!["*.example.com".into()], ..cat("f-2", "Site", "Site", "Site", "") };
        cats.push(s);
        assert_eq!(pick_category(&cats, "a.pdf", Some("https://dl.example.com/a.pdf")).id, "f-2", "a site rule wins over everything");
        cats.retain(|c| c.id != "images");
        assert_eq!(id(&cats, "photo.avif"), "general", "the table's folder was deleted: Other");
        cats.iter_mut().find(|c| c.id == "video").unwrap().exts.retain(|e| e != "mkv");
        assert_eq!(id(&cats, "film.mkv"), "general", "a type taken out of its folder goes to Other, not back by the table");
        let known = known_types();
        assert!(known.values().map(Vec::len).sum::<usize>() > 1800 && !known["images"].contains(&"png") && known["images"].contains(&"jp2"));
        assert!(!known.contains_key("general"));
    }

    /// Images joins old settings once, only with types no folder of the user lists; catch mode follows an unedited list
    #[test]
    fn images_and_catch_mode_migration() {
        let mut old: serde_json::Value = serde_json::to_value(Settings::default()).unwrap();
        let o = old.as_object_mut().unwrap();
        o.remove("catch_mode");
        let cats: Vec<Category> = {
            let mut c = default_categories();
            c.retain(|c| c.id != "images");
            c.push(Category { exts: vec!["png".into(), "psd".into()], ..cat("f-1", "Art", "Art", "Art", "") });
            c
        };
        o.insert("categories".into(), serde_json::to_value(&cats).unwrap());
        let mut s: Settings = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(s.catch_mode, "", "missing in an older file");
        upgrade_defaults(&mut s);
        assert_eq!(s.catch_mode, "all", "never changed the list: every file");
        let ids: Vec<&str> = s.categories.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(&ids[..4], ["general", "compressed", "documents", "images"]);
        let img = &s.categories[3].exts;
        assert!(img.contains(&"jpg".into()) && !img.contains(&"png".into()) && !img.contains(&"psd".into()), "the user's own folder keeps its types");
        assert_eq!(s.categories.iter().find(|c| c.id == "f-1").unwrap().exts, ["png", "psd"]);
        let mut again = s.clone();
        upgrade_defaults(&mut again);
        assert_eq!(again.categories, s.categories, "once");

        old["catch_exts"] = serde_json::json!(["zip", "exe"]);
        let mut s: Settings = serde_json::from_value(old).unwrap();
        upgrade_defaults(&mut s);
        assert_eq!(s.catch_mode, "list", "an edited list: the user keeps listed types only");
        assert_eq!(Settings::default().catch_mode, "all");
        assert!(Settings::default().categories.iter().any(|c| c.id == "images" && c.icon == "file-image"));
    }

    /// lists still at the old defaults get the new ones; a list the user edited is never touched; twice = once
    #[test]
    fn upgrade_defaults_only_touches_unedited_lists() {
        let mut s = Settings { catch_exts: OLD_CATCH_EXTS.split(' ').rev().map(String::from).collect(), ..Default::default() };
        for c in &mut s.categories {
            if let Some((_, old)) = OLD_CATEGORIES.iter().find(|(id, _)| *id == c.id) {
                c.exts = old.split(' ').map(String::from).collect();
            }
        }
        s.categories.iter_mut().find(|c| c.id == "music").unwrap().exts.push("xm".into()); // the user's edit
        upgrade_defaults(&mut s);
        let mut again = s.clone();
        upgrade_defaults(&mut again);
        assert!(s.catch_exts.iter().any(|e| e == "zst") && s.catch_exts.iter().any(|e| e == "dmg"), "old catch list upgraded");
        let ex = |id: &str| s.categories.iter().find(|c| c.id == id).unwrap().exts.clone();
        assert!(ex("compressed").contains(&"alz".to_string()) && ex("documents").contains(&"hwp".to_string()));
        assert!(!ex("music").contains(&"ape".to_string()) && ex("music").contains(&"xm".to_string()), "edited list kept");
        assert_eq!((&s.catch_exts, &s.categories), (&again.catch_exts, &again.categories), "idempotent");
        // sorting: the owner's archive, split volumes, a Korean document
        let a = |n: &str| ext_of(n);
        assert_eq!(
            (a("archive-2026-10-17T075353Z.tar.gz"), a("x.7z.001"), a("x.r00"), a("doc.hwp")),
            ("gz".into(), "7z".into(), "rar".into(), "hwp".into())
        );
        for n in ["archive.tar.gz", "x.7z.001", "x.r00", "x.part1.rar", "x.zst", "x.egg"] {
            let c = default_categories().into_iter().find(|c| c.exts.contains(&ext_of(n))).map(|c| c.id);
            assert_eq!(c.as_deref(), Some("compressed"), "{n}");
        }
        for e in CATCH_EXTS.split(' ') {
            assert!(
                default_categories().iter().any(|c| c.exts.iter().any(|x| x == e)) || ["plj", "tif", "tiff"].contains(&e),
                "caught but no category: {e}"
            );
        }
    }
    /// Smart Folders (contract §5): the save rules
    #[test]
    fn smart_folders_validation() {
        let old = default_categories();
        let ok = |c: Vec<Category>| check_categories(c, &old);
        let ids = |c: &[Category]| c.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
        // the defaults pass unchanged: no type in two folders, every icon known
        assert_eq!(ok(old.clone()).unwrap(), old);
        // duplicate or malformed ids are refused
        let mut dup = old.clone();
        dup.push(dup[1].clone());
        assert_eq!(ok(dup), Err("bad-id".into()));
        for bad in ["", "Video", "a b", "../x", &"x".repeat(33)] {
            let mut c = old.clone();
            c[2].id = bad.into();
            assert_eq!(ok(c), Err("bad-id".into()), "{bad:?}");
        }
        // general missing comes back first; general moved goes back first
        let r = ok(old[1..].to_vec()).unwrap();
        assert_eq!(r[0].id, "general");
        assert_eq!(r.len(), old.len());
        let mut moved = old.clone();
        moved.rotate_left(1);
        assert_eq!(ids(&ok(moved).unwrap()), ids(&old));
        // a type lives in one folder: the first wins; ".MKV" is "mkv"; junk and general's types are dropped
        let mut two = old.clone();
        two[0].exts = vec!["pdf".into()];
        two[4].exts.push(".MKV".into()); // programs, before video
        two[4].exts.push("a b".into());
        let r = ok(two).unwrap();
        assert!(r[0].exts.is_empty(), "nothing is added to Other");
        assert!(r[4].exts.contains(&"mkv".into()) && !r[4].exts.contains(&"a b".into()));
        assert!(!r[5].exts.contains(&"mkv".into()), "moved, not in two folders");
        // at most 64 folders
        let mut many = old.clone();
        for i in 0..(MAX_CATEGORIES + 1 - old.len()) {
            many.push(Category { id: format!("f-{i}"), ..cat("x", "x", "x", "", "") });
        }
        assert_eq!(ok(many.clone()), Err("too-many".into()));
        many.pop();
        assert_eq!(ok(many).unwrap().len(), MAX_CATEGORIES);
        // names 1..40 characters, no control characters
        for bad in ["", "   ", "a\nb", &"ក".repeat(41)] {
            let mut c = old.clone();
            c[3].name_km = bad.into();
            assert_eq!(ok(c), Err("bad-name".into()), "{bad:?}");
        }
        // a new folder: sub from its name, icon checked, folder path never from the patch; an old one keeps its path
        let mut olds = old.clone();
        olds[5].dir = r"D:\Films".into();
        let mut c = olds.clone();
        c[5].dir = String::new();
        c.push(Category {
            id: "lessons".into(),
            name_km: "មេរៀន".into(),
            name_en: "Lessons: week/1".into(),
            sub: "x".into(),
            dir: r"C:\Windows".into(),
            icon: "bomb".into(),
            ..cat("x", "x", "x", "", "srt")
        });
        let r = check_categories(c, &olds).unwrap();
        let n = r.last().unwrap();
        assert_eq!((n.sub.as_str(), n.dir.as_str(), n.icon.as_str()), ("Lessons  week 1", "", "folder"));
        assert_eq!(r[5].dir, r"D:\Films");
        assert_eq!(r[0].sub, "", "Other stays the download folder itself");
        // an old file without icons gets the default per id
        let v: Category =
            serde_json::from_value(serde_json::json!({"id": "music", "name_km": "a", "name_en": "a", "sub": "Music", "exts": []})).unwrap();
        assert_eq!(check_categories(vec![v], &[]).unwrap()[1].icon, "file-audio");
        // the auto pick: site first, then type, else Other
        let mut s = old.clone();
        s[1].sites = vec!["*.example.com".into()];
        assert_eq!(pick_category(&s, "a.mp4", Some("https://dl.example.com/a.mp4")).id, "compressed");
        assert_eq!(pick_category(&s, "a.mp4", Some("https://other.org/a.mp4")).id, "video");
        assert_eq!(pick_category(&s, "a.xyz", None).id, "general");
    }

    /// X-02: a made-up id resolves to nothing (commands look paths up by id, never take them from the UI)
    #[test]
    fn x02_fake_job_id_refused_and_settings_survive_damage() {
        let d = std::env::temp_dir().join(format!("gdm-app-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("settings.json"), b"{ not json").unwrap();
        let app = App::open(&d).unwrap();
        assert!(app.engine.job("../../Windows/System32/calc.exe").is_err());
        assert!(app.engine.remove("fake-id", true).is_err());
        assert_eq!(lock(&app.settings).lang, "km", "defaults: Khmer first");
        assert!(
            std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("settings.json.bad-")),
            "damaged settings kept"
        );
        assert_eq!(app.category_for("setup.EXE").id, "programs");
        assert_eq!(app.category_for("a.tar.gz").id, "compressed");
        assert_eq!(app.category_for("noext").id, "general");
        assert!(downloads_dir().is_absolute(), "never a relative Downloads folder");
        // defaults that touch privacy or interruption (J2.3, D5, §22): off / Khmer / automatic updates. Autostart
        // is on (owner 2026-12-10: IDM-like instant open; a cold start measured ~4 s), in the tray
        {
            let s = lock(&app.settings);
            assert!(s.video_hover && !s.clipboard && s.autostart && !s.silent && s.show_info && s.catch_enabled);
            assert!(s.show_progress && s.show_done, "v2 small windows on by default");
            assert_eq!(
                (s.update_mode.as_str(), s.max_conns, s.catch_min_kb, s.force_key.as_str(), s.bypass_key.as_str()),
                ("auto", 8, 1024, "ctrl", "alt")
            );
            assert_eq!(s.categories.len(), 7, "six of IDM plus Images");
        }
        // settings persist across a restart
        lock(&app.settings).lang = "en".into();
        lock(&app.settings).limit_kbps = 321;
        app.save_settings().unwrap();
        app.browser_seen("edge".into());
        // a restart: the old GDM is gone first. Its smart-folder fill thread (App::open) holds the App and its
        // database a while; reopened under it, the FTS table failed to connect (macos-15-intel, 2026-12-27)
        while std::sync::Arc::strong_count(&app) > 1 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(app);
        let again = App::open(&d).unwrap();
        assert!(lock(&again.browsers_seen).contains_key("edge"), "a browser that said hello is remembered");
        let s2 = lock(&again.settings).clone();
        assert_eq!((s2.lang.as_str(), s2.limit_kbps), ("en", 321));
        // Q-01: settings_set never sets a hook, a download path or a sound path
        let p = serde_json::json!({"hooks": {"main": {"program": r"C:\Windows\System32\cmd.exe", "args": ["/c", "calc"]}},
            "download_dir": r"C:\Windows", "sounds": {"complete": r"C:\x\evil.wav", "failed": "system:SystemHand", "queue": "system:SystemAsterisk"},
            "queues": [{"id": "../x", "on_done": "format c:"}, {"id": "main", "on_done": "rm"}]});
        let m = again.merge_settings(p).unwrap();
        assert!(m.hooks.is_empty());
        // the Windows login goes only to servers the user chose on a row: settings_set cannot add one
        let w = again.merge_settings(serde_json::json!({"windows_logins": ["evil.example"]})).unwrap();
        assert!(w.windows_logins.is_empty());
        assert_eq!(windows_origin("https://Share.Corp.Example:8443/a"), Some("https://share.corp.example:8443".into()));
        assert_eq!(windows_origin("https://share.corp.example:443/a"), Some("https://share.corp.example".into()));
        assert_ne!(windows_origin("http://share.corp.example/a"), windows_origin("https://share.corp.example/a"));
        assert_eq!(windows_origin("ftp://share.corp.example/a"), None);
        assert!(!again.merge_settings(serde_json::json!({"show_progress": false})).unwrap().show_progress);
        assert!(again.merge_settings(serde_json::json!({"progress_min": true})).unwrap().progress_min);
        assert_ne!(m.download_dir, r"C:\Windows");
        assert_eq!(m.sounds.get("complete").map(String::as_str), Some(""), "a WAV path from the UI is dropped");
        assert_eq!(m.sounds.get("failed").map(String::as_str), Some(""), "only the 3 built-in sounds");
        assert_eq!(m.sounds.get("queue").map(String::as_str), Some("system:SystemAsterisk"));
        assert_eq!(m.queues.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), vec!["main", "sync"]);
        assert_eq!(m.queues[0].on_done, "none");
        // a restored backup keeps only low-risk keys and disarms queue actions
        let b = serde_json::json!({"lang": "en", "autostart": false, "show_done": false, "clipboard": true, "update_mode": "off", "catch_skip": ["*"],
            "queues": [{"id": "main", "on_done": "shutdown", "force": true, "wake": true, "run_hook": true, "schedule": {"enabled": true, "start": "02:00", "days": 127}}]});
        let r = again.restore_settings(b).unwrap();
        assert_eq!(r.lang, "en");
        assert!(r.autostart && !r.clipboard && r.update_mode == "auto" && r.catch_skip.len() == 1 && !r.show_done);
        let q = &r.queues[0];
        assert!(q.on_done == "none" && !q.force && !q.wake && !q.run_hook && !q.schedule.enabled && q.schedule.start.as_deref() == Some("02:00"));
        drop(again);
        let _ = std::fs::remove_dir_all(&d);
    }
}
