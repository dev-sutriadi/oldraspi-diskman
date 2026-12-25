//! What is plugged in, what is mounted and how full it is. Everything comes from sysfs and /proc,
//! which any user may read.

use std::fs;
use std::path::{Path, PathBuf};

/// Mount points without which the system does not run. A disk with one of these is never touched.
const SYSTEM: [&str; 6] = ["/", "/boot", "/usr", "/var", "/home", "/etc"];
/// Smaller partitions are containers, such as an extended partition, not places for files.
const MIN_SIZE: u64 = 1 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bus {
    Sd,
    Usb,
    /// Built in, for example a SATA disk of a PC.
    Fixed,
    /// Pulled out while it was still mounted.
    Gone,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Volume {
    /// Kernel name, such as `sda1`.
    pub name: String,
    pub size: u64,
    pub mounts: Vec<String>,
    pub fstype: String,
    pub read_only: bool,
    /// Partition number, 0 when the disk has no partitions and is used as a whole.
    pub number: u32,
    /// First sector of the partition.
    pub start: u64,
    /// Total and free bytes, known only while mounted.
    pub space: Option<(u64, u64)>,
    swap: bool,
    held: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub bus: Bus,
    pub size: u64,
    /// Bytes not covered by any partition.
    pub unused: u64,
    pub volumes: Vec<Volume>,
    /// First sector and length of the largest room for a new partition.
    pub gap: Option<(u64, u64)>,
}

impl Disk {
    /// The system runs from this disk, or uses it in a way that must not be cut.
    pub fn system(&self) -> bool {
        self.volumes
            .iter()
            .any(|v| v.swap || v.held || v.mounts.iter().any(|m| SYSTEM.contains(&m.as_str())))
    }

    /// May be mounted and removed here.
    pub fn removable(&self) -> bool {
        matches!(self.bus, Bus::Usb | Bus::Gone) && !self.system()
    }
}

struct Mount {
    dev: String,
    point: String,
    fstype: String,
    source: String,
    read_only: bool,
}

/// Undo the `\040` style escapes of the mount tables.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = (b[i] == b'\\')
            .then(|| s.get(i + 1..i + 4))
            .flatten()
            .and_then(|o| u8::from_str_radix(o, 8).ok());
        match code {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mounts(mountinfo: &str) -> Vec<Mount> {
    mountinfo
        .lines()
        .filter_map(|l| {
            let (left, right) = l.split_once(" - ")?;
            let mut l = left.split(' ');
            let dev = l.nth(2)?.to_string();
            let point = unescape(l.nth(1)?);
            let options = l.next()?;
            let mut r = right.split(' ');
            let fstype = r.next()?.to_string();
            let source = unescape(r.next()?);
            let read_only = options.split(',').any(|o| o == "ro");
            Some(Mount {
                dev,
                point,
                fstype,
                source,
                read_only,
            })
        })
        .collect()
}

fn read(p: PathBuf) -> String {
    fs::read_to_string(p)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn sectors(dir: &Path) -> u64 {
    read(dir.join("size")).parse::<u64>().unwrap_or(0) * 512
}

fn volume(dir: &Path, name: &str, mounts: &[Mount], swaps: &[String]) -> Volume {
    let dev = read(dir.join("dev"));
    let path = format!("/dev/{name}");
    let mine = || mounts.iter().filter(|m| m.dev == dev || m.source == path);
    let first = mine().next();
    Volume {
        name: name.to_string(),
        size: sectors(dir),
        number: read(dir.join("partition")).parse().unwrap_or(0),
        start: read(dir.join("start")).parse().unwrap_or(0),
        mounts: mine().map(|m| m.point.clone()).collect(),
        fstype: first.map(|m| m.fstype.clone()).unwrap_or_default(),
        read_only: first.is_some_and(|m| m.read_only),
        space: None,
        swap: swaps.contains(&path),
        held: fs::read_dir(dir.join("holders")).is_ok_and(|mut d| d.next().is_some()),
    }
}

/// Partitions start on a multiple of 1 MiB.
pub const ALIGN: u64 = 2048;
/// Smallest partition offered: 64 MiB in sectors.
pub const MIN_NEW: u64 = 131_072;

/// The largest free stretch of a partitioned disk, from the number, start and length of each
/// partition. None with an extended partition, whose inside is not handled here.
fn gap(total: u64, parts: &[(u64, u64, u64)]) -> Option<(u64, u64)> {
    if parts.is_empty() || parts.iter().any(|&(n, _, len)| n > 4 || len * 512 < MIN_SIZE) {
        return None;
    }
    let mut used: Vec<(u64, u64)> = parts.iter().map(|p| (p.1, p.1 + p.2)).collect();
    used.sort_unstable();
    // The end of the disk keeps room for the backup of a GPT.
    used.push((total.saturating_sub(ALIGN), total));
    let mut at = ALIGN;
    let mut best: Option<(u64, u64)> = None;
    for (start, end) in used {
        let first = at.div_ceil(ALIGN) * ALIGN;
        let len = start.saturating_sub(first) / ALIGN * ALIGN;
        if len >= MIN_NEW && best.is_none_or(|b| len > b.1) {
            best = Some((first, len));
        }
        at = at.max(end);
    }
    best
}

/// List the disks under `sys` (normally `/sys`).
pub fn scan(sys: &Path, mountinfo: &str, swaps: &str) -> Vec<Disk> {
    let mounts = mounts(mountinfo);
    let swaps: Vec<String> = swaps
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .map(unescape)
        .collect();
    let mut disks = Vec::new();
    let mut known = Vec::new();
    let entries = fs::read_dir(sys.join("block")).into_iter().flatten().flatten();
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        // Only real storage: SD/MMC, SCSI (which includes USB), NVMe and virtual disks.
        if !["sd", "mmcblk", "nvme", "vd"].iter().any(|p| name.starts_with(p)) || name.contains("boot") {
            continue;
        }
        let dir = e.path();
        let size = sectors(&dir);
        // A card reader without a card.
        if size == 0 {
            continue;
        }
        let real = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        let usb = real
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with("usb"));
        let bus = if name.starts_with("mmcblk") {
            Bus::Sd
        } else if usb {
            Bus::Usb
        } else {
            Bus::Fixed
        };
        let mut parts: Vec<(u64, PathBuf, String)> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|p| {
                let n = read(p.path().join("partition")).parse().ok()?;
                Some((n, p.path(), p.file_name().to_string_lossy().into_owned()))
            })
            .collect();
        parts.sort();
        known.extend(parts.iter().map(|p| p.2.clone()).chain([name.clone()]));
        let used: u64 = parts
            .iter()
            .map(|p| sectors(&p.1))
            .filter(|&s| s >= MIN_SIZE)
            .sum();
        let mut volumes: Vec<Volume> = parts
            .iter()
            .map(|p| volume(&p.1, &p.2, &mounts, &swaps))
            .filter(|v| v.size >= MIN_SIZE)
            .collect();
        let mut unused = size.saturating_sub(used);
        // A disk without a partition table holds the files itself.
        if parts.is_empty() {
            volumes.push(volume(&dir, &name, &mounts, &swaps));
            unused = 0;
        }
        let model = format!(
            "{} {}",
            read(dir.join("device/vendor")),
            read(dir.join("device/model"))
        );
        let spans: Vec<(u64, u64, u64)> = parts
            .iter()
            .map(|p| {
                (
                    p.0,
                    read(p.1.join("start")).parse().unwrap_or(0),
                    sectors(&p.1) / 512,
                )
            })
            .collect();
        let gap = gap(size / 512, &spans);
        disks.push(Disk {
            gap,
            name,
            model: model.trim().to_string(),
            bus,
            size,
            unused,
            volumes,
        });
    }
    // Mounts whose disk has disappeared.
    for m in &mounts {
        let Some(name) = m.source.strip_prefix("/dev/").filter(|n| n.starts_with("sd")) else {
            continue;
        };
        if known.iter().any(|k| k == name) {
            continue;
        }
        known.push(name.to_string());
        let points = mounts
            .iter()
            .filter(|o| o.source == m.source)
            .map(|o| o.point.clone())
            .collect();
        let v = Volume {
            name: name.to_string(),
            size: 0,
            mounts: points,
            fstype: m.fstype.clone(),
            read_only: m.read_only,
            number: 0,
            start: 0,
            space: None,
            swap: false,
            held: false,
        };
        disks.push(Disk {
            name: name.to_string(),
            model: String::new(),
            bus: Bus::Gone,
            gap: None,
            size: 0,
            unused: 0,
            volumes: vec![v],
        });
    }
    // The system card first, then what was plugged in.
    disks.sort_by(|a, b| (a.bus != Bus::Sd, &a.name).cmp(&(b.bus != Bus::Sd, &b.name)));
    disks
}

/// Total and free bytes of the file system at `point`.
fn space(point: &str) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(point).ok()?;
    // SAFETY: statvfs only fills the structure it is given.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    // The field types differ between targets.
    #[allow(clippy::unnecessary_cast)]
    let (unit, total, free) = (s.f_frsize as u64, s.f_blocks as u64, s.f_bavail as u64);
    Some((total * unit, free * unit))
}

/// The disks of this computer, with the free space of what is mounted.
pub fn current() -> Vec<Disk> {
    let info = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let swaps = fs::read_to_string("/proc/swaps").unwrap_or_default();
    let mut disks = scan(Path::new("/sys"), &info, &swaps);
    for d in disks.iter_mut().filter(|d| d.bus != Bus::Gone) {
        for v in &mut d.volumes {
            v.space = v.mounts.first().and_then(|m| space(m));
        }
    }
    disks
}

/// A size as people read it: 1,4 GB.
pub fn human(bytes: u64) -> String {
    const UNIT: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut v = bytes as f64 / 1024.0;
    let mut u = 0;
    while v >= 1000.0 && u < UNIT.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let s = if u >= 2 && v < 100.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    };
    format!("{} {}", s.replace('.', crate::tr(",", ".")), UNIT[u])
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A small /sys with an SD card (mmcblk0) and a USB stick (sda).
    pub fn fake_sys(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("rdisk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("block")).unwrap();
        let add = |path: &str, files: &[(&str, &str)]| {
            let d = root.join(path);
            fs::create_dir_all(&d).unwrap();
            for (f, v) in files {
                fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
                fs::write(d.join(f), v).unwrap();
            }
        };
        let sd = "devices/mmc0/block/mmcblk0";
        add(sd, &[("size", "31116288"), ("dev", "179:0")]);
        add(
            &format!("{sd}/mmcblk0p1"),
            &[("partition", "1"), ("size", "524288"), ("dev", "179:1")],
        );
        add(
            &format!("{sd}/mmcblk0p2"),
            &[("partition", "2"), ("size", "8388608"), ("dev", "179:2")],
        );
        let usb = "devices/usb1/1-1/block/sda";
        add(
            usb,
            &[
                ("size", "15633408"),
                ("dev", "8:0"),
                ("device/vendor", "SanDisk "),
                ("device/model", "Cruzer"),
            ],
        );
        let part = [
            ("partition", "1"),
            ("start", "2048"),
            ("size", "15631360"),
            ("dev", "8:1"),
        ];
        add(&format!("{usb}/sda1"), &part);
        for (link, target) in [("mmcblk0", sd), ("sda", usb)] {
            std::os::unix::fs::symlink(root.join(target), root.join("block").join(link)).unwrap();
        }
        root
    }

    const INFO: &str = "\
20 1 179:2 / / rw,relatime shared:1 - ext4 /dev/root rw
21 20 179:1 / /boot rw - vfat /dev/mmcblk0p1 rw
30 20 8:1 / /media/FOTO\\040LIBURAN ro,nosuid - vfat /dev/sda1 rw
";

    #[test]
    fn tells_the_system_card_from_a_usb_stick() {
        let sys = fake_sys("scan");
        let d = scan(&sys, INFO, "Filename Type\n");
        assert_eq!(d.len(), 2);
        assert_eq!(
            (d[0].bus, d[0].system(), d[0].removable()),
            (Bus::Sd, true, false)
        );
        assert_eq!(d[0].unused, (31116288 - 524288 - 8388608) * 512);
        assert_eq!(d[0].volumes[1].mounts, ["/"]);
        assert_eq!((d[1].bus, d[1].removable()), (Bus::Usb, true));
        assert_eq!(d[1].model, "SanDisk Cruzer");
        let v = &d[1].volumes[0];
        assert_eq!(
            (v.name.as_str(), v.fstype.as_str(), v.read_only),
            ("sda1", "vfat", true)
        );
        assert_eq!(v.mounts, ["/media/FOTO LIBURAN"]);
        fs::remove_dir_all(sys).unwrap();
    }

    #[test]
    fn a_usb_disk_that_runs_the_system_is_left_alone() {
        let sys = fake_sys("usbroot");
        let root_on_usb = "20 1 8:1 / / rw - ext4 /dev/root rw\n";
        assert!(!scan(&sys, root_on_usb, "")[1].removable());
        let swap = "Filename Type\n/dev/sda1 partition 1 0 -2\n";
        assert!(!scan(&sys, "", swap)[1].removable());
        assert!(scan(&sys, "", "")[1].removable());
        fs::remove_dir_all(sys).unwrap();
    }

    #[test]
    fn a_stick_pulled_out_still_mounted_is_listed() {
        let sys = fake_sys("gone");
        let info = "30 20 8:17 / /media/LAMA rw - vfat /dev/sdb1 rw\n";
        let d = scan(&sys, info, "");
        let gone = d.iter().find(|d| d.bus == Bus::Gone).unwrap();
        assert!(gone.removable());
        assert_eq!(gone.volumes[0].mounts, ["/media/LAMA"]);
        fs::remove_dir_all(sys).unwrap();
    }

    #[test]
    fn finds_the_room_for_a_new_partition() {
        const GB: u64 = 2_097_152;
        assert_eq!(
            gap(8 * GB, &[(1, 2048, 2 * GB)]),
            Some((2 * GB + 2048, 6 * GB - 4096))
        );
        // The larger of two holes.
        let two = [(1, 2048, GB), (2, 5 * GB, GB)];
        assert_eq!(gap(8 * GB, &two), Some((GB + 2048, 4 * GB - 2048)));
        assert_eq!(gap(8 * GB, &[(1, 2048, 8 * GB - 4096)]), None);
        assert_eq!(gap(8 * GB, &[(1, 2048, 2)]), None);
        assert_eq!(gap(8 * GB, &[(5, 4096, GB)]), None);
        assert_eq!(gap(8 * GB, &[]), None);
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(human(512 * 1024), "512 KB");
        assert_eq!(human(3 << 29).replace('.', ","), "1,5 GB");
        assert_eq!(human(1000 << 20).replace('.', ","), "1,0 GB");
    }
}
