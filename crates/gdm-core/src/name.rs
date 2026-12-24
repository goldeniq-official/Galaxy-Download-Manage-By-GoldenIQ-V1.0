// SPDX-License-Identifier: RPL-1.5
//! The one filename sanitizer (N-01, N-02, §13). Every name that reaches the filesystem goes through
//! `sanitize`; the result is a single path component. Creation inside the directory is done by handle
//! (`fsx::create_part`), so even a sanitizer bug cannot leave the directory.
use unicode_normalization::UnicodeNormalization;

const MAX_UTF16: usize = 200;
/// Linux/macOS name limit (ext4, APFS: 255 bytes): a Khmer character is 1 UTF-16 unit but 3 UTF-8 bytes, so
/// ~85 Khmer characters already failed with ENAMETOOLONG. Windows counts UTF-16 units only (a unit is at
/// most 3 UTF-8 bytes, so the Windows value never binds). The working names add up to 13 bytes (".part.gdm.tmp"
/// of the sidecar's atomic write): a 255-byte name could not create its .part (ENAMETOOLONG).
const MAX_BYTES: usize = if cfg!(unix) { 255 - ".part.gdm.tmp".len() } else { MAX_UTF16 * 3 };
const DANGEROUS: &[&str] = &[
    "exe",
    "msi",
    "msix",
    "appx",
    "bat",
    "cmd",
    "com",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "scr",
    "pif",
    "cpl",
    "lnk",
    "url",
    "reg",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "jar",
    "dll",
    "sys",
    "msc",
    "chm",
    "inf",
    "msp",
    "mst",
    "msixbundle",
    "appxbundle",
    "appinstaller",
    "application",
    "ps1xml",
    "psd1",
    "psc1",
    "ws",
    "wsc",
    "scf",
    "shb",
    "shs",
    "gadget",
    "xbap",
    "diagcab",
    "ocx",
    "drv",
];
/// what runs (or installs, or mounts something that runs) on a double-click on this system (P4)
#[cfg(target_vendor = "apple")]
const DANGEROUS_OS: &[&str] = &[
    "py",
    "pyw",
    "pyc",
    "pl",
    "rb",
    "jnlp",
    "afploc",
    "ftploc",
    "bash",
    "zsh",
    "csh",
    "ksh",
    "url",
    "app",
    "command",
    "tool",
    "terminal",
    "sh",
    "scpt",
    "scptd",
    "applescript",
    "workflow",
    "action",
    "pkg",
    "mpkg",
    "dmg",
    "webloc",
    "inetloc",
    "fileloc",
    "prefpane",
    "kext",
    "dylib",
    "osx",
];
#[cfg(all(unix, not(target_vendor = "apple")))]
const DANGEROUS_OS: &[&str] =
    &["desktop", "sh", "bash", "zsh", "ksh", "csh", "run", "bin", "appimage", "deb", "rpm", "snap", "flatpakref", "flatpak", "py", "pl", "rb", "so"];
#[cfg(windows)]
const DANGEROUS_OS: &[&str] = &[];

/// one safe Windows path component, never empty
pub fn sanitize(raw: &str) -> String {
    // last segment only (RFC 6266 §4.3): `/`, `\` and `:` (drive / ADS) are separators, never kept
    let last = raw.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let mut s: String = last
        .nfc()
        .filter(|c| {
            let u = *c as u32;
            !(c.is_control()
                || matches!(c, '*' | '?' | '"' | '<' | '>' | '|')
                || matches!(u, 0x202A..=0x202E | 0x2066..=0x2069 | 0x200E | 0x200F | 0x200B | 0xFEFF))
        })
        .collect();
    // Windows drops trailing dots and spaces ("." and ".." vanish here too)
    s = s.trim_start_matches(' ').trim_end_matches(['.', ' ']).to_string();
    while s.contains("..") {
        s = s.replace("..", ".");
    }
    if s.is_empty() {
        s = "download".into();
    }
    if reserved(&s) {
        s.insert(0, '_');
    }
    let mut s = truncate(s);
    // again on the cut name: a cut can leave a device name ("CON" + one huge cluster + ".txt" -> "CON.txt")
    if reserved(&s) {
        s.insert(0, '_');
    }
    // the engine's own working names (`x.part`, `x.part.gdm`, `.tmp`, `.probe`) are never a final name,
    // so no final file can ever collide with another job's working file
    let l = s.to_ascii_lowercase();
    if [".part", ".gdm", ".tmp", ".probe"].iter().any(|x| l.ends_with(x)) {
        s.push('_');
    }
    s
}

fn reserved(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    let mut c = stem.chars();
    let p: String = c.by_ref().take(3).collect();
    let d: Vec<char> = c.collect();
    (p == "COM" || p == "LPT") && d.len() == 1 && (d[0].is_ascii_digit() || "¹²³".contains(d[0]))
}

/// <= 200 UTF-16 units, extension kept, cut between whole letters as the reader sees them (N-06): an extended
/// grapheme cluster (a Khmer consonant with its vowel signs, an emoji with its modifiers), and a Khmer subscript
/// with the letter before it: UAX #29 puts COENG (U+17D2) in the first cluster and the subscript consonant in the
/// next, so a cut between them would leave a lone ្ at the end.
fn truncate(s: String) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if s.encode_utf16().count() <= MAX_UTF16 && s.len() <= MAX_BYTES {
        return s;
    }
    let ext = match ext_start(&s) {
        Some(i) if s.len() - i <= 16 => s[i..].to_string(),
        _ => String::new(),
    };
    let room = MAX_UTF16 - ext.encode_utf16().count();
    let room_bytes = MAX_BYTES.saturating_sub(ext.len());
    let mut out = String::new();
    let mut n = 0;
    let mut letters = s[..s.len() - ext.len()].graphemes(true);
    while let Some(g) = letters.next() {
        let mut l = g.to_string();
        while l.ends_with('\u{17D2}') {
            match letters.next() {
                Some(g) => l.push_str(g),
                None => break,
            }
        }
        let w = l.encode_utf16().count();
        if n + w > room || out.len() + l.len() > room_bytes {
            // no real letter is this long (hundreds of combining marks, a COENG chain): cut it by characters,
            // as before, so the name keeps what fits
            if w > 32 {
                for c in l.chars() {
                    if n + c.len_utf16() > room || out.len() + c.len_utf8() > room_bytes {
                        break;
                    }
                    n += c.len_utf16();
                    out.push(c);
                }
            }
            break;
        }
        n += w;
        out.push_str(&l);
    }
    let out = out.trim_end_matches(['.', ' ']).to_string();
    format!("{}{ext}", if out.is_empty() { "download" } else { &out })
}

/// the real (last) extension, lower case, "" when none
pub fn real_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => name[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// never auto-opened, labelled in the UI (N-02)
pub fn dangerous(name: &str) -> bool {
    let e = real_extension(name);
    DANGEROUS.contains(&e.as_str()) || DANGEROUS_OS.contains(&e.as_str())
}

/// "setup.exe", 1 -> "setup (1).exe"; "archive.tar.gz" -> "archive (1).tar.gz" (N-04, as Chrome and Firefox)
pub fn with_counter(name: &str, n: u32) -> String {
    match ext_start(name) {
        Some(i) => format!("{} ({n}){}", &name[..i], &name[i..]),
        None => format!("{name} ({n})"),
    }
}

/// compression suffixes that make one extension with a short part before them: Chromium's
/// kCommonDoubleExtensionSuffixes (base/files/file_path.cc) plus lz4 (".tar.lz4")
const DOUBLE_SUFFIXES: &[&str] = &["bz", "bz2", "gz", "lz", "lz4", "lzma", "lzo", "xz", "z", "zst"];

/// the byte index of the dot that starts the whole extension, None when there is none (or a dot file):
/// "a.zip" -> ".zip"; "a.tar.gz" -> ".tar.gz" (Chromium: a compression suffix after a 1-4 char part);
/// "a.7z.001" -> ".7z.001" (a split volume: 3 digits after a 1-4 char part); "a.part1.rar" -> ".part1.rar".
/// Names only: what a file IS (and whether it is dangerous) is never decided from this.
pub fn ext_start(name: &str) -> Option<usize> {
    let last = name.rfind('.').filter(|&i| i > 0 && i + 1 < name.len())?;
    let fin = name[last + 1..].to_ascii_lowercase();
    let Some(prev) = name[..last].rfind('.').filter(|&i| i > 0) else { return Some(last) };
    let mid = &name[prev + 1..last];
    let short = (1..=4).contains(&mid.len()) && mid.bytes().all(|b| b.is_ascii_alphanumeric());
    let double = short && DOUBLE_SUFFIXES.contains(&fin.as_str());
    let volume = short && fin.len() == 3 && fin.bytes().all(|b| b.is_ascii_digit());
    let rar_part = fin == "rar"
        && mid.len() <= 8
        && mid.to_ascii_lowercase().strip_prefix("part").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
    Some(if double || volume || rar_part { prev } else { last })
}

/// the type a name sorts and is caught by (categories, catch lists), lower case, "" when none: the last
/// extension, except split volumes, which take their archive's type: "a.7z.001" -> "7z", "a.r00"/"a.s01" ->
/// "rar", "a.z01" -> "zip". A routing hint only: `dangerous` keeps the real last extension.
pub fn type_extension(name: &str) -> String {
    let e = real_extension(name);
    let b = e.as_bytes();
    if b.len() == 3 && b[1].is_ascii_digit() && b[2].is_ascii_digit() {
        match b[0] {
            b'r' | b's' => return "rar".into(),
            b'z' => return "zip".into(),
            _ => {}
        }
    }
    if let Some(i) = ext_start(name) {
        let full = name[i + 1..].to_ascii_lowercase();
        if let Some((inner, vol)) = full.split_once('.') {
            if vol.len() == 3 && vol.bytes().all(|c| c.is_ascii_digit()) {
                return inner.to_string();
            }
        }
    }
    e
}

/// name from Content-Disposition (filename* per RFC 8187 first, then filename), else the URL's last path
/// segment; always sanitized
pub fn file_name(content_disposition: Option<&str>, url: &url::Url) -> String {
    if let Some(cd) = content_disposition {
        let params: Vec<(String, String)> = split_params(cd);
        let star = params.iter().find(|(k, _)| k == "filename*").and_then(|(_, v)| ext_value(v));
        let plain = params.iter().find(|(k, _)| k == "filename").map(|(_, v)| v.clone());
        if let Some(n) = star.or(plain).filter(|n| !n.trim().is_empty()) {
            return sanitize(&n);
        }
    }
    let seg = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    sanitize(&pct_decode(seg))
}

/// a server script's name says nothing of the file it answers with (download.php -> a zip); same list as the
/// extension's (extension/src/background.ts SCRIPT)
const SCRIPT_EXTS: &[&str] = &["php", "asp", "aspx", "ashx", "jsp", "cgi", "pl", "do", "action"];

/// the name a job named from its URL takes from the server once the first response is in: the
/// Content-Disposition name; else, as a browser does, the name of the address the redirects ended at, when the
/// address given says nothing of the file (no type, or a script's: sourceforge's ".../download") and that one
/// does; plus an extension from Content-Type when the name has none. None = keep the job's name (the user or
/// the browser chose it, or the server adds nothing).
pub fn server_name(job_name: &str, url: &url::Url, final_url: &url::Url, content_disposition: Option<&str>, content_type: &str) -> Option<String> {
    let base = file_name(None, url);
    if job_name != base && !(1..=100).any(|n| with_counter(&base, n) == job_name) {
        return None;
    }
    let says = |n: &str| ext_start(n).is_some() && !SCRIPT_EXTS.contains(&real_extension(n).as_str());
    let mut n = file_name(content_disposition, url);
    if n == base && !says(&base) {
        let f = file_name(None, final_url);
        if says(&f) {
            n = f;
        }
    }
    let n = with_mime_ext(n, content_type);
    (n != base).then_some(n)
}

/// types whose files always hold bytes no text has (no "bin", "ts", "doc", "xls", "com": text goes by those names
/// too; no "jar": Spring Boot's runnable ones start with a long shell script)
const NEVER_TEXT: &[&str] = &[
    "7z", "aac", "apk", "avi", "bz2", "cab", "dll", "dmg", "docx", "epub", "exe", "flac", "flv", "gif", "gz", "iso", "jpeg", "jpg", "m4a", "m4v",
    "mkv", "mov", "mp3", "mp4", "msi", "msix", "ogg", "opus", "pdf", "png", "pptx", "rar", "tar", "tgz", "wav", "webm", "webp", "wmv", "xlsx", "xz",
    "zip", "zst",
];

/// a server's words ("Not found", {"error":"link expired"}) or nothing at all under the name of a file that is
/// never text and never empty. A small PDF may be all plain letters: its first ones say what it is.
pub fn words_not_file(name: &str, body: &[u8]) -> bool {
    let ext = real_extension(name);
    let pdf = ext == "pdf" && body.windows(5).take(1024).any(|w| w == b"%PDF-");
    NEVER_TEXT.contains(&ext.as_str()) && (body.is_empty() || words(body)) && !pdf
}

/// how much of a file's start `words` needs: a program, archive, picture or video has a control byte long before
pub const WORDS: usize = 4096;

/// text and nothing else, in any 8-bit alphabet
pub fn words(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|b| *b >= b' ' || matches!(b, b'\t' | b'\r' | b'\n'))
}

/// a name with no extension takes one from its Content-Type (so it sorts and shows as what it is)
pub fn with_mime_ext(name: String, content_type: &str) -> String {
    match mime_ext(content_type) {
        Some(e) if ext_start(&name).is_none() => sanitize(&format!("{name}.{e}")),
        _ => name,
    }
}

/// the smart folder id the built-in table (filetypes.rs) gives a type, None when it knows none
pub fn builtin_category(ext: &str) -> Option<&'static str> {
    let t = crate::filetypes::EXT_CATEGORY;
    t.binary_search_by(|(e, _)| (*e).cmp(ext)).ok().map(|i| t[i].1)
}

/// a file extension for a Content-Type (parameters ignored); None for generic or unknown types
pub fn mime_ext(content_type: &str) -> Option<&'static str> {
    let t = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    Some(match t.as_str() {
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/vnd.rar" | "application/x-rar-compressed" => "rar",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-tar" => "tar",
        "application/x-msdownload" | "application/vnd.microsoft.portable-executable" => "exe",
        "application/x-msi" => "msi",
        "application/vnd.android.package-archive" => "apk",
        "application/x-iso9660-image" => "iso",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/msword" => "doc",
        "application/epub+zip" => "epub",
        "application/json" => "json",
        "text/csv" => "csv",
        "text/plain" => "txt",
        _ => {
            let m = crate::filetypes::MIME_EXT;
            return m.binary_search_by(|(k, _)| (*k).cmp(t.as_str())).ok().map(|i| m[i].1);
        }
    })
}

/// `k=v; k="quoted \" v"` -> [(k lower, v unquoted)]
fn split_params(s: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i] == ';' || b[i] == ' ') {
            i += 1;
        }
        let k0 = i;
        while i < b.len() && b[i] != '=' && b[i] != ';' {
            i += 1;
        }
        let key = b[k0..i].iter().collect::<String>().trim().to_ascii_lowercase();
        if i >= b.len() || b[i] == ';' {
            continue;
        }
        i += 1; // '='
        let mut v = String::new();
        if i < b.len() && b[i] == '"' {
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' && i + 1 < b.len() {
                    i += 1;
                }
                v.push(b[i]);
                i += 1;
            }
            i += 1;
        } else {
            while i < b.len() && b[i] != ';' {
                v.push(b[i]);
                i += 1;
            }
            v = v.trim().to_string();
        }
        out.push((key, v));
    }
    out
}

/// RFC 8187 ext-value: charset'lang'pct-encoded (UTF-8 only; anything else is ignored)
fn ext_value(v: &str) -> Option<String> {
    let mut p = v.splitn(3, '\'');
    let cs = p.next()?;
    let _lang = p.next()?;
    let val = p.next()?;
    cs.eq_ignore_ascii_case("utf-8").then(|| pct_decode(val))
}

pub(crate) fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                o.push(v);
                i += 3;
                continue;
            }
        }
        o.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> url::Url {
        url::Url::parse(s).unwrap()
    }

    #[test]
    fn server_name_from_disposition() {
        let km = "ឯកសារ.pdf";
        let enc: String = km.bytes().map(|b| format!("%{b:02X}")).collect();
        let cd = format!("attachment; filename=\"fallback.pdf\"; filename*=UTF-8''{enc}");
        let url = u("https://h/download.php?id=7");
        assert_eq!(server_name("download.php", &url, &url, Some(&cd), "application/pdf").as_deref(), Some(km));
        assert_eq!(server_name("download (2).php", &url, &url, Some(&cd), "").as_deref(), Some(km), "counter name is still from the URL");
        assert_eq!(server_name("download.php", &url, &url, Some("attachment; filename=\"a/../b.zip\""), "").as_deref(), Some("b.zip"));
        assert_eq!(server_name("mine.pdf", &url, &url, Some(&cd), ""), None, "the user's name wins");
        assert_eq!(server_name("download.php", &url, &url, Some("inline"), "application/pdf"), None, "has an extension: kept");
        assert_eq!(server_name("download.php", &url, &url, None, ""), None);
    }

    #[test]
    fn mime_extension_only_when_none() {
        let url = u("https://drive.example/uc?id=1");
        assert_eq!(server_name("uc", &url, &url, None, "application/zip").as_deref(), Some("uc.zip"));
        assert_eq!(server_name("uc", &url, &url, None, "Video/MP4; codecs=avc1").as_deref(), Some("uc.mp4"));
        assert_eq!(server_name("uc", &url, &url, Some("attachment; filename=report"), "application/pdf").as_deref(), Some("report.pdf"));
        assert_eq!(server_name("uc", &url, &url, None, "application/octet-stream"), None);
        assert_eq!(server_name("uc", &url, &url, Some("attachment; filename=r.docx"), "application/pdf").as_deref(), Some("r.docx"));
        assert_eq!(mime_ext("application/vnd.android.package-archive"), Some("apk"));
        assert_eq!(mime_ext("application/x-iso9660-image"), Some("iso"));
        assert_eq!(mime_ext("binary/octet-stream"), None);
        assert_eq!(mime_ext("application/octet-stream"), None);
        assert_eq!(mime_ext("application/x-bittorrent"), Some("torrent"), "from the mime-db table");
        assert_eq!(mime_ext("image/AVIF"), Some("avif"));
        assert_eq!(server_name("uc", &url, &url, None, "application/vnd.ms-excel").as_deref(), Some("uc.xls"));
        assert_eq!(with_mime_ext("a.zip".into(), "image/png"), "a.zip", "a name with a type keeps it");
        // no Content-Disposition: the address the redirects ended at names the file when the given one says nothing
        let sf = u("https://sourceforge.net/projects/sevenzip/files/7-Zip/24.09/7z2409-x64.exe/download");
        let mirror = u("https://onboardcloud.dl.sourceforge.net/project/sevenzip/7-Zip/24.09/7z2409-x64.exe?viasf=1");
        assert_eq!(server_name("download", &sf, &mirror, None, "application/octet-stream").as_deref(), Some("7z2409-x64.exe"));
        let php = u("https://h/get.php?id=4");
        assert_eq!(server_name("get.php", &php, &u("https://cdn.h/files/r%C3%A9sum%C3%A9.pdf"), None, "").as_deref(), Some("résumé.pdf"));
        assert_eq!(server_name("a.zip", &u("https://h/a.zip"), &u("https://cdn.h/8f3a2c"), None, ""), None, "a named address keeps its name");
        assert_eq!(
            server_name("download", &sf, &u("https://m.h/x/fetch.php"), None, "application/zip").as_deref(),
            Some("download.zip"),
            "a script there says nothing either"
        );
        assert_eq!(
            server_name("download", &sf, &mirror, Some("attachment; filename=\"7z.exe\""), "").as_deref(),
            Some("7z.exe"),
            "the server's own name first"
        );
    }

    #[test]
    fn builtin_table_is_sorted_and_sorts_real_types() {
        let t = crate::filetypes::EXT_CATEGORY;
        assert!(t.len() > 2000 && t.windows(2).all(|w| w[0].0 < w[1].0), "sorted, unique");
        assert!(crate::filetypes::MIME_EXT.windows(2).all(|w| w[0].0 < w[1].0));
        let ids = ["compressed", "documents", "music", "programs", "video", "images"];
        assert!(t
            .iter()
            .all(|(e, c)| ids.contains(c) && !e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())));
        for (e, c) in [
            ("png", "images"),
            ("heic", "images"),
            ("docx", "documents"),
            ("ipynb", "documents"),
            ("flac", "music"),
            ("m4s", "video"),
            ("zst", "compressed"),
            ("msix", "programs"),
        ] {
            assert_eq!(builtin_category(e), Some(c), "{e}");
        }
        assert_eq!(builtin_category("no-such-type"), None);
        // what runs on a double-click sorts with Programs, whatever a dataset calls it (a script is not a document)
        for e in DANGEROUS.iter().filter(|e| !matches!(**e, "chm")) {
            assert_eq!(builtin_category(e), Some("programs"), "{e}");
        }
    }

    #[test]
    fn new_types_keep_the_danger_label() {
        for n in ["a.ps1", "a.vbs", "a.js", "a.hta", "a.scr", "a.lnk", "a.msix", "a.msixbundle", "a.appinstaller"] {
            assert!(dangerous(n), "{n}");
        }
        for n in ["a.png", "a.docx", "a.ipynb", "a.torrent", "a.gguf", "a.safetensors", "a.ps1.txt"] {
            assert!(!dangerous(n), "{n}");
        }
    }
}
