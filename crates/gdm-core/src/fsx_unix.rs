// SPDX-License-Identifier: RPL-1.5
//! macOS / Linux filesystem primitives with the contract of `fsx_windows.rs` (N-03, N-04, N-05, N-09).
//! - The destination directory is walked component by component with O_DIRECTORY|O_NOFOLLOW and held as a
//!   descriptor; a path that resolves elsewhere (a symlink anywhere on the way) is refused, like a junction on
//!   Windows. Unix cannot stop a held directory from being renamed, but every operation stays relative to the
//!   held descriptor, so a write can never land in another directory.
//! - Other users (in scope, §10) must not be able to change names on the way (council final review: rename,
//!   replace and hard-link races all need that): like OpenSSH's StrictModes, every component must be owned by
//!   root or by us and not writable by others unless sticky, and the destination itself must be ours and not
//!   writable by group or others. A folder that fails this is refused (fail closed), e.g. an exFAT stick
//!   mounted 0777. On macOS an ACL entry that ALLOWS others to add/delete names counts the same (macacl.rs).
//!   Accepted limit (council r2): another user who can traverse the folder may hard-link GDM's file into a folder
//!   of their own (where Linux protected_hardlinks is off, or on macOS). That gives them a second name for a file
//!   they could already read; GDM then refuses to rename it (one-link rule): a denial of service, never a write
//!   into someone else's file.
//! - Files: openat(O_NOFOLLOW|O_NONBLOCK) relative to that descriptor, regular files only (a symlink, FIFO or
//!   device planted at the leaf is refused, never followed), one hard link only for files GDM writes into.
//! - "Busy" (Windows share modes): GDM's own handles take flock(LOCK_EX|LOCK_NB); flock belongs to the open file
//!   description, so a second open in the same process sees the first one, as FILE_SHARE_READ does on Windows.
//! - Rename: renameat2(RENAME_NOREPLACE) / renameatx_np(RENAME_EXCL), after checking that the leaf still names
//!   the very file object GDM holds (Unix renames a name, not a handle). Filesystems without no-replace rename
//!   fall back to link + unlink, which also never replaces.
//! - Mark of the web: macOS `com.apple.quarantine` (Gatekeeper checks the file before it first runs); Linux has
//!   no such gate: the origin goes into `user.xdg.origin.url` (freedesktop) and the file is never executable
//!   (0644; running it needs an explicit chmod). No antivirus is called on either system.
use super::FsError;
use rustix::fs::{self as rfs, AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags, XattrFlags};
use rustix::io::Errno;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};

fn io(e: impl std::fmt::Display) -> FsError {
    FsError::Io(e.to_string())
}

fn err(e: Errno, what: &str) -> FsError {
    match e {
        Errno::EXIST => FsError::Exists,
        Errno::NOENT | Errno::NOTDIR => FsError::NotFound,
        Errno::LOOP | Errno::MLINK => FsError::Reparse(format!("{what} is a symbolic link")),
        Errno::WOULDBLOCK => FsError::Busy,
        e => FsError::Io(format!("{what}: {e}")),
    }
}

/// one component, never a path (the Windows side also refuses '\\' and ':')
fn leaf_ok(leaf: &str) -> Result<(), FsError> {
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.contains(['/', '\\', '\0']) {
        return Err(FsError::Io(format!("not a single component: {leaf:?}")));
    }
    Ok(())
}

const DIR_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

/// A held destination directory.
pub struct Dir {
    fd: OwnedFd,
    pub path: PathBuf,
}

impl Dir {
    /// Open and hold. Fails when the path does not resolve to itself (a symlink anywhere on the way: the same
    /// rule as a junction on Windows) or when a component is swapped for a symlink while it is walked.
    pub fn open(path: &Path) -> Result<Dir, FsError> {
        let abs = std::path::absolute(path).map_err(io)?;
        let canon = std::fs::canonicalize(&abs).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { FsError::NotFound } else { io(e) })?;
        if canon != abs && !system_links_only(&abs) {
            return Err(FsError::Reparse(format!("{} resolves to {}", abs.display(), canon.display())));
        }
        let mut fd = rfs::open("/", DIR_FLAGS, Mode::empty()).map_err(|e| err(e, "/"))?;
        let mut at = PathBuf::from("/");
        strict(&fd, &at, false)?;
        for c in canon.components() {
            if let Component::Normal(name) = c {
                fd = rfs::openat(&fd, name, DIR_FLAGS, Mode::empty()).map_err(|e| err(e, &canon.display().to_string()))?;
                at.push(name);
                strict(&fd, &at, at == canon)?;
            }
        }
        Ok(Dir { fd, path: canon })
    }

    /// a sub-directory relative to this held descriptor (created when missing), held the same way; a symlink
    /// there is refused, never followed (G-03 mirror folders)
    pub fn subdir(&self, leaf: &str) -> Result<Dir, FsError> {
        leaf_ok(leaf)?;
        match rfs::mkdirat(&self.fd, leaf, Mode::from_raw_mode(0o755)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(err(e, leaf)),
        }
        let fd = rfs::openat(&self.fd, leaf, DIR_FLAGS, Mode::empty()).map_err(|e| err(e, leaf))?;
        strict(&fd, &self.path.join(leaf), true)?;
        Ok(Dir { fd, path: self.path.join(leaf) })
    }

    /// a regular file relative to the held directory; `lock`: GDM's exclusive flock (the "Busy" contract)
    fn file(&self, leaf: &str, access: OFlags, create: bool, lock: bool) -> Result<File, FsError> {
        leaf_ok(leaf)?;
        let mut fl = access | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        if create {
            fl |= OFlags::CREATE | OFlags::EXCL;
        }
        let fd = rfs::openat(&self.fd, leaf, fl, Mode::from_raw_mode(0o644)).map_err(|e| err(e, leaf))?;
        let st = rfs::fstat(&fd).map_err(|e| err(e, leaf))?;
        if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
            return Err(FsError::Reparse(format!("{leaf} is not a regular file")));
        }
        if lock {
            rfs::flock(&fd, FlockOperation::NonBlockingLockExclusive).map_err(|e| err(e, leaf))?;
        }
        Ok(File::from(fd))
    }

    /// new file, never an existing one (O_CREAT|O_EXCL), read+write
    pub fn create_new(&self, leaf: &str) -> Result<File, FsError> {
        self.file(leaf, OFlags::RDWR, true, true)
    }
    /// existing file for resume (rejects symlinks and hard links)
    pub fn open_rw(&self, leaf: &str) -> Result<File, FsError> {
        single_link(self.file(leaf, OFlags::RDWR, false, true)?)
    }
    /// read access under GDM's exclusive lock: GDM's own writers are out (Unix has no mandatory share mode)
    pub fn open_locked(&self, leaf: &str) -> Result<File, FsError> {
        single_link(self.file(leaf, OFlags::RDONLY, false, true)?)
    }
    pub fn read_small(&self, leaf: &str, max: usize) -> Result<Vec<u8>, FsError> {
        let f = self.file(leaf, OFlags::RDONLY, false, false)?;
        let mut v = Vec::new();
        use std::io::Read;
        f.take(max as u64 + 1).read_to_end(&mut v).map_err(io)?;
        Ok(v)
    }
    pub fn exists(&self, leaf: &str) -> bool {
        leaf_ok(leaf).is_ok() && rfs::statat(&self.fd, leaf, AtFlags::SYMLINK_NOFOLLOW).is_ok()
    }

    /// write `data` to `leaf` atomically: `leaf.tmp` (created new, flushed) then rename over `leaf`
    pub fn write_atomic(&self, leaf: &str, data: &[u8]) -> Result<(), FsError> {
        let tmp = format!("{leaf}.tmp");
        let _ = self.delete(&tmp);
        let f = self.create_new(&tmp)?;
        use std::io::Write;
        (&f).write_all(data).map_err(io)?;
        f.sync_all().map_err(io)?;
        crate::failpoint::hit("sidecar_tmp");
        rename(&f, self, &tmp, leaf, true)?;
        let _ = rfs::fsync(&self.fd); // the new directory entry is durable too
        Ok(())
    }

    pub fn delete(&self, leaf: &str) -> Result<(), FsError> {
        leaf_ok(leaf)?;
        rfs::unlinkat(&self.fd, leaf, AtFlags::empty()).map_err(|e| err(e, leaf))
    }
}

/// delete an open file (Windows does it through the handle; here by its name)
pub fn delete_open(_f: &File, dir: &Dir, leaf: &str) -> Result<(), FsError> {
    dir.delete(leaf)
}

/// every symlink on the way is the system's own (macOS /var, /tmp, /etc -> /private/...): owned by root, in a
/// folder only root can change, and never the destination itself. Like an 8.3 name on Windows, it is the same
/// folder by another name; nobody but root can point it elsewhere (outside the threat model). Any other link
/// is refused as before, and the walk below still checks every real folder (strict).
fn system_links_only(abs: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let mut p = PathBuf::new();
    let n = abs.components().count();
    for (i, c) in abs.components().enumerate() {
        p.push(c);
        let Ok(m) = std::fs::symlink_metadata(&p) else { return false };
        if m.file_type().is_symlink() {
            let parent = p.parent().and_then(|q| std::fs::metadata(q).ok());
            let safe_parent = parent.is_some_and(|q| q.uid() == 0 && q.mode() & 0o022 == 0);
            if i + 1 == n || m.uid() != 0 || !safe_parent {
                return false;
            }
        }
    }
    true
}

/// StrictModes for one held directory: owned by root or us, never writable by others unless sticky; the
/// destination itself (`last`) must be ours and writable by nobody else
fn strict(fd: &OwnedFd, at: &Path, last: bool) -> Result<(), FsError> {
    let st = rfs::fstat(fd).map_err(io)?;
    let me = rustix::process::geteuid().as_raw();
    let (uid, mode) = (st.st_uid, st.st_mode as u32);
    let sticky = mode & 0o1000 != 0;
    let bad = if last { uid != me || mode & 0o022 != 0 } else { (uid != 0 && uid != me) || (mode & 0o022 != 0 && !sticky) };
    // macOS: an ACL can grant what the mode bits do not show (Linux POSIX ACLs widen the group bits: covered above)
    #[cfg(target_vendor = "apple")]
    let bad = bad || crate::macacl::grants_write(std::os::fd::AsFd::as_fd(fd));
    if bad {
        return Err(FsError::Reparse(format!("{} can be changed by other users (owner {uid}, mode {:o})", at.display(), mode & 0o7777)));
    }
    Ok(())
}

fn same(a: &rfs::Stat, b: &rfs::Stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino
}

/// rename the open file `f` (now named `from` in `dir`) to `leaf`; `replace=false` never overwrites. The name
/// must still be the very file object GDM holds, before and after (Unix renames names, not handles).
pub fn rename(f: &File, dir: &Dir, from: &str, leaf: &str, replace: bool) -> Result<(), FsError> {
    leaf_ok(from)?;
    leaf_ok(leaf)?;
    let me = rfs::fstat(f).map_err(io)?;
    if me.st_nlink != 1 {
        return Err(FsError::Reparse(format!("{from} has {} hard links", me.st_nlink)));
    }
    let named = rfs::statat(&dir.fd, from, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| err(e, from))?;
    if !same(&me, &named) {
        return Err(FsError::Reparse(format!("{from} is no longer the file being renamed")));
    }
    let r = if replace {
        rfs::renameat(&dir.fd, from, &dir.fd, leaf)
    } else {
        match rfs::renameat_with(&dir.fd, from, &dir.fd, leaf, RenameFlags::NOREPLACE) {
            // no-replace rename unsupported by this filesystem: link (fails on an existing name) + unlink
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {
                rfs::linkat(&dir.fd, from, &dir.fd, leaf, AtFlags::empty()).and_then(|()| rfs::unlinkat(&dir.fd, from, AtFlags::empty()))
            }
            r => r,
        }
    };
    r.map_err(|e| err(e, leaf))?;
    let now = rfs::statat(&dir.fd, leaf, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| err(e, leaf))?;
    if !same(&me, &now) {
        return Err(FsError::Reparse(format!("{leaf} is not the renamed file")));
    }
    Ok(())
}

/// a finished file to another place; another disk = a copy, then the old one goes
pub fn move_file(from: &Path, to: &Path) -> Result<(), FsError> {
    let e = |x: std::io::Error| FsError::Io(x.to_string());
    if let Ok(t) = std::fs::symlink_metadata(to) {
        // a folder that ignores letter case (macOS) finds `to` when only the case changes: that is this very file
        // (one name only: two hard links that differ in case are two names, and rename(2) between them does nothing)
        use std::os::unix::fs::MetadataExt;
        let low = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        let same = t.nlink() == 1 && std::fs::symlink_metadata(from).is_ok_and(|f| (f.dev(), f.ino()) == (t.dev(), t.ino()));
        if !(same && from.parent() == to.parent() && low(from) == low(to)) {
            return Err(FsError::Exists); // as on Windows: never over a file that is there
        }
    }
    match std::fs::rename(from, to) {
        Err(x) if x.kind() == std::io::ErrorKind::CrossesDevices => {
            if let Err(x) = std::fs::copy(from, to) {
                let _ = std::fs::remove_file(to);
                return Err(e(x));
            }
            std::fs::remove_file(from).map_err(e)
        }
        r => r.map_err(e),
    }
}

/// a file the engine writes into or publishes has exactly one name (N-03, as on Windows)
fn single_link(f: File) -> Result<File, FsError> {
    let st = rfs::fstat(&f).map_err(io)?;
    if st.st_nlink != 1 {
        return Err(FsError::Reparse(format!("file has {} hard links", st.st_nlink)));
    }
    Ok(f)
}

/// (device + birth time, inode): the identity of the file object. The inode alone is not enough: ext4 hands a
/// deleted file's inode number to the next new file at once, so a user's file that took the name of a file GDM
/// published looked like GDM's own, and a sync re-download replaced it (Q-05, seen on the ARM Linux runner).
/// NTFS file ids carry a sequence number for this; here the birth time (ns) tells the two apart.
pub fn file_id(f: &File) -> Result<(u32, u64), FsError> {
    let st = rfs::fstat(f).map_err(io)?;
    let dev = st.st_dev as u64;
    let (sec, nsec) = birth(f, &st);
    let born = (sec as u32) ^ nsec.rotate_left(16);
    Ok(((dev ^ (dev >> 32)) as u32 ^ born, st.st_ino as u64))
}

// ponytail: a filesystem without birth time (Linux vfat/exFAT on older kernels) gives (0, 0), so a reused inode
// is not told apart there; add a content check to the sync replace if that matters
#[cfg(target_vendor = "apple")]
fn birth(_: &File, st: &rfs::Stat) -> (i64, u32) {
    (st.st_birthtime, st.st_birthtime_nsec as u32)
}
#[cfg(not(target_vendor = "apple"))]
fn birth(f: &File, _: &rfs::Stat) -> (i64, u32) {
    match rfs::statx(f, "", AtFlags::EMPTY_PATH, rfs::StatxFlags::BTIME) {
        Ok(x) if x.stx_mask & rfs::StatxFlags::BTIME.bits() != 0 => (x.stx_btime.tv_sec, x.stx_btime.tv_nsec),
        _ => (0, 0),
    }
}

/// the filesystem's name ("apfs", "ext4", "btrfs"...)
pub fn fs_name(f: &File) -> String {
    let Ok(s) = rfs::fstatfs(f) else { return String::new() };
    #[cfg(target_vendor = "apple")]
    {
        let n: Vec<u8> = s.f_fstypename.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
        String::from_utf8_lossy(&n).into_owned()
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        #[allow(clippy::unnecessary_cast)] // f_type is i64, i32 or u32 depending on the CPU
        match s.f_type as i64 {
            0xEF53 => "ext4",
            0x9123_683E => "btrfs",
            0x5846_5342 => "xfs",
            0x0102_1994 => "tmpfs",
            0x2FC1_2FC1 => "zfs",
            0xF2F5_2010 => "f2fs",
            0x6969 => "nfs",
            0xFE53_4D42 | 0xFF53_4D42 => "smb",
            0x4d44 => "vfat",
            0x2011_BAB0 => "exfat",
            0x5346_544e | 0x7366_746e => "ntfs",
            0x6573_5546 => "fuse",
            _ => "other",
        }
        .to_string()
    }
}

/// Unix files are sparse by nature (a write past the end leaves a hole): nothing to switch
pub fn set_sparse(_f: &File, _on: bool) -> bool {
    true
}

/// bytes free for this user on the volume holding `dir`
pub fn free_space(dir: &Path) -> u64 {
    rfs::statvfs(dir).map(|s| s.f_bavail.saturating_mul(s.f_frsize)).unwrap_or(0)
}

#[cfg(target_vendor = "apple")]
const ORIGIN_XATTR: &str = "com.apple.quarantine";
#[cfg(not(target_vendor = "apple"))]
const ORIGIN_XATTR: &str = "user.xdg.origin.url";

/// the origin mark of `leaf` (macOS quarantine record / Linux origin URL), read through the held directory
pub fn zone_identifier(dir: &Dir, leaf: &str) -> Option<String> {
    let f = dir.file(leaf, OFlags::RDONLY, false, false).ok()?;
    let mut buf = [0u8; 4096];
    let n = rfs::fgetxattr(&f, ORIGIN_XATTR, &mut buf[..]).ok()?;
    Some(String::from_utf8_lossy(&buf[..n]).into_owned())
}

/// the Unix "Save": mark the origin (macOS quarantine: Gatekeeper checks the file before it first runs; Linux:
/// freedesktop origin attributes) and make sure the file is not executable. No antivirus exists to call. The
/// file is opened through the held directory (never a re-resolved path), regular files only.
pub fn attachment_save(dir: &Dir, leaf: &str, _final_name: &str, source: &str, referrer: Option<&str>) -> Result<(), String> {
    let f = single_link(dir.file(leaf, OFlags::RDONLY, false, false).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let st = rfs::fstat(&f).map_err(|e| e.to_string())?;
    rfs::fchmod(&f, Mode::from_raw_mode(st.st_mode & 0o666)).map_err(|e| e.to_string())?;
    set_origin(&OwnedFd::from(f), source, referrer)
}

#[cfg(target_vendor = "apple")]
fn set_origin(fd: &OwnedFd, _source: &str, _referrer: Option<&str>) -> Result<(), String> {
    // "flags;hex time;agent;event id" (0081 = downloaded, user-approved Gatekeeper check pending)
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut r = [0u8; 16];
    getrandom::fill(&mut r).map_err(|e| e.to_string())?;
    let h = crate::finalize::hex(&r).to_uppercase();
    let id = format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]);
    let v = format!("0081;{secs:08x};Galaxy Download Manager;{id}");
    rfs::fsetxattr(fd, ORIGIN_XATTR, v.as_bytes(), XattrFlags::empty()).map_err(|e| e.to_string())
}

#[cfg(not(target_vendor = "apple"))]
fn set_origin(fd: &OwnedFd, source: &str, referrer: Option<&str>) -> Result<(), String> {
    let set = |k: &str, v: &str| match rfs::fsetxattr(fd, k, v.as_bytes(), XattrFlags::empty()) {
        Ok(()) | Err(Errno::NOTSUP) => Ok(()), // a filesystem without user xattrs: the mode rule still holds
        Err(e) => Err(e.to_string()),
    };
    set(ORIGIN_XATTR, source)?;
    if let Some(r) = referrer {
        set("user.xdg.referrer.url", r)?;
    }
    Ok(())
}

/// the published file is protected by the OS: macOS = quarantine record present (Gatekeeper); Linux = not
/// executable (running it needs an explicit chmod by the user)
pub fn os_protected(f: &File, zone: Option<&str>) -> Result<(), String> {
    #[cfg(target_vendor = "apple")]
    {
        // read from the held file itself; "FFFF;..." with 4 hex flag digits, not yet user-approved (0x0040)
        let _ = zone;
        let mut buf = [0u8; 1024];
        let n = rfs::fgetxattr(f, ORIGIN_XATTR, &mut buf[..]).map_err(|_| "no quarantine record (Gatekeeper will not check it)".to_string())?;
        let v = String::from_utf8_lossy(&buf[..n]).into_owned();
        // "flags;time;agent[;uuid]": 4 hex flags (non-zero, not user-approved 0x0040), 8 hex seconds, an agent
        let f: Vec<&str> = v.split(';').collect();
        let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
        let flags = (f.len() >= 3 && hex(f[0], 4) && hex(f[1], 8) && !f[2].is_empty()).then(|| u16::from_str_radix(f[0], 16).ok()).flatten();
        match flags {
            Some(fl) if fl != 0 && fl & 0x0040 == 0 => Ok(()),
            _ => Err(format!("quarantine record {v:?} does not make Gatekeeper check the file")),
        }
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = zone;
        let st = rfs::fstat(f).map_err(|e| e.to_string())?;
        if st.st_mode & 0o111 == 0 {
            Ok(())
        } else {
            Err("the file is executable".into())
        }
    }
}

pub fn read_at(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, off)
}
pub fn write_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(f, buf, off)
}

/// move a file to the Trash (P1 #28, UX rule 2: deleting a download is undoable). macOS: ~/.Trash; Linux: the
/// freedesktop trash of the user's home volume (a file on another volume is refused, never silently deleted)
pub fn recycle(path: &Path) -> Result<(), FsError> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or_else(|| io("no HOME"))?);
    let name = path.file_name().ok_or_else(|| io("no file name"))?.to_string_lossy().into_owned();
    #[cfg(target_vendor = "apple")]
    let (files, info) = (home.join(".Trash"), None::<PathBuf>);
    #[cfg(not(target_vendor = "apple"))]
    let (files, info) = {
        let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share")).join("Trash");
        (base.join("files"), Some(base.join("info")))
    };
    std::fs::create_dir_all(&files).map_err(io)?;
    let tdir = Dir::open(&files)?;
    let mut n = 0;
    let leaf = loop {
        let leaf = if n == 0 { name.clone() } else { crate::name::with_counter(&name, n) };
        if !tdir.exists(&leaf) {
            break leaf;
        }
        n += 1;
        if n > 1000 {
            return Err(FsError::Exists);
        }
    };
    let record = format!("{leaf}.trashinfo");
    if let Some(info) = &info {
        std::fs::create_dir_all(info).map_err(io)?;
        let idir = Dir::open(info)?;
        let enc: String = path
            .to_string_lossy()
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect();
        let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
        let f = idir.create_new(&record)?;
        use std::io::Write;
        (&f).write_all(format!("[Trash Info]\nPath={enc}\nDeletionDate={date}\n").as_bytes()).map_err(io)?;
    }
    let moved = path
        .parent()
        .ok_or_else(|| io("no parent"))
        .and_then(Dir::open)
        .and_then(|src| rfs::renameat_with(&src.fd, name.as_str(), &tdir.fd, leaf.as_str(), RenameFlags::NOREPLACE).map_err(|e| err(e, &name)));
    if let (Err(_), Some(info)) = (&moved, &info) {
        let _ = std::fs::remove_file(info.join(&record)); // the file stayed (another volume): no record of a move
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gdm-fsx-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(d).unwrap() // macOS: /var -> /private/var
    }
    #[test]
    fn create_rename_relative() {
        let d = tmp("a");
        let dir = Dir::open(&d).unwrap();
        let f = dir.create_new("a.part").unwrap();
        assert!(matches!(dir.create_new("a.part"), Err(FsError::Exists)));
        assert!(matches!(dir.open_rw("a.part"), Err(FsError::Busy)), "GDM's own writer holds it");
        rename(&f, &dir, "a.part", "a.bin", false).unwrap();
        drop(f);
        assert!(d.join("a.bin").exists());
        dir.write_atomic("s.gdm", b"one").unwrap();
        dir.write_atomic("s.gdm", b"two").unwrap();
        assert_eq!(std::fs::read(d.join("s.gdm")).unwrap(), b"two");
        std::fs::write(d.join("taken"), b"user").unwrap();
        let g = dir.create_new("b.part").unwrap();
        assert!(matches!(rename(&g, &dir, "b.part", "taken", false), Err(FsError::Exists)));
        assert_eq!(std::fs::read(d.join("taken")).unwrap(), b"user");
        drop(g);
        dir.delete("s.gdm").unwrap();
        assert!(!d.join("s.gdm").exists());
    }
    /// N-03: a symlink planted at the leaf or on the way is refused, never followed
    #[test]
    fn symlinks_refused() {
        let d = tmp("b");
        let outside = tmp("b-out");
        std::os::unix::fs::symlink(outside.join("victim"), d.join("x.part")).unwrap();
        let dir = Dir::open(&d).unwrap();
        assert!(matches!(dir.create_new("x.part"), Err(FsError::Exists)));
        assert!(matches!(dir.open_rw("x.part"), Err(FsError::Reparse(_))));
        assert!(!outside.join("victim").exists());
        std::os::unix::fs::symlink(&outside, d.join("link")).unwrap();
        assert!(matches!(Dir::open(&d.join("link")), Err(FsError::Reparse(_))));
        assert!(matches!(dir.subdir("link"), Err(FsError::Reparse(_)) | Err(FsError::NotFound)));
        std::fs::write(d.join("h"), b"x").unwrap();
        std::fs::hard_link(d.join("h"), d.join("h2")).unwrap();
        assert!(matches!(dir.open_rw("h"), Err(FsError::Reparse(_))), "hard link refused");
    }
    /// a user's symlink on the way is still refused; the system's own (macOS /var -> /private/var, root-owned in
    /// root's /) is the same folder and is accepted, as an 8.3 name is on Windows
    #[test]
    fn only_system_symlinks_on_the_way() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("sys");
        let real = d.join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::create_dir(real.join("sub")).unwrap();
        std::fs::set_permissions(real.join("sub"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&real, d.join("mine")).unwrap();
        assert!(matches!(Dir::open(&d.join("mine").join("sub")), Err(FsError::Reparse(_))), "a user's link on the way");
        // the raw temp dir (macOS: under the /var symlink) as given, never canonicalized by the caller
        let raw = std::env::temp_dir().join(format!("gdm-fsx-raw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raw);
        std::fs::create_dir_all(&raw).unwrap();
        std::fs::set_permissions(&raw, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Dir::open(&raw).is_ok(), "system links only: {}", raw.display());
        let _ = std::fs::remove_dir_all(&raw);
    }
    /// council final review: a folder another user can change names in is refused (rename / hard-link races)
    #[test]
    fn folders_other_users_can_change_are_refused() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("e");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(Dir::open(&d), Err(FsError::Reparse(_))), "world-writable destination");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert!(matches!(Dir::open(&d), Err(FsError::Reparse(_))), "group-writable destination");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir = Dir::open(&d).unwrap();
        std::fs::create_dir(d.join("open")).unwrap();
        std::fs::set_permissions(d.join("open"), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(dir.subdir("open"), Err(FsError::Reparse(_))));
        // macOS: an ACL that ALLOWS another principal to add names is refused even with mode 0755; a DENY entry
        // (what macOS puts on ~/Downloads) is fine
        #[cfg(target_vendor = "apple")]
        {
            let acl =
                |a: &str| assert!(std::process::Command::new("/bin/chmod").arg(a).arg("everyone deny delete").arg(&d).status().unwrap().success());
            acl("+a");
            assert!(Dir::open(&d).is_ok(), "deny entries take rights away");
            assert!(std::process::Command::new("/bin/chmod")
                .args(["+a", "everyone allow add_file,delete_child"])
                .arg(&d)
                .status()
                .unwrap()
                .success());
            assert!(matches!(Dir::open(&d), Err(FsError::Reparse(_))), "an ACL allow entry for others is refused");
            assert!(std::process::Command::new("/bin/chmod").arg("-N").arg(&d).status().unwrap().success());
            assert!(Dir::open(&d).is_ok());
        }
    }
    #[test]
    fn origin_mark_and_not_executable() {
        let d = tmp("c");
        let dir = Dir::open(&d).unwrap();
        drop(dir.create_new("m.part").unwrap());
        rfs::chmod(d.join("m.part"), Mode::from_raw_mode(0o755)).unwrap();
        attachment_save(&dir, "m.part", "m.bin", "https://e.com/m.bin", None).unwrap();
        let f = dir.open_locked("m.part").unwrap();
        assert!(os_protected(&f, zone_identifier(&dir, "m.part").as_deref()).is_ok(), "{:?}", zone_identifier(&dir, "m.part"));
    }
}
