//! The part that needs root. The window runs `sudo rdisk --helper <action> <name>`, so only this file
//! runs with root rights. A name is accepted only when it is a USB disk or volume of this computer
//! that the system does not run from.

use crate::disk::{self, Disk, Volume};
use crate::partition;
use crate::scan;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Exit status of a request that failed after sudo let it through.
pub const FAILED: i32 = 3;

#[derive(Debug, PartialEq, Eq)]
pub struct Probe {
    pub fstype: &'static str,
    pub label: String,
}

/// Recognise the file system from its first bytes, and read its label where that is cheap.
pub fn probe(dev: &mut (impl Read + Seek)) -> Option<Probe> {
    let mut at = |pos: u64, len: usize| {
        let mut b = vec![0; len];
        dev.seek(SeekFrom::Start(pos)).ok()?;
        dev.read_exact(&mut b).ok()?;
        Some(b)
    };
    let text = |b: &[u8]| {
        String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap_or(b))
            .trim()
            .to_string()
    };
    let found = |fstype, label: String| {
        let label = if label == "NO NAME" { String::new() } else { label };
        Some(Probe { fstype, label })
    };
    let boot = at(0, 512)?;
    if &boot[3..11] == b"EXFAT   " {
        return found("exfat", exfat_label(&boot, &mut at).unwrap_or_default());
    }
    if &boot[3..11] == b"NTFS    " {
        return found("ntfs", String::new());
    }
    if &boot[82..87] == b"FAT32" {
        return found("vfat", text(&boot[71..82]));
    }
    if &boot[54..57] == b"FAT" {
        return found("vfat", text(&boot[43..54]));
    }
    if at(0x438, 2).is_some_and(|m| m == [0x53, 0xef]) {
        return found("ext4", text(&at(0x478, 16)?));
    }
    if at(0x8001, 5).is_some_and(|m| m == b"CD001") {
        return found("iso9660", text(&at(0x8028, 32)?));
    }
    None
}

/// The label of exFAT is an entry of its root directory.
fn exfat_label(boot: &[u8], at: &mut impl FnMut(u64, usize) -> Option<Vec<u8>>) -> Option<String> {
    let word = |p: usize| {
        Some(u64::from(u32::from_le_bytes(
            boot.get(p..p + 4)?.try_into().ok()?,
        )))
    };
    let (sector, cluster) = (boot[108], boot[109]);
    if !(9..=12).contains(&sector) || cluster > 25 - sector {
        return None;
    }
    let first = word(96)?.checked_sub(2)?;
    let start = (word(88)? + (first << cluster)) << sector;
    // The label is among the first entries, so one small read is enough.
    let dir = at(start, 512)?;
    let e = dir.chunks(32).take_while(|e| e[0] != 0).find(|e| e[0] == 0x83)?;
    let name: Vec<u16> = e[2..]
        .chunks(2)
        .take(usize::from(e[1].min(11)))
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some(String::from_utf16_lossy(&name))
}

/// A directory name for a label. Nothing in it can leave /media.
pub fn folder(label: &str, fallback: &str) -> String {
    let s: String = label
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_.".contains(*c))
        .take(32)
        .collect();
    let s = s.trim_matches([' ', '.']);
    if s.is_empty() {
        fallback.to_string()
    } else {
        s.to_string()
    }
}

/// A new empty directory under /media that nothing uses.
fn mount_dir(base: &str) -> Result<PathBuf, String> {
    fs::create_dir_all("/media").map_err(|e| e.to_string())?;
    for n in 1..100 {
        let p = Path::new("/media").join(if n == 1 {
            base.to_string()
        } else {
            format!("{base} {n}")
        });
        match fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    Err(format!("/media/{base}: terlalu banyak nama yang sama"))
}

/// Mount options. Files of a USB stick never get root rights or act as devices.
pub fn options(fstype: &str, owner: Option<(u32, u32)>) -> String {
    let mut o = String::from("nosuid,nodev");
    // These file systems have no owners, so give the files to the person at the keyboard.
    if let (Some((uid, gid)), "vfat" | "exfat" | "ntfs" | "ntfs3") = (owner, fstype) {
        o.push_str(&format!(",uid={uid},gid={gid},umask=022"));
    }
    match fstype {
        // flush: write soon, in case the stick is pulled out without asking.
        "vfat" => o.push_str(",utf8,flush"),
        "iso9660" => o.push_str(",ro"),
        _ => {}
    }
    o
}

pub fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
}

fn find(name: &str) -> Result<(Disk, Volume), String> {
    disk::current()
        .into_iter()
        .filter(|d| d.removable())
        .find_map(|d| d.volumes.iter().find(|v| v.name == name).cloned().map(|v| (d, v)))
        .ok_or_else(|| format!("{name}: bukan volume USB yang boleh diubah"))
}

fn mount(name: &str) -> Result<(), String> {
    let (_, v) = find(name)?;
    if !v.mounts.is_empty() {
        return Ok(());
    }
    let dev = format!("/dev/{name}");
    let p = fs::File::open(&dev).ok().and_then(|mut f| probe(&mut f));
    let id = |k| std::env::var(k).ok().and_then(|v| v.parse::<u32>().ok());
    let owner = id("SUDO_UID").zip(id("SUDO_GID"));
    let label = p.as_ref().map_or("", |p| p.label.as_str());
    let dir = mount_dir(&folder(label, name))?;
    let to = dir.to_str().ok_or("nama folder tidak sah")?;
    let with = |t: &str| run("mount", &["-t", t, "-o", &options(t, owner), &dev, to]);
    let done = match p.as_ref().map(|p| p.fstype) {
        // The kernel driver first, then ntfs-3g where it is installed.
        Some("ntfs") => with("ntfs3")
            .or_else(|e| run("ntfs-3g", &["-o", &options("ntfs", owner), &dev, to]).map_err(|_| e)),
        Some(t) => with(t),
        None => run("mount", &["-o", "nosuid,nodev", &dev, to]),
    };
    if done.is_err() {
        let _ = fs::remove_dir(&dir);
    }
    done
}

/// Programs that keep files of `point` open.
fn users(point: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let p = e.path();
        if !e
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let inside = |l: PathBuf| fs::read_link(l).is_ok_and(|t| t.starts_with(point));
        let fds = fs::read_dir(p.join("fd"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.path());
        if ["cwd", "root", "exe"]
            .iter()
            .map(|n| p.join(n))
            .chain(fds)
            .any(inside)
        {
            let name = fs::read_to_string(p.join("comm"))
                .unwrap_or_default()
                .trim()
                .to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out.truncate(6);
    out
}

/// Unmount every mount of a volume. Never forced or lazy: data must reach the disk.
pub fn unmount(v: &Volume) -> Result<(), String> {
    let mut points = v.mounts.clone();
    // Inner mounts first.
    points.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for p in &points {
        if let Err(e) = run("umount", &[p]) {
            let who = users(p);
            if who.is_empty() {
                return Err(e);
            }
            return Err(format!(
                "Masih dipakai oleh: {}.\nTutup program itu lalu coba lagi.",
                who.join(", ")
            ));
        }
        // Remove the folder made for it; a folder with files or outside /media stays.
        if Path::new(p).parent() == Some(Path::new("/media")) {
            let _ = fs::remove_dir(p);
        }
    }
    Ok(())
}

/// Unmount every volume of a disk and detach it, after which it is safe to pull out.
fn eject(name: &str) -> Result<(), String> {
    let d = disk::current()
        .into_iter()
        .find(|d| d.name == name && d.removable())
        .ok_or_else(|| format!("{name}: bukan disk USB yang boleh dilepas"))?;
    for v in &d.volumes {
        unmount(v)?;
    }
    // SAFETY: sync has no arguments and cannot fail.
    unsafe { libc::sync() };
    if d.bus == disk::Bus::Usb {
        // Stops the drive and removes it from the system. Plugging it in again brings it back.
        let gone = format!("/sys/block/{name}/device/delete");
        if Path::new(&gone).exists() {
            fs::write(&gone, "1").map_err(|e| format!("{gone}: {e}"))?;
        }
    }
    Ok(())
}

pub fn main(args: &[String]) -> i32 {
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["mount", name] => mount(name),
        ["eject", name] => eject(name),
        ["format", part, seen, fs, label] => partition::format(part, seen, fs, label),
        ["create", disk, seen, start, len, fs, label] => partition::create(disk, seen, start, len, fs, label),
        ["delete", part, seen] => partition::delete(part, seen),
        ["wipe", disk, seen, fs, label] => partition::wipe(disk, seen, fs, label),
        ["scan", part, seen, how] => scan::volume(part, seen, how),
        ["schedule"] => scan::schedule(),
        ["report"] => scan::report(),
        ["apps-check"] => scan::apps_check(),
        ["apps-fix"] => scan::apps_fix(),
        ["reboot"] => run("reboot", &[]),
        _ => Err("permintaan tidak dikenal".to_string()),
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            FAILED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn recognises_file_systems_and_labels() {
        let mut fat = vec![0; 0x9000];
        fat[82..90].copy_from_slice(b"FAT32   ");
        fat[71..82].copy_from_slice(b"FOTO       ");
        assert_eq!(
            probe(&mut Cursor::new(&fat)),
            Some(Probe {
                fstype: "vfat",
                label: "FOTO".into()
            })
        );
        let mut ext = vec![0; 0x9000];
        ext[0x438..0x43a].copy_from_slice(&[0x53, 0xef]);
        ext[0x478..0x47c].copy_from_slice(b"data");
        assert_eq!(
            probe(&mut Cursor::new(&ext)),
            Some(Probe {
                fstype: "ext4",
                label: "data".into()
            })
        );
        let mut exfat = vec![0; 512];
        exfat[3..11].copy_from_slice(b"EXFAT   ");
        assert_eq!(probe(&mut Cursor::new(&exfat)).unwrap().fstype, "exfat");
        // 512-byte sectors, one per cluster, root directory at sector 2.
        exfat.resize(2048, 0);
        (exfat[88], exfat[96], exfat[108]) = (2, 2, 9);
        exfat[1024..1026].copy_from_slice(&[0x83, 2]);
        exfat[1026..1030].copy_from_slice(&[b'O', 0, b'K', 0]);
        assert_eq!(probe(&mut Cursor::new(&exfat)).unwrap().label, "OK");
        assert_eq!(probe(&mut Cursor::new(vec![0; 0x9000])), None);
    }

    #[test]
    fn a_label_cannot_leave_media() {
        assert_eq!(folder("../../etc", "sda1"), "etc");
        assert_eq!(folder("..", "sda1"), "sda1");
        assert_eq!(folder("Foto Liburan", "sda1"), "Foto Liburan");
    }

    #[test]
    fn owners_are_set_only_where_the_disk_has_none() {
        assert_eq!(
            options("vfat", Some((1000, 1000))),
            "nosuid,nodev,uid=1000,gid=1000,umask=022,utf8,flush"
        );
        assert_eq!(options("ext4", Some((1000, 1000))), "nosuid,nodev");
    }
}
