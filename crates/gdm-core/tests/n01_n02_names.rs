// SPDX-License-Identifier: RPL-1.5
//! N-01 (path traversal via Content-Disposition / URL) and N-02 (RTLO, double extension).
//! Card test: table of 60+ hostile inputs; RTLO name => no U+202E on disk, real extension shown.
use gdm_core::name::{dangerous, file_name, real_extension, sanitize, with_counter};

fn ok(n: &str) -> bool {
    !n.is_empty()
        && n.chars().all(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control())
        && !n.ends_with('.')
        && !n.ends_with(' ')
        && n != "."
        && n != ".."
        && !n.chars().any(|c| matches!(c as u32, 0x202A..=0x202E | 0x2066..=0x2069 | 0x200E | 0x200F | 0x200B | 0xFEFF))
        && n.encode_utf16().count() <= 200
}

#[test]
fn hostile_table_never_escapes_or_breaks_windows_rules() {
    let inputs: &[&str] = &[
        "..\\..\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\a.exe",
        "../../etc/passwd",
        "..",
        ".",
        "...",
        "/",
        "\\",
        "C:\\Windows\\System32\\drivers\\etc\\hosts",
        "C:evil.exe",
        "\\\\?\\C:\\x.exe",
        "\\\\server\\share\\x.exe",
        "//server/share/x.exe",
        "a/b/c.txt",
        "a\\b\\c.txt",
        "file.txt:Zone.Identifier",
        "file.txt::$DATA",
        "CON",
        "con.txt",
        "PRN.log",
        "AUX",
        "NUL.tar.gz",
        "COM1",
        "com9.txt",
        "LPT1",
        "lpt9.doc",
        "COM¹.txt",
        "LPT³",
        "CONIN$",
        "CONOUT$",
        "name. . .",
        "name   ",
        "trailing.",
        " leading-space.txt",
        "tab\tname.txt",
        "new\nline.txt",
        "cr\rname.txt",
        "nul\0byte.exe",
        "bell\x07.txt",
        "del\x7f.txt",
        "a*b?c.txt",
        "quote\"name.txt",
        "lt<gt>.txt",
        "pipe|name.txt",
        "invoice\u{202E}fdp.exe",
        "invoice\u{202D}x.exe",
        "a\u{2066}b\u{2069}.exe",
        "a\u{200E}b\u{200F}.txt",
        "zero\u{200B}width.txt",
        "\u{FEFF}bom.txt",
        "report.pdf.exe",
        "",
        "   ",
        "....",
        "%2e%2e%5c%2e%2e%5cx.exe",
        "..%2f..%2fx.exe",
        "x/../../y.exe",
        "folder/",
        "folder\\",
        "a:b:c",
        "~1",
        "PROGRA~1",
        "\u{0000}",
        "\u{001F}x",
        "very long ".repeat(60).leak(),
        "ខ្មែរ".repeat(150).leak(),
        "emoji😀😀😀.txt",
        "e\u{301}.txt",
        "ﬁle.txt",
    ];
    assert!(inputs.len() >= 60, "{} inputs", inputs.len());
    for i in inputs {
        let n = sanitize(i);
        assert!(ok(&n), "input {i:?} -> {n:?}");
        assert!(!n.contains(".."), "input {i:?} -> {n:?} still has ..");
        let stem = n.split('.').next().unwrap().trim_end().to_ascii_uppercase();
        let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
            || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.chars().count() == 4
                && stem.chars().last().is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)));
        assert!(!reserved, "input {i:?} -> reserved device name {n:?}");
    }
}

#[test]
fn last_segment_only() {
    assert_eq!(sanitize("..\\..\\Startup\\a.exe"), "a.exe");
    assert_eq!(sanitize("../../etc/passwd"), "passwd");
    assert_eq!(sanitize("C:\\Windows\\x.dll"), "x.dll");
    assert_eq!(sanitize("con.txt"), "_con.txt");
    assert_eq!(sanitize("name. . ."), "name");
    assert_eq!(sanitize(""), "download");
    assert_eq!(sanitize("a:b"), "b"); // a drive-relative / ADS colon is a separator, never kept
                                      // working-file suffixes are never final names (no collision with another job's .part / sidecar)
    for (i, o) in [
        ("a.bin.part", "a.bin.part_"),
        ("x.PART", "x.PART_"),
        ("y.part.gdm", "y.part.gdm_"),
        ("s.gdm.tmp", "s.gdm.tmp_"),
        ("z.probe", "z.probe_"),
        ("ok.part1.rar", "ok.part1.rar"),
    ] {
        assert_eq!(sanitize(i), o);
    }
}

#[test]
fn n02_bidi_stripped_real_extension_dangerous() {
    let n = sanitize("invoice\u{202E}fdp.exe");
    assert!(!n.contains('\u{202E}'));
    assert_eq!(n, "invoicefdp.exe");
    assert_eq!(real_extension(&n), "exe");
    assert!(dangerous(&n));
    assert_eq!(real_extension("report.pdf.exe"), "exe");
    assert!(dangerous("report.pdf.exe"));
    assert!(dangerous("SETUP.MSI") && dangerous("a.ps1") && dangerous("a.lnk") && dangerous("a.iso") && dangerous("a.vhd"));
    assert!(!dangerous("movie.mp4") && !dangerous("archive.zip"));
    // P4: what runs on a double-click on THIS system is dangerous too
    #[cfg(target_vendor = "apple")]
    assert!(dangerous("Install.command") && dangerous("x.pkg") && dangerous("x.dmg") && dangerous("x.scpt") && dangerous("x.webloc"));
    #[cfg(all(unix, not(target_vendor = "apple")))]
    assert!(dangerous("run.desktop") && dangerous("x.sh") && dangerous("x.AppImage") && dangerous("x.deb") && dangerous("x.run"));
    // ZWJ / ZWNJ can carry meaning in scripts: kept
    assert_eq!(sanitize("a\u{200D}b\u{200C}c.txt"), "a\u{200D}b\u{200C}c.txt");
    // NFC: e + combining acute == é
    assert_eq!(sanitize("e\u{301}.txt"), "\u{e9}.txt");
}

#[test]
fn content_disposition_and_url() {
    let u = |s: &str| url::Url::parse(s).unwrap();
    // filename* (RFC 8187) wins over filename (RFC 6266)
    assert_eq!(file_name(Some("attachment; filename=\"plain.txt\"; filename*=UTF-8''%E1%9E%81%E1%9F%92.txt"), &u("http://h/x")), "ខ្.txt");
    assert_eq!(file_name(Some("attachment; filename=\"..\\\\..\\\\evil.exe\""), &u("http://h/x")), "evil.exe");
    assert_eq!(file_name(Some("attachment; filename=simple.zip"), &u("http://h/x")), "simple.zip");
    assert_eq!(file_name(Some("inline"), &u("http://h/dir/file%20name.iso?x=1")), "file name.iso");
    assert_eq!(file_name(None, &u("http://h/a/%2e%2e%5cevil.exe")), "evil.exe");
    assert_eq!(file_name(None, &u("http://h/")), "download");
    assert_eq!(file_name(Some("attachment; filename*=UTF-8''%E2%80%AEfdp.exe"), &u("http://h/")), "fdp.exe");
    assert_eq!(file_name(Some("attachment; filename*=garbage"), &u("http://h/ok.bin")), "ok.bin");
}

#[test]
fn n04_counter_keeps_extension() {
    assert_eq!(with_counter("setup.exe", 1), "setup (1).exe");
    assert_eq!(with_counter("README", 3), "README (3)");
}

/// compound and split-volume names keep their whole extension (Chrome/Firefox: "test(1).tar.gz"), so the
/// file still opens in its archiver; the owner's case was "archive-2026-10-17T075353Z.tar.gz"
#[test]
fn n04_counter_keeps_compound_and_volume_extensions() {
    let c = |n: &str| with_counter(n, 1);
    assert_eq!(c("archive-2026-10-17T075353Z.tar.gz"), "archive-2026-10-17T075353Z (1).tar.gz");
    assert_eq!(c("linux-6.9.tar.xz"), "linux-6.9 (1).tar.xz");
    assert_eq!(c("db.tar.zst"), "db (1).tar.zst");
    assert_eq!(c("x.tar.lz4"), "x (1).tar.lz4");
    assert_eq!(c("BACKUP.TAR.GZ"), "BACKUP (1).TAR.GZ");
    assert_eq!(c("movie.7z.001"), "movie (1).7z.001");
    assert_eq!(c("movie.part12.rar"), "movie (1).part12.rar");
    assert_eq!(c("ឯកសារ.tar.gz"), "ឯកសារ (1).tar.gz");
    // not compound: a long middle, no middle, an unknown final, a dot file
    assert_eq!(c("notes.backup.gz"), "notes.backup (1).gz");
    assert_eq!(c("a..gz"), "a. (1).gz");
    assert_eq!(c("report.2026"), "report (1).2026");
    assert_eq!(c("report.pdf.exe"), "report.pdf (1).exe");
    assert_eq!(c(".gitignore"), ".gitignore (1)");
    assert_eq!(c("trailing."), "trailing. (1)");
}

/// the type a name is sorted and caught by: split volumes take their archive's type; the dangerous label
/// still reads the real last extension
#[test]
fn n04_type_extension_routes_volumes_but_never_hides_danger() {
    use gdm_core::name::type_extension as t;
    assert_eq!(t("archive.tar.gz"), "gz");
    assert_eq!(t("x.7z.001"), "7z");
    assert_eq!(t("x.ZIP.002"), "zip");
    assert_eq!(t("film.mkv.003"), "mkv");
    assert_eq!(t("x.r00"), "rar");
    assert_eq!(t("x.R17"), "rar");
    assert_eq!(t("x.s01"), "rar");
    assert_eq!(t("x.z01"), "zip");
    assert_eq!(t("x.part2.rar"), "rar");
    assert_eq!(t("report.2026"), "2026");
    assert_eq!(t("x.001"), "001");
    assert_eq!(t("README"), "");
    assert_eq!(t("setup.exe"), "exe");
    // a volume name never makes an .exe look safe, and never makes a safe name look dangerous
    assert!(dangerous("setup.exe"));
    assert!(!dangerous("setup.exe.001"));
    assert_eq!(t("setup.exe.001"), "exe");
}

#[test]
fn long_names_truncated_keep_extension() {
    let n = sanitize(&format!("{}.mp4", "ក".repeat(400)));
    assert!(n.encode_utf16().count() <= 200 && n.ends_with(".mp4"), "{n}");
    // Linux/macOS: 255 bytes (a Khmer character is 3) for the longest working name too, "<name>.part.gdm.tmp";
    // Windows keeps the 200 UTF-16 units (213 with that suffix)
    let work = |n: &str| format!("{n}.part.gdm.tmp");
    assert!(cfg!(windows) || work(&n).len() <= 255, "{} bytes", work(&n).len());
    let k = sanitize(&format!("{}.mp4", "ក".repeat(90)));
    assert!(k.ends_with(".mp4") && (cfg!(windows) || work(&k).len() <= 255), "{} bytes", work(&k).len());
    assert!(work(&n).encode_utf16().count() <= 255);
}

/// N-06: a long name is cut between whole letters: never a lone Khmer subscript sign (្) or vowel sign, never half
/// an emoji
#[test]
fn long_names_are_cut_between_whole_letters() {
    let stem = |n: &str| n.strip_suffix(".mp4").unwrap().to_string();
    // the cut falls right after a COENG: the subscript goes with it, or both stay out. Windows cuts at 196 UTF-16
    // units before ".mp4", Linux/macOS at 238 bytes (a Khmer letter is 3), so the letters before it differ
    let (k_pre, v_pre) = if cfg!(windows) { (194, 195) } else { (77, 78) };
    let k = sanitize(&format!("{}ក្កក{}.mp4", "ក".repeat(k_pre), "ក".repeat(50)));
    assert!(!stem(&k).ends_with('\u{17D2}'), "{k}");
    assert_eq!(stem(&k), "ក".repeat(k_pre));
    // a consonant and its vowel sign stay together
    let v = sanitize(&format!("{}កាកា{}.mp4", "ក".repeat(v_pre), "ក".repeat(50)));
    assert!(!stem(&v).ends_with('\u{17B6}') && stem(&v).chars().count() <= 196, "{v}");
    // an emoji family (ZWJ sequence) is kept whole or left out
    let fam = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let e = sanitize(&format!("{}{fam}{}.mp4", "a".repeat(190), "a".repeat(50)));
    assert!(!stem(&e).ends_with('\u{200D}') && (stem(&e).ends_with(fam) || stem(&e) == "a".repeat(190)), "{e}");
    // one huge cluster (not a letter anyone reads) is cut by characters: never a device name left ("CON.txt"),
    // and sanitizing the result again changes nothing
    for huge in [format!("CONa{}.txt", "\u{301}".repeat(400)), format!("NUL{}.txt", "ក\u{17D2}".repeat(200))] {
        let n = sanitize(&huge);
        assert!(!n.to_ascii_uppercase().starts_with("CON.") && !n.to_ascii_uppercase().starts_with("NUL."), "{n}");
        assert!(n.encode_utf16().count() <= 200 && n.ends_with(".txt"), "{n}");
        assert_eq!(sanitize(&n), n, "idempotent");
    }
}

/// stable stand-in for the weekly cargo-fuzz campaign: 200 000 seeded random names built from hostile pieces
#[test]
fn randomized_200k_invariants_and_idempotence() {
    let pieces = [
        "..", ".", "/", "\\", ":", "*", "?", "\"", "<", ">", "|", " ", "\t", "\0", "\u{7f}", "\u{202E}", "\u{2066}", "\u{200B}", "\u{FEFF}",
        "\u{200D}", "CON", "nul", "COM1", "lpt¹", ".part", ".gdm", ".tmp", ".probe", ".exe", "a", "ក", "្", "😀", "e\u{301}", "%2e", "~1",
    ];
    let mut x = 0x9E3779B97F4A7C15u64;
    let url = url::Url::parse("http://h/x").unwrap();
    for _ in 0..200_000 {
        let mut s = String::new();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        for k in 0..(x % 24) {
            s.push_str(pieces[((x >> (k % 40)) as usize + k as usize * 7) % pieces.len()]);
        }
        for n in [sanitize(&s), file_name(Some(&format!("attachment; filename*=UTF-8''{s}")), &url)] {
            assert!(ok(&n) && !n.contains(".."), "{s:?} -> {n:?}");
            assert_eq!(sanitize(&n), n, "idempotent: {s:?} -> {n:?}");
        }
    }
}
