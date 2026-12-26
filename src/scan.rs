//! ScanDisk: check and repair file systems, and find damaged files of installed programs. Part of the
//! root helper. What it prints on standard output is shown in the window.

use crate::disk::{self, Bus};
use crate::helper::{probe, run, unmount};
use crate::tr;
use std::fs;
use std::path::Path;
use std::process::Command;

/// The request the boot service looks for, and its report. Both are on the FAT boot partition, so a
/// computer with a card reader can use them too.
pub const REQUEST: &str = "/boot/rdisk-scandisk";
pub const REPORT: &str = "/boot/rdisk-scandisk.log";
const SERVICE: &str = "rdisk-scandisk";

/// The program that checks this file system, and its options to look only or to repair.
fn checker(fstype: &str, repair: bool) -> Option<(&'static str, &'static [&'static str])> {
    Some(match (fstype, repair) {
        ("ext4", false) => ("e2fsck", &["-f", "-n"]),
        ("ext4", true) => ("e2fsck", &["-f", "-y"]),
        ("vfat", false) => ("fsck.fat", &["-n"]),
        ("vfat", true) => ("fsck.fat", &["-a"]),
        ("exfat", false) => ("fsck.exfat", &["-n"]),
        ("exfat", true) => ("fsck.exfat", &["-y", "-s"]),
        _ => return None,
    })
}

/// Exit status and the last lines the program printed.
fn output(program: &str, args: &[&str], dev: &str) -> Result<(i32, String), String> {
    let out = Command::new(program)
        .args(args)
        .arg(dev)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.code().unwrap_or(-1), tail(&text, 4)))
}

fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Check, or repair, one unmounted or mounted USB volume.
pub fn volume(name: &str, seen: &str, how: &str) -> Result<(), String> {
    let repair = match how {
        "check" => false,
        "repair" => true,
        _ => return Err(format!("{how}?")),
    };
    let v = disk::current()
        .into_iter()
        .filter(|d| d.bus == Bus::Usb && d.removable())
        .find_map(|d| d.volumes.into_iter().find(|v| v.name == name))
        .ok_or_else(|| tr("Disk ini tidak boleh diperiksa.", "This disk may not be checked.").to_string())?;
    if seen.parse() != Ok(v.size / 512) {
        return Err(tr(
            "Disknya sudah berganti. Coba lagi.",
            "The disk has changed. Try again.",
        )
        .into());
    }
    let dev = format!("/dev/{name}");
    let fstype = fs::File::open(&dev)
        .ok()
        .and_then(|mut f| probe(&mut f))
        .map(|p| p.fstype)
        .unwrap_or_default();
    let (program, look) = checker(fstype, false).ok_or_else(|| {
        tr(
            "Sistem berkas ini tidak bisa diperiksa di sini.",
            "This file system cannot be checked here.",
        )
        .to_string()
    })?;
    // A check of a mounted file system would report nonsense, and a repair would destroy it.
    unmount(&v)?;
    let (mut code, mut said) = output(program, look, &dev)?;
    let mut verdict = if code == 0 {
        tr("Tidak ada kerusakan.", "No errors.")
    } else {
        tr(
            "Ada kerusakan. Pilih Periksa dan perbaiki.",
            "There are errors. Choose Check and repair.",
        )
    };
    if repair && code != 0 {
        if let Some((program, fix)) = checker(fstype, true) {
            output(program, fix, &dev)?;
        }
        (code, said) = output(program, look, &dev)?;
        verdict = if code == 0 {
            tr("Kerusakan sudah diperbaiki.", "The errors were repaired.")
        } else {
            tr(
                "Masih ada kerusakan. Salin berkas penting, lalu format.",
                "Errors remain. Copy your files, then format it.",
            )
        };
    }
    println!("{name} ({fstype}): {verdict}");
    if code != 0 {
        println!("{said}");
    }
    println!(
        "{}",
        tr("Disk sekarang belum terpasang.", "The disk is now unmounted.")
    );
    Ok(())
}

/// Ask for a check of the SD card at the next boot.
pub fn schedule() -> Result<(), String> {
    let init = format!("/etc/init.d/{SERVICE}");
    if !Path::new(&init).exists() {
        return Err(format!("{init}: {}", tr("belum terpasang", "not installed")));
    }
    if !Path::new(&format!("/etc/runlevels/boot/{SERVICE}")).exists() {
        run("rc-update", &["add", SERVICE, "boot"])?;
    }
    fs::write(REQUEST, "1\n").map_err(|e| format!("{REQUEST}: {e}"))?;
    // SAFETY: sync has no arguments and cannot fail.
    unsafe { libc::sync() };
    Ok(())
}

pub fn report() -> Result<(), String> {
    match fs::read_to_string(REPORT) {
        // The summary comes first; the details of the programs follow an empty line.
        Ok(t) => println!("{}", t.split("\n\n").next().unwrap_or_default()),
        Err(_) => println!(
            "{}",
            tr("Belum pernah ada pemeriksaan.", "No check has been made yet.")
        ),
    }
    Ok(())
}

/// Packages of the boot partition. Ruztpi OS keeps its own boot settings there, so they differ from
/// the packaged files on a healthy system, and installing them again could stop the Pi from booting.
fn boot_package(name: &str) -> bool {
    name.starts_with("linux-") || name.starts_with("raspberrypi-bootloader")
}

/// `rdisk-0.2.0-r0` without version and release.
fn package_name(full: &str) -> Option<&str> {
    let mut parts = full.trim().rsplitn(3, '-');
    let (release, version, name) = (parts.next()?, parts.next()?, parts.next()?);
    let ok = release.starts_with('r')
        && version.starts_with(|c: char| c.is_ascii_digit())
        && !name.starts_with('-');
    ok.then_some(name)
}

/// The packages `apk audit --system --packages` names, without the boot ones.
fn damaged(audit: &str) -> Vec<String> {
    let mut names: Vec<String> = audit
        .lines()
        .filter_map(package_name)
        .filter(|n| !boot_package(n))
        .map(String::from)
        .collect();
    names.sort();
    names.dedup();
    names
}

fn audit() -> Result<Vec<String>, String> {
    let out = Command::new("apk")
        .args(["audit", "--system", "--packages"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("apk: {e}"))?;
    if !out.status.success() {
        return Err(tail(&String::from_utf8_lossy(&out.stderr), 4));
    }
    Ok(damaged(&String::from_utf8_lossy(&out.stdout)))
}

/// Print the damaged packages, one per line.
pub fn apps_check() -> Result<(), String> {
    for name in audit()? {
        println!("{name}");
    }
    Ok(())
}

/// Install the damaged packages again. The list is made here, not taken from the request.
pub fn apps_fix() -> Result<(), String> {
    let names = audit()?;
    if names.is_empty() {
        println!("{}", tr("Tidak ada yang rusak.", "Nothing is damaged."));
        return Ok(());
    }
    // Without the network the lists kept from the last time are used.
    let _ = run("apk", &["update"]);
    let left = apk(&["fix", "--reinstall"], &names)?;
    // apk leaves a package alone, without failing, when the repository no longer has the installed
    // version. Its newer version replaces the damaged files.
    let left = if left.is_empty() {
        left
    } else {
        apk(&["upgrade"], &left)?
    };
    if !left.is_empty() {
        return Err(format!(
            "{} {}",
            tr("Masih rusak:", "Still damaged:"),
            left.join(", ")
        ));
    }
    println!(
        "{} {}.",
        tr("Sudah dipasang ulang:", "Installed again:"),
        names.join(", ")
    );
    Ok(())
}

/// Run apk on the packages and say which of all packages are still damaged.
fn apk(command: &[&str], names: &[String]) -> Result<Vec<String>, String> {
    let mut args = command.to_vec();
    args.extend(names.iter().map(String::as_str));
    let done = run("apk", &args);
    // SAFETY: sync has no arguments and cannot fail.
    unsafe { libc::sync() };
    done.map_err(|e| tail(&e, 5))?;
    audit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_packages_are_left_alone() {
        let audit = "rdisk-0.2.0-r0\nlinux-rpi-6.12.47-r0\nraspberrypi-bootloader-1.20250430-r0\n\
                     raspberrypi-bootloader-common-1.20250430-r0\nfont-dejavu-2.37-r6\n--reinstall\nOK: done\n";
        assert_eq!(damaged(audit), ["font-dejavu", "rdisk"]);
    }

    #[test]
    fn looking_never_writes() {
        for fs in ["ext4", "vfat", "exfat"] {
            assert!(checker(fs, false).unwrap().1.contains(&"-n"));
            assert!(!checker(fs, true).unwrap().1.contains(&"-n"));
        }
        assert_eq!(checker("ntfs", true), None);
    }
}
