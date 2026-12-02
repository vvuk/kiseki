// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Exclusive device ownership between host processes (ksk-67fo).
//!
//! At most one host process talks to a device at a time. Before a host
//! opens a serial port or a CAN interface it takes an exclusive `flock`
//! on a lock file for that device in a lock directory every Kiseki process
//! on the machine agrees on; a second process is refused before it opens
//! the device, so not one byte reaches it. The kernel drops the lock when
//! the last descriptor of it closes, so a process that exits or is killed
//! (`kill -9`) leaves no stale lock: the file may stay behind, unlocked.
//!
//! What is locked:
//!
//! * a serial device by its device number (`st_rdev` of the node the path
//!   resolves to), so `/dev/ttyACM0`, a `/dev/serial/by-id` link and any
//!   other alias contend on one lock (`dev-<major>-<minor>.lock`);
//! * a device by its identity, independent of any port: a USB device by
//!   its id (`usb-<id>.lock`, the `/dev/serial/by-id` name a config's
//!   `link id=` gives), a CAN device by interface and id
//!   (`can-<interface>-id-<id>.lock`). An identity lock is held whether or
//!   not a port is open and whether or not the device is on the bus, so
//!   an owner keeps a board while it re-enumerates (a reset, a bootloader,
//!   a firmware flash that may rename it: the owner holds the old and the
//!   new id at once). This is the primitive for a long-lived owner; the
//!   future flash tool (`docs/firmware-flash-proposal.md` 4.2) uses it;
//! * a serial device node by its device number (`st_rdev` of the node the
//!   path resolves to), so `/dev/ttyACM0`, a `/dev/serial/by-id` link and
//!   any other alias contend on one lock (`dev-<major>-<minor>.lock`); a
//!   `path=` link has no id before Identify, so the node is all that is
//!   locked for it;
//! * a CAN interface as a whole (`can-<interface>.lock`): host discovery
//!   resets the node ids of every Kiseki device on the bus, so two hosts
//!   on one interface cannot coexist in any case.
//!
//! Inside one process the locks are shared: [`Ownership`] is a counted
//! handle, a second claim of a lock the process already holds returns the
//! same handle, and the lock is released when the last handle drops. A
//! long-lived owner (the daemon) keeps its handles across closes and
//! reopens of the port, so nobody can slip in between.
//!
//! The lock directory is `$KISEKI_LOCK_DIR` if set, else
//! [`DEFAULT_LOCK_DIR`]. It is created world-writable and sticky when
//! missing; when it cannot be used, the claim fails (a process that cannot
//! lock does not open the device). The lock is advisory: it binds Kiseki
//! processes, not other programs.
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

/// Default lock directory (PROPOSED). `/run/lock` is a world-writable,
/// sticky tmpfs on Debian-family systems (Raspberry Pi OS, Ubuntu) and is
/// never aged by temporary-file cleaners.
pub const DEFAULT_LOCK_DIR: &str = "/run/lock/kiseki";

/// Environment variable that overrides [`DEFAULT_LOCK_DIR`]. Every process
/// that can contend for a device must see the same value.
pub const LOCK_DIR_ENV: &str = "KISEKI_LOCK_DIR";

/// Why a device could not be claimed.
#[derive(Debug, thiserror::Error)]
pub enum OwnershipError {
    /// Another process holds the device.
    #[error(
        "{device} is in use by another Kiseki process ({}); stop that process (or send the command to the daemon that owns the printer) and try again",
        owner.as_deref().unwrap_or("owner unknown")
    )]
    InUse {
        /// The device as the caller named it.
        device: String,
        /// `pid N, program` as the owner wrote it, if readable.
        owner: Option<String>,
        /// The lock file.
        lock: PathBuf,
    },
    /// The device path does not resolve (not plugged in, wrong path).
    #[error("{device}: {err}")]
    NotFound {
        /// The device path.
        device: String,
        /// What `stat` said.
        err: std::io::Error,
    },
    /// The lock directory or file cannot be used.
    #[error(
        "cannot lock {device}: lock file {}: {err} (the lock directory must be writable by every Kiseki process; set {LOCK_DIR_ENV} to another directory for all of them)",
        lock.display()
    )]
    LockDir {
        /// The device.
        device: String,
        /// The lock file or directory.
        lock: PathBuf,
        /// The OS error.
        err: std::io::Error,
    },
}

/// A held device lock. Clones share it; the lock is released when the
/// last clone (and every other handle this process took on the same
/// device) is dropped.
#[derive(Debug, Clone)]
pub struct Ownership(#[allow(dead_code)] Arc<Held>);

impl Ownership {
    /// The lock file.
    pub fn lock_path(&self) -> &Path {
        &self.0.path
    }
}

#[derive(Debug)]
struct Held {
    path: PathBuf,
    // Holding the file holds the flock; dropping it closes the descriptor
    // and the kernel releases the lock.
    _file: File,
}

/// Locks this process holds, by lock file.
static HELD: Mutex<Vec<(PathBuf, Weak<Held>)>> = Mutex::new(Vec::new());

/// The lock directory in effect.
pub fn lock_dir() -> PathBuf {
    std::env::var_os(LOCK_DIR_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_LOCK_DIR))
}

/// Lock file name of the serial device at `path` (follows symlinks).
pub fn serial_lock_name(path: &str) -> Result<String, OwnershipError> {
    let m = std::fs::metadata(path).map_err(|err| OwnershipError::NotFound {
        device: path.to_string(),
        err,
    })?;
    Ok(if m.file_type().is_char_device() {
        let r = m.rdev();
        // Linux `major()`/`minor()` of a 64-bit dev_t.
        let major = ((r >> 8) & 0xfff) | ((r >> 32) & !0xfff);
        let minor = (r & 0xff) | ((r >> 12) & !0xff);
        format!("dev-{major}-{minor}.lock")
    } else {
        // Not a device node (tests): the file's identity.
        format!("file-{}-{}.lock", m.dev(), m.ino())
    })
}

/// Lock file name of a CAN interface.
pub fn can_lock_name(iface: &str) -> String {
    format!("can-{}.lock", sanitize(iface))
}

/// Claim the serial device at `path` (any alias of it).
pub fn claim_serial(path: &str) -> Result<Ownership, OwnershipError> {
    let name = serial_lock_name(path)?;
    claim(path, &lock_dir().join(name))
}

/// Lock file name of the USB device with id `id`.
pub fn usb_id_lock_name(id: &str) -> String {
    format!("usb-{}.lock", sanitize(id))
}

/// Lock file name of CAN device `id` on `iface`.
pub fn can_device_lock_name(iface: &str, id: &str) -> String {
    format!("can-{}-id-{}.lock", sanitize(iface), sanitize(id))
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        // Never a path component of its own.
        .replace("..", "__")
}

/// Claim CAN interface `iface`.
pub fn claim_can(iface: &str) -> Result<Ownership, OwnershipError> {
    claim(
        &format!("CAN interface `{iface}`"),
        &lock_dir().join(can_lock_name(iface)),
    )
}

fn lock_err(device: &str, lock: &Path, err: std::io::Error) -> OwnershipError {
    OwnershipError::LockDir {
        device: device.to_string(),
        lock: lock.to_path_buf(),
        err,
    }
}

/// Claim the lock file `lock` for `device` (the name used in errors).
pub fn claim(device: &str, lock: &Path) -> Result<Ownership, OwnershipError> {
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    held.retain(|(_, w)| w.strong_count() > 0);
    if let Some(h) = held
        .iter()
        .find(|(p, _)| p == lock)
        .and_then(|(_, w)| w.upgrade())
    {
        return Ok(Ownership(h));
    }
    let file = open_lock_file(lock).map_err(|e| lock_err(device, lock, e))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(OwnershipError::InUse {
                device: device.to_string(),
                owner: read_owner(&file),
                lock: lock.to_path_buf(),
            });
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(lock_err(device, lock, e)),
    }
    write_owner(&file);
    let h = Arc::new(Held {
        path: lock.to_path_buf(),
        _file: file,
    });
    held.push((lock.to_path_buf(), Arc::downgrade(&h)));
    Ok(Ownership(h))
}

/// Open (or create) the lock file read-write. An existing file is opened
/// without `O_CREAT`: in a sticky world-writable directory the kernel
/// (`fs.protected_regular`) refuses `O_CREAT` on another user's file.
fn open_lock_file(lock: &Path) -> std::io::Result<File> {
    match OpenOptions::new().read(true).write(true).open(lock) {
        Ok(f) => return Ok(f),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    if let Some(dir) = lock.parent()
        && !dir.exists()
    {
        std::fs::create_dir_all(dir)?;
        // Every user's Kiseki processes must be able to add lock files.
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o1777));
    }
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o666)
        .open(lock)
    {
        Ok(f) => {
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o666));
            Ok(f)
        }
        // Created by another process just now.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            OpenOptions::new().read(true).write(true).open(lock)
        }
        Err(e) => Err(e),
    }
}

/// Record this process as the owner (best effort: the lock, not the text,
/// is what excludes).
fn write_owner(mut f: &File) {
    let prog = std::env::args_os()
        .next()
        .map(PathBuf::from)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "unknown program".into());
    let _ = f.set_len(0);
    let _ = f.seek(SeekFrom::Start(0));
    let _ = writeln!(f, "pid {}, {prog}", std::process::id());
}

fn read_owner(mut f: &File) -> Option<String> {
    let mut s = String::new();
    f.seek(SeekFrom::Start(0)).ok()?;
    f.take(256).read_to_string(&mut s).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Claim every device in `claims` in a fixed order (sorted by lock file),
/// all or nothing: on a refusal the locks taken by this call are released
/// again (locks the process already held stay held). Claims never block,
/// so two processes claiming overlapping sets cannot deadlock.
pub fn claim_all(claims: &[Claim]) -> Result<Vec<Ownership>, OwnershipError> {
    claim_all_in(&lock_dir(), claims)
}

/// [`claim_all`] with lock files in `dir`.
pub fn claim_all_in(dir: &Path, claims: &[Claim]) -> Result<Vec<Ownership>, OwnershipError> {
    let mut keyed: Vec<(PathBuf, String)> = Vec::new();
    for c in claims {
        let (name, device) = match c {
            Claim::Serial(p) => (serial_lock_name(p)?, p.clone()),
            Claim::Can(i) => (can_lock_name(i), format!("CAN interface `{i}`")),
            Claim::UsbId(id) => (usb_id_lock_name(id), format!("USB device `{id}`")),
            Claim::CanDevice { interface, id } => (
                can_device_lock_name(interface, id),
                format!("CAN device `{id}` on `{interface}`"),
            ),
        };
        let lock = dir.join(name);
        if !keyed.iter().any(|(l, _)| *l == lock) {
            keyed.push((lock, device));
        }
    }
    keyed.sort();
    // Taken in order; on an error the vector drops, releasing what this
    // call took (handles shared with earlier holders keep those).
    keyed
        .iter()
        .map(|(lock, device)| claim(device, lock))
        .collect()
}

/// One device to claim with [`claim_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// A serial device path (any alias).
    Serial(String),
    /// A CAN interface.
    Can(String),
    /// A USB device by id (held whether or not it is plugged in).
    UsbId(String),
    /// A CAN device by interface and id (held whether or not it is on the
    /// bus).
    CanDevice {
        /// Interface.
        interface: String,
        /// Device id.
        id: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// A fork shares the parent's open descriptors (and their flocks)
    /// until the child's exec closes them: the test that spawns a child
    /// and the ones that assert an exact release instant do not overlap.
    static FORK: Mutex<()> = Mutex::new(());
    fn no_fork() -> std::sync::MutexGuard<'static, ()> {
        FORK.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kiseki-owner-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A descriptor of our own outside the registry (stands in for another
    /// process: flock locks of two open files conflict even in one process).
    fn foreign(lock: &Path) -> File {
        let f = open_lock_file(lock).unwrap();
        f.try_lock().unwrap();
        f
    }

    #[test]
    fn contention_names_the_owner_and_release_on_drop() {
        let _g = no_fork();
        let d = tmp("contend");
        let lock = d.join("x.lock");
        let other = foreign(&lock);
        {
            let mut w = &other;
            w.set_len(0).unwrap();
            writeln!(w, "pid 4242, kiseki-daemon").unwrap();
        }
        let e = claim("/dev/ttyX", &lock).unwrap_err();
        let s = e.to_string();
        assert!(matches!(e, OwnershipError::InUse { .. }), "{s}");
        assert!(
            s.contains("/dev/ttyX is in use") && s.contains("pid 4242, kiseki-daemon"),
            "{s}"
        );
        drop(other);
        let a = claim("/dev/ttyX", &lock).unwrap();
        // Our pid is recorded for the next contender.
        let mut t = String::new();
        File::open(&lock).unwrap().read_to_string(&mut t).unwrap();
        assert!(
            t.starts_with(&format!("pid {},", std::process::id())),
            "{t}"
        );
        // Shared inside the process; a foreign descriptor is refused.
        let b = claim("/dev/ttyX", &lock).unwrap();
        assert!(open_lock_file(&lock).unwrap().try_lock().is_err());
        drop(a);
        assert!(
            open_lock_file(&lock).unwrap().try_lock().is_err(),
            "b still holds it"
        );
        drop(b);
        assert!(
            open_lock_file(&lock).unwrap().try_lock().is_ok(),
            "released with the last handle"
        );
    }

    #[test]
    fn symlink_aliases_share_one_lock() {
        let d = tmp("alias");
        let dev = d.join("node");
        std::fs::write(&dev, b"").unwrap();
        let link = d.join("by-id-link");
        std::os::unix::fs::symlink(&dev, &link).unwrap();
        assert_eq!(
            serial_lock_name(dev.to_str().unwrap()).unwrap(),
            serial_lock_name(link.to_str().unwrap()).unwrap()
        );
        // A real character device: named by its device number.
        assert_eq!(serial_lock_name("/dev/null").unwrap(), "dev-1-3.lock");
        assert!(matches!(
            serial_lock_name(d.join("absent").to_str().unwrap()),
            Err(OwnershipError::NotFound { .. })
        ));
    }

    #[test]
    fn claim_all_is_all_or_nothing_and_sorted() {
        let _g = no_fork();
        let d = tmp("all");
        let a = d.join("a");
        let b = d.join("b");
        std::fs::write(&a, b"").unwrap();
        std::fs::write(&b, b"").unwrap();
        let locks = d.join("locks");
        let cl = |p: &Path| Claim::Serial(p.to_str().unwrap().to_string());
        let la = locks.join(serial_lock_name(a.to_str().unwrap()).unwrap());
        let lb = locks.join(serial_lock_name(b.to_str().unwrap()).unwrap());
        std::fs::create_dir_all(&locks).unwrap();
        let held_b = foreign(&lb);
        let r = claim_all_in(&locks, &[cl(&b), cl(&a)]);
        assert!(matches!(r, Err(OwnershipError::InUse { .. })));
        // Nothing of the failed call stays held.
        assert!(open_lock_file(&la).unwrap().try_lock().is_ok());
        drop(held_b);
        let all = claim_all_in(&locks, &[cl(&b), cl(&a), cl(&a)]).unwrap();
        assert_eq!(all.len(), 2);
        let mut sorted = vec![la.clone(), lb.clone()];
        sorted.sort();
        assert_eq!(
            all.iter()
                .map(|o| o.lock_path().to_path_buf())
                .collect::<Vec<_>>(),
            sorted
        );
    }

    #[test]
    fn identity_locks_need_no_device_and_hold_several_ids() {
        let _g = no_fork();
        let d = tmp("ident");
        let both = claim_all_in(
            &d,
            &[
                Claim::UsbId("usb-Kiseki_new-if00".into()),
                Claim::UsbId("usb-Kiseki_old-if00".into()),
                Claim::CanDevice {
                    interface: "can0".into(),
                    id: "ebb/../x".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(both.len(), 3);
        for o in &both {
            assert_eq!(o.lock_path().parent().unwrap(), d, "stays in the lock dir");
            assert!(open_lock_file(o.lock_path()).unwrap().try_lock().is_err());
        }
        assert_eq!(
            can_device_lock_name("can0", "ebb/../x"),
            "can-can0-id-ebb____x.lock"
        );
        drop(both);
        assert!(
            open_lock_file(&d.join(usb_id_lock_name("usb-Kiseki_old-if00")))
                .unwrap()
                .try_lock()
                .is_ok()
        );
    }

    #[test]
    fn missing_lock_dir_is_created_and_unusable_dir_refuses() {
        let d = tmp("dir");
        let lock = d.join("sub").join("x.lock");
        drop(claim("dev", &lock).unwrap());
        let mode = std::fs::metadata(d.join("sub"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o1777);
        let e = claim("dev", Path::new("/proc/kiseki-no-such-dir/x.lock")).unwrap_err();
        assert!(matches!(e, OwnershipError::LockDir { .. }), "{e}");
        assert!(e.to_string().contains(LOCK_DIR_ENV), "{e}");
    }

    /// Helper run as a child process by `released_when_the_owner_dies`.
    #[test]
    fn child_holder() {
        let Some(lock) = std::env::var_os("KISEKI_OWNER_TEST_CHILD") else {
            return;
        };
        let _o = claim("dev", Path::new(&lock)).unwrap();
        println!("locked");
        let mut s = String::new();
        // Holds until killed (stdin never closes before the kill).
        let _ = std::io::stdin().read_to_string(&mut s);
    }

    #[test]
    fn released_when_the_owner_dies() {
        let _g = no_fork();
        let d = tmp("death");
        let lock = d.join("x.lock");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "owner::tests::child_holder",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("KISEKI_OWNER_TEST_CHILD", &lock)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // Wait (blocking read, no timing) for the child's "locked" line.
        let mut out = child.stdout.take().unwrap();
        let mut seen = Vec::new();
        let mut b = [0u8; 1];
        while !String::from_utf8_lossy(&seen).contains("locked") {
            assert_eq!(out.read(&mut b).unwrap(), 1, "child exited before locking");
            seen.push(b[0]);
        }
        let e = claim("dev", &lock).unwrap_err();
        let pid = child.id();
        assert!(e.to_string().contains(&format!("pid {pid},")), "{e}");
        child.kill().unwrap();
        child.wait().unwrap();
        claim("dev", &lock).expect("lock released by the kernel when its owner was killed");
    }
}
