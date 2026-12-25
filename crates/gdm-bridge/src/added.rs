// SPDX-License-Identifier: RPL-1.5
//! Browsers the user added by hand (IDM's "Add Browser..."): a Chromium or Firefox relative GDM does not know by name.
//! The user picks its .exe; GDM looks for the place where that browser reads native messaging hosts (a Chromium fork
//! has it as text in its own program file) and registers itself there, under HKEY_CURRENT_USER only.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const FILE: &str = "added-browsers.json";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Added {
    pub exe: PathBuf,
    pub name: String,
    pub firefox: bool,
    /// registry folders under HKCU, `valid_key` ones only
    pub keys: Vec<String>,
    /// taken off the list by the user; kept here so that the uninstaller still removes its keys
    #[serde(default)]
    pub hidden: bool,
}

impl Added {
    /// what the app calls it: never a file path from the page, only looked up in the list
    pub fn key(&self) -> String {
        format!("exe:{}", self.exe.to_string_lossy().to_lowercase())
    }
}

pub fn load(dir: &Path) -> Vec<Added> {
    let mut v: Vec<Added> = std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    v.iter_mut().for_each(|a| a.keys.retain(|k| valid_key(k)));
    v
}

pub fn save(dir: &Path, v: &[Added]) -> Result<(), String> {
    let (to, tmp) = (dir.join(FILE), dir.join("added-browsers.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, to).map_err(|e| e.to_string())
}

/// `Software\<maker>[\<product>[\<edition>]]\NativeMessagingHosts`, plain names only and none of Windows' own folders:
/// the text comes out of a program file, and GDM writes its one key below it
pub fn valid_key(k: &str) -> bool {
    let p: Vec<&str> = k.split('\\').collect();
    let plain = |s: &&str| !s.is_empty() && s.len() <= 64 && s.trim() == *s && s.chars().all(|c| c.is_ascii_alphanumeric() || " ._-".contains(c));
    let is = |s: &str, w: &str| s.eq_ignore_ascii_case(w);
    (3..=5).contains(&p.len())
        && is(p[0], "software")
        && is(p[p.len() - 1], "NativeMessagingHosts")
        && p.iter().all(|s| plain(s) && s.chars().any(|c| c.is_ascii_alphanumeric()))
        && !["Microsoft", "Classes", "Policies", "Wow6432Node"].iter().any(|w| is(p[1], w))
}

/// every native messaging folder a program file names (UTF-16 text), read in pieces: these files are 300 MB
fn keys_in(mut f: impl std::io::Read) -> std::io::Result<Vec<String>> {
    const STEP: usize = 4 << 20;
    const KEEP: usize = 1024;
    let mark: Vec<u8> = "\\NativeMessagingHosts".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let (mut out, mut buf, mut have) = (Vec::<String>::new(), vec![0u8; STEP + KEEP], 0);
    loop {
        let n = f.read(&mut buf[have..])?;
        if n == 0 {
            return Ok(out);
        }
        have += n;
        let b = &buf[..have];
        let mut from = 0;
        // `\` is rare in a program file: look for it, then compare
        while let Some(i) = b[from..].iter().position(|c| *c == b'\\').map(|i| i + from) {
            from = i + 1;
            if !b[i..].starts_with(&mark) {
                continue;
            }
            let mut a = i;
            while a >= 2 && i - a < 400 && (32..127).contains(&b[a - 2]) && b[a - 1] == 0 {
                a -= 2;
            }
            let text: String = b[a..i + mark.len()].iter().step_by(2).map(|c| *c as char).collect();
            // other text may stand right before it
            let low = text.to_ascii_lowercase();
            // the first that fits: "Software\\Opera Software\\..." has the word twice
            let Some(k) = low.match_indices("software\\").map(|(s, _)| text[s..].to_string()).find(|k| valid_key(k)) else { continue };
            if !out.iter().any(|o| o.eq_ignore_ascii_case(&k)) && out.len() < 8 {
                out.push(k);
            }
        }
        let keep = have.min(KEEP);
        buf.copy_within(have - keep..have, 0);
        have = keep;
    }
}

/// is this .exe a browser GDM can work with? Err("not-a-browser") when it is not
pub fn identify(exe: &Path, name: String) -> Result<Added, String> {
    let no = || "not-a-browser".to_string();
    let dir = exe.parent().ok_or_else(no)?;
    if !exe.is_file() || !exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return Err(no());
    }
    let make = |firefox, keys| Ok(Added { exe: exe.to_path_buf(), name, firefox, keys, hidden: false });
    if dir.join("application.ini").is_file() && dir.join("xul.dll").is_file() {
        return make(true, vec![]); // relatives of Firefox read Mozilla's folder or one GDM registers already
    }
    // Chromium's program files lie beside the .exe or in the folder of the version
    let dirs = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let mut keys = vec![];
    for d in std::iter::once(dir.to_path_buf()).chain(dirs).filter(|d| d.join("icudtl.dat").is_file()) {
        for p in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let big = p.metadata().is_ok_and(|m| m.is_file() && m.len() > 20 << 20);
            let code = p.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("dll") || e.eq_ignore_ascii_case("exe"));
            if big && code {
                let f = std::fs::File::open(p.path()).map_err(|e| e.to_string())?;
                for k in keys_in(f).map_err(|e| e.to_string())? {
                    if !keys.iter().any(|o: &String| o.eq_ignore_ascii_case(&k)) {
                        keys.push(k);
                    }
                }
            }
        }
    }
    if keys.is_empty() {
        return Err(no()); // an app built on Chromium (a chat program) has the files but no such folder
    }
    make(false, keys)
}

/// what the program calls itself ("Cốc Cốc"), else its file name
#[cfg(windows)]
pub fn product_name(exe: &Path) -> String {
    use windows::core::{w, HSTRING};
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let file = exe.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let h = HSTRING::from(exe.as_os_str());
    let read = || unsafe {
        let n = GetFileVersionInfoSizeW(&h, None);
        if n == 0 {
            return None;
        }
        let mut b = vec![0u8; n as usize];
        GetFileVersionInfoW(&h, None, n, b.as_mut_ptr() as _).ok()?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
        if !VerQueryValueW(b.as_ptr() as _, w!("\\VarFileInfo\\Translation"), &mut p, &mut len).as_bool() || len < 4 {
            return None;
        }
        let (lang, page) = (std::ptr::read_unaligned(p as *const u16), std::ptr::read_unaligned((p as *const u16).add(1)));
        let q = HSTRING::from(format!("\\StringFileInfo\\{lang:04x}{page:04x}\\ProductName"));
        if !VerQueryValueW(b.as_ptr() as _, &q, &mut p, &mut len).as_bool() || len == 0 {
            return None;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p as *const u16, len as usize));
        let s: String = s.chars().filter(|c| !c.is_control()).take(40).collect();
        Some(s.trim().to_string()).filter(|s| !s.is_empty())
    };
    read().unwrap_or(file)
}

/// the added browser that started this bridge process: its parent, or the parent of the shell some versions start it by
#[cfg(windows)]
pub fn started_by(list: &[Added], pid: u32) -> Option<String> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    if list.is_empty() {
        return None;
    }
    let mut parent = std::collections::HashMap::new();
    unsafe {
        let snap = crate::H(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?);
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap.0, &mut e).is_ok();
        while more {
            parent.insert(e.th32ProcessID, e.th32ParentProcessID);
            more = Process32NextW(snap.0, &mut e).is_ok();
        }
    }
    let mut p = pid;
    for _ in 0..3 {
        p = *parent.get(&p)?;
        let img = crate::image_of(p)?;
        if let Some(a) = list.iter().find(|a| crate::norm(&a.exe) == crate::norm(&img)) {
            return Some(a.key());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_browsers_own_folder_is_written_to() {
        for ok in
            [r"Software\CocCoc\Browser\NativeMessagingHosts", r"SOFTWARE\Chromium\NativeMessagingHosts", r"Software\Yandex\NativeMessagingHosts"]
        {
            assert!(valid_key(ok), "{ok}");
        }
        for bad in [
            r"Software\NativeMessagingHosts",
            r"Software\Microsoft\Windows\NativeMessagingHosts",
            r"software\classes\x\NativeMessagingHosts",
            r"System\x\NativeMessagingHosts",
            r"Software\..\NativeMessagingHosts",
            r"Software\a\b\c\d\NativeMessagingHosts",
            r"Software\a\\NativeMessagingHosts",
            r"Software\a\Run",
        ] {
            assert!(!valid_key(bad), "{bad}");
        }
    }

    #[test]
    fn a_fork_is_known_by_its_own_program_file() {
        let d = std::env::temp_dir().join(format!("gdm-added-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let v = d.join("120.0.1");
        std::fs::create_dir_all(&v).unwrap();
        let exe = d.join("browser.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let id = || identify(&exe, "Fork".into());
        assert_eq!(id(), Err("not-a-browser".into()));
        // the text lies across two reads
        let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let mut dll = vec![7u8; (4 << 20) - 41];
        dll.extend(wide("xSOFTWARE\\Fork Software\\Fork\\NativeMessagingHosts"));
        dll.resize(21 << 20, 0);
        dll.extend(wide("SOFTWARE\\Microsoft\\Edge\\NativeMessagingHosts"));
        std::fs::write(v.join("main.dll"), &dll).unwrap();
        assert!(id().is_err(), "no Chromium data beside it");
        std::fs::write(v.join("icudtl.dat"), b"x").unwrap();
        let a = id().unwrap();
        assert_eq!((a.keys.as_slice(), a.firefox), (&[r"SOFTWARE\Fork Software\Fork\NativeMessagingHosts".to_string()][..], false));
        save(&d, &[a.clone(), Added { keys: vec![r"Software\Microsoft\Windows\Run".into()], ..a.clone() }]).unwrap();
        let l = load(&d);
        assert_eq!((&l[0], l[1].keys.len()), (&a, 0));
        std::fs::write(d.join("application.ini"), b"x").unwrap();
        std::fs::write(d.join("xul.dll"), b"x").unwrap();
        assert!(id().unwrap().firefox);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// the real thing, where it is installed (Edge is on every Windows 11)
    #[cfg(windows)]
    #[test]
    fn real_browsers_are_recognised_and_other_programs_are_not() {
        let dir = |v: &str| std::env::var_os(v).map(PathBuf::from).unwrap_or_default();
        let edge = dir("ProgramFiles(x86)").join(r"Microsoft\Edge\Application\msedge.exe");
        if edge.is_file() {
            let t = std::time::Instant::now();
            let a = identify(&edge, product_name(&edge)).unwrap();
            eprintln!("{} {:?} in {:?}", a.name, a.keys, t.elapsed());
            assert!(a.name.contains("Edge") && a.keys.iter().any(|k| k.eq_ignore_ascii_case(r"Software\Chromium\NativeMessagingHosts")));
        }
        let notepad = dir("SystemRoot").join("notepad.exe");
        assert_eq!(identify(&notepad, String::new()), Err("not-a-browser".into()));
    }

    #[cfg(windows)]
    #[test]
    fn the_browser_that_started_the_bridge() {
        // this test program was started by cargo
        let me = std::process::id();
        let mk = |exe: PathBuf| Added { exe, name: "x".into(), firefox: false, keys: vec![], hidden: false };
        assert_eq!(started_by(&[mk(r"C:\no\such.exe".into())], me), None);
        let mut c = std::process::Command::new("cmd").args(["/c", "ping -n 3 127.0.0.1 >nul"]).spawn().unwrap();
        let own = mk(std::env::current_exe().unwrap());
        assert_eq!(started_by(std::slice::from_ref(&own), c.id()), Some(own.key()));
        let _ = c.wait();
    }
}
