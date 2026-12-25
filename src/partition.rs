//! Changes to what is on a USB disk: partitions and file systems. Part of the root helper.
//!
//! Every request names its target and the size the person saw. If another disk took that name in the
//! meantime, the sizes differ and nothing happens.

use crate::disk::{self, Disk};
use crate::helper::{run, unmount};
use crate::tr;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FsType {
    Exfat,
    Fat32,
    Ext4,
}

impl FsType {
    pub const ALL: [FsType; 3] = [FsType::Exfat, FsType::Fat32, FsType::Ext4];

    pub fn key(self) -> &'static str {
        match self {
            FsType::Exfat => "exfat",
            FsType::Fat32 => "fat32",
            FsType::Ext4 => "ext4",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FsType::Exfat => "exFAT",
            FsType::Fat32 => "FAT32",
            FsType::Ext4 => "ext4",
        }
    }

    fn from(s: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|f| f.key() == s)
            .ok_or_else(|| format!("{s}?"))
    }

    /// The partition type in a DOS or GPT table.
    fn table_type(self, gpt: bool) -> &'static str {
        match (self, gpt) {
            (FsType::Ext4, true) => "0FC63DAF-8483-4772-8E79-3D69D8477DE4",
            (_, true) => "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7",
            (FsType::Exfat, false) => "7",
            (FsType::Fat32, false) => "c",
            (FsType::Ext4, false) => "83",
        }
    }
}

/// Labels that every one of the three file systems takes.
pub const LABEL_MAX: usize = 11;

pub fn label_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || " -_".contains(c)
}

fn label_ok(s: &str) -> Result<&str, String> {
    if s.len() <= LABEL_MAX && s.chars().all(label_char) {
        Ok(s)
    } else {
        Err(tr("Nama tidak sah.", "Invalid name.").into())
    }
}

/// Program and arguments that make the file system.
fn mkfs(fs: FsType, label: &str, dev: &str, owner: Option<(u32, u32)>) -> (&'static str, Vec<String>) {
    let mut a: Vec<String> = Vec::new();
    let program = match fs {
        FsType::Exfat => {
            if !label.is_empty() {
                a.extend(["-L".into(), label.into()]);
            }
            "mkfs.exfat"
        }
        FsType::Fat32 => {
            a.extend(["-F".into(), "32".into()]);
            if !label.is_empty() {
                a.extend(["-n".into(), label.to_uppercase()]);
            }
            "mkfs.vfat"
        }
        FsType::Ext4 => {
            a.extend(["-F".into(), "-q".into(), "-L".into(), label.into()]);
            // ext4 has owners: let the person at the keyboard write to the new file system.
            if let Some((u, g)) = owner {
                a.extend(["-E".into(), format!("root_owner={u}:{g}")]);
            }
            "mkfs.ext4"
        }
    };
    a.push(dev.into());
    (program, a)
}

fn sfdisk(args: &[&str], script: &str) -> Result<(), String> {
    let mut c = Command::new("sfdisk")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("sfdisk: {e}"))?;
    if let Some(mut p) = c.stdin.take() {
        // A failure shows in the exit status.
        let _ = p.write_all(script.as_bytes());
    }
    let out = c.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
}

fn is_gpt(disk: &str) -> Result<bool, String> {
    let out = Command::new("sfdisk")
        .args(["--dump", &format!("/dev/{disk}")])
        .output()
        .map_err(|e| format!("sfdisk: {e}"))?;
    let dump = String::from_utf8_lossy(&out.stdout);
    Ok(dump.lines().any(|l| l.trim() == "label: gpt"))
}

/// The USB disk with this name, if the system does not run from it.
fn target(found: impl Fn(&Disk) -> bool) -> Result<Disk, String> {
    disk::current()
        .into_iter()
        .find(|d| d.bus == disk::Bus::Usb && d.removable() && found(d))
        .ok_or_else(|| tr("Disk ini tidak boleh diubah.", "This disk may not be changed.").into())
}

fn same(seen: &str, sectors: u64) -> Result<(), String> {
    if seen.parse() == Ok(sectors) {
        Ok(())
    } else {
        Err(tr("Disk sudah berganti. Ulangi.", "The disk has changed. Try again.").into())
    }
}

fn unmount_all(d: &Disk) -> Result<(), String> {
    d.volumes.iter().try_for_each(unmount)
}

/// Wait for the device node of a new partition table.
fn wait_for(dev: &str) -> Result<(), String> {
    for _ in 0..50 {
        if Path::new(dev).exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("{dev}: {}", tr("tidak muncul", "did not appear")))
}

fn make(fs: FsType, label: &str, name: &str) -> Result<(), String> {
    let dev = format!("/dev/{name}");
    wait_for(&dev)?;
    let id = |k| std::env::var(k).ok().and_then(|v| v.parse::<u32>().ok());
    let (program, args) = mkfs(fs, label, &dev, id("SUDO_UID").zip(id("SUDO_GID")));
    run(program, &args.iter().map(String::as_str).collect::<Vec<_>>()).map_err(|e| format!("{program}: {e}"))
}

/// Replace the file system of one partition.
pub fn format(part: &str, seen: &str, fs: &str, label: &str) -> Result<(), String> {
    let (fs, label) = (FsType::from(fs)?, label_ok(label)?);
    let d = target(|d| d.volumes.iter().any(|v| v.name == part && v.number > 0))?;
    let v = d.volumes.iter().find(|v| v.name == part).ok_or("?")?;
    same(seen, v.size / 512)?;
    unmount(v)?;
    let gpt = is_gpt(&d.name)?;
    let (dev, number) = (format!("/dev/{}", d.name), v.number.to_string());
    make(fs, label, part)?;
    // Other systems go by the type in the table.
    sfdisk(
        &["--no-reread", "--part-type", &dev, &number, fs.table_type(gpt)],
        "",
    )
}

/// A new partition with a file system in free space.
pub fn create(disk: &str, seen: &str, start: &str, len: &str, fs: &str, label: &str) -> Result<(), String> {
    let (fs, label) = (FsType::from(fs)?, label_ok(label)?);
    let d = target(|d| d.name == disk)?;
    same(seen, d.size / 512)?;
    let (at, room) = d
        .gap
        .ok_or_else(|| tr("Tidak ada ruang kosong.", "There is no free space.").to_string())?;
    let len: u64 = len.parse().map_err(|_| "?")?;
    if start.parse() != Ok(at) || len > room || len < disk::MIN_NEW {
        return Err(tr("Ruang kosong sudah berubah.", "The free space has changed.").into());
    }
    unmount_all(&d)?;
    let gpt = is_gpt(disk)?;
    let script = std::format!("start={at}, size={len}, type={}\n", fs.table_type(gpt));
    sfdisk(
        &[
            "--append",
            "--wipe-partitions",
            "always",
            &std::format!("/dev/{disk}"),
        ],
        &script,
    )?;
    for _ in 0..50 {
        let new = target(|d| d.name == disk)?
            .volumes
            .into_iter()
            .find(|v| v.start == at);
        if let Some(v) = new {
            return make(fs, label, &v.name);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(tr("Partisi baru tidak muncul.", "The new partition did not appear.").into())
}

/// Remove one partition. The others keep their files.
pub fn delete(part: &str, seen: &str) -> Result<(), String> {
    let d = target(|d| d.volumes.iter().any(|v| v.name == part && v.number > 0))?;
    let v = d.volumes.iter().find(|v| v.name == part).ok_or("?")?;
    same(seen, v.size / 512)?;
    unmount_all(&d)?;
    sfdisk(
        &[
            "--delete",
            &std::format!("/dev/{}", d.name),
            &v.number.to_string(),
        ],
        "",
    )
}

/// A new partition table with one partition over the whole disk.
pub fn wipe(disk: &str, seen: &str, fs: &str, label: &str) -> Result<(), String> {
    let (fs, label) = (FsType::from(fs)?, label_ok(label)?);
    let d = target(|d| d.name == disk)?;
    let sectors = d.size / 512;
    same(seen, sectors)?;
    unmount_all(&d)?;
    // A DOS table, which everything reads, up to the 2 TiB it can describe.
    let gpt = sectors > u64::from(u32::MAX);
    let table = if gpt { "gpt" } else { "dos" };
    let script = std::format!("label: {table}\nstart=2048, type={}\n", fs.table_type(gpt));
    let dev = std::format!("/dev/{disk}");
    sfdisk(
        &["--wipe", "always", "--wipe-partitions", "always", &dev],
        &script,
    )?;
    for _ in 0..50 {
        let new = target(|d| d.name == disk)?
            .volumes
            .into_iter()
            .find(|v| v.number == 1);
        if let Some(v) = new {
            return make(fs, label, &v.name);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(tr("Partisi baru tidak muncul.", "The new partition did not appear.").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_commands() {
        assert!(label_ok("DATA").is_ok() && label_ok("").is_ok() && label_ok("Foto 2026").is_ok());
        assert!(label_ok("-a/b").is_err() && label_ok("abcdefghijkl").is_err());
        assert_eq!(
            mkfs(FsType::Fat32, "data", "/dev/sda1", None).1,
            ["-F", "32", "-n", "DATA", "/dev/sda1"]
        );
        let ext = mkfs(FsType::Ext4, "x", "/dev/sda1", Some((1000, 1000))).1;
        assert_eq!(
            ext,
            ["-F", "-q", "-L", "x", "-E", "root_owner=1000:1000", "/dev/sda1"]
        );
        assert_eq!(FsType::from("exfat"), Ok(FsType::Exfat));
        assert!(FsType::from("ntfs").is_err());
    }
}
