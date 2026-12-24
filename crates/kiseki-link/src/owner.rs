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
//! Only hosts lock: a simulated device (`ks-sim`) takes no lock.
//!
//! What is locked:
//!
//! * a device by its identity, independent of any port: a USB device by
//!   its id (`usb-<id>.lock`, the id a config's `link id=` gives), a CAN
//!   device by interface and id (`can-<interface>-id-<id>.lock`). An
//!   identity lock is held whether or not a port is open and whether or
//!   not the device is plugged in, so an owner keeps a board while it is
//!   absent or re-enumerates (a reset, a bootloader, a firmware flash that
//!   may rename it: the owner holds the old and the new id at once);
//! * a serial device node by its device number (`st_rdev` of the node the
//!   path resolves to), so `/dev/ttyACM0`, a `/dev/serial/by-id` link and
//!   any other alias contend on one lock (`dev-<major>-<minor>.lock`);
//! * and with every serial node, the USB identity of the board behind it,
//!   found without talking to the device ([`usb_ids_of_node`]: the kernel's
//!   sysfs attributes of the tty's USB device, and the `/dev/serial/by-id`
//!   links that resolve to the node). So whoever opens a board by any path
//!   also contends on its identity lock: a board another process owns by
//!   id is refused under every name, also while its owner has no port open
//!   (the board absent, back as another `ttyACM*`, the daemon between two
//!   retries). A node with a USB identity is locked only while its port is
//!   open ([`Ownership::persistent`] is false): the identity is what an
//!   owner keeps, so another board that later gets the same `ttyACM*`
//!   number is not blocked. A node without one (a pty, a non-USB tty)
//!   keeps its node lock;
//! * a CAN interface as a whole (`can-<interface>.lock`): host discovery
//!   resets the node ids of every Kiseki device on the bus, so two hosts
//!   on one interface cannot coexist in any case.
//!
//! Inside one process the locks are shared: [`Ownership`] is a counted
//! handle, a second claim of a lock the process already holds returns the
//! same lock, and the lock is released when the last handle drops.
//!
//! The lock directory is the override set by [`set_lock_dir`] (tests),
//! else `$KISEKI_LOCK_DIR` if set, else [`DEFAULT_LOCK_DIR`] if usable,
//! else the per-user `$XDG_RUNTIME_DIR/kiseki` ([`resolve_lock_dir`]). Threat model
//! (PROPOSED): local users of a shared machine. Kiseki never damages a file
//! through the lock directory: the directory must be a real directory
//! (not a symbolic link) owned by root or the current user, sticky if it is group- or
//! world-writable; a lock file is opened without following a symbolic
//! link (`O_NOFOLLOW`), must be a regular file with one link, is written
//! only after its lock is held and only while the path still names the
//! locked file. Denial of service stays possible: another local user can
//! hold or pre-create lock files, or create the directory first. The lock
//! is advisory: it binds Kiseki processes, not other programs.
use nix::libc;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

/// Lock directory of root's processes (user decision 2026-12-02; other
/// users use `$XDG_RUNTIME_DIR/kiseki`, [`resolve_lock_dir`]). `/run/lock`
/// is a tmpfs never aged by temporary-file cleaners; root creates the
/// directory `0755` on first use.
pub const DEFAULT_LOCK_DIR: &str = "/run/lock/kiseki";

/// Environment variable that overrides [`DEFAULT_LOCK_DIR`]. Every process
/// that can contend for a device must see the same value.
pub const LOCK_DIR_ENV: &str = "KISEKI_LOCK_DIR";

/// Where udev links USB serial devices by their identity.
pub const USB_BY_ID_DIR: &str = "/dev/serial/by-id";
/// Name prefix udev gives a Kiseki device (manufacturer `Kiseki`, product
/// `Kiseki device`, then the serial number = device id).
pub const USB_NAME_PREFIX: &str = "usb-Kiseki_Kiseki_device_";
/// Suffix of the CDC-ACM interface of an image without a CAN bridge (the
/// CDC interfaces come first).
pub const USB_NAME_SUFFIX: &str = "-if00";
/// Suffix of the CDC-ACM interface of a CAN bridge image: its gs_usb
/// interface is interface 0, the CDC interfaces follow
/// (user decision 2026-12-08).
pub const USB_NAME_SUFFIX_BRIDGE: &str = "-if01";
/// Every suffix a Kiseki device's tty can have.
pub const USB_NAME_SUFFIXES: &[&str] = &[USB_NAME_SUFFIX, USB_NAME_SUFFIX_BRIDGE];
/// The USB manufacturer string of every Kiseki image.
pub const USB_MANUFACTURER: &str = "Kiseki";

/// The device id in a `/dev/serial/by-id` entry name, if it is a Kiseki
/// device. The one mapping from a USB name to a device id: the by-id
/// lookup and the identity of a node ([`usb_ids_of_node`]) both use it.
/// Both tty suffixes count ([`USB_NAME_SUFFIXES`]): `-if00` for a plain
/// image, `-if01` for a CAN bridge image. Nothing here looks at the USB
/// VID:PID (bridge images present another one).
pub fn usb_id_of(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(USB_NAME_PREFIX)?;
    USB_NAME_SUFFIXES
        .iter()
        .find_map(|s| rest.strip_suffix(s))
        .filter(|s| !s.is_empty())
}

/// A network interface as sysfs shows it, for the CAN bridge check
/// ([`net_interface`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetInterface {
    /// `/sys/class/net/<if>` exists.
    pub present: bool,
    /// Administratively up (`IFF_UP` in its `flags`).
    pub up: bool,
    /// The USB device the interface belongs to (`None`: no USB device
    /// behind it: a `vcan`, a SPI controller, or absent).
    pub usb: Option<UsbStrings>,
}

/// The strings of a USB device (sysfs attributes; empty when absent).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsbStrings {
    /// `manufacturer`.
    pub manufacturer: String,
    /// `product`.
    pub product: String,
    /// `serial` (a Kiseki device's id).
    pub serial: String,
}

impl UsbStrings {
    /// The Kiseki device id, if the manufacturer is Kiseki's.
    pub fn kiseki_id(&self) -> Option<&str> {
        (self.manufacturer == USB_MANUFACTURER && !self.serial.is_empty())
            .then_some(self.serial.as_str())
    }
}

impl std::fmt::Display for UsbStrings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = |v: &str| {
            if v.is_empty() {
                "(none)".to_string()
            } else {
                format!("`{v}`")
            }
        };
        write!(
            f,
            "manufacturer {}, product {}, serial {}",
            s(&self.manufacturer),
            s(&self.product),
            s(&self.serial)
        )
    }
}

/// Network interface `iface` from `<sys>/class/net/<iface>`: whether it
/// exists and is up, and the strings of the USB device it belongs to (the
/// first ancestor of `<iface>/device` with an `idVendor`: for a gs_usb
/// interface the USB device whose interface 0 it is). Nothing is opened but
/// sysfs attribute files; the VID:PID is not read.
pub fn net_interface(sys: &Path, iface: &str) -> NetInterface {
    if iface.is_empty() || iface.contains('/') || iface == "." || iface == ".." {
        return NetInterface::default();
    }
    let dir = sys.join("class/net").join(iface);
    if !dir.exists() {
        return NetInterface::default();
    }
    let up = attr(&dir, "flags")
        .and_then(|f| u64::from_str_radix(f.trim_start_matches("0x"), 16).ok())
        .is_some_and(|f| f & 0x1 != 0);
    let usb = std::fs::canonicalize(dir.join("device"))
        .ok()
        .and_then(|d| {
            let root = std::fs::canonicalize(sys).ok()?;
            d.ancestors()
                .take_while(|a| a.starts_with(&root) && *a != root)
                .find(|a| a.join("idVendor").is_file())
                .map(Path::to_path_buf)
        })
        .map(|d| UsbStrings {
            manufacturer: attr(&d, "manufacturer").unwrap_or_default(),
            product: attr(&d, "product").unwrap_or_default(),
            serial: attr(&d, "serial").unwrap_or_default(),
        });
    NetInterface {
        present: true,
        up,
        usb,
    }
}

/// Every network interface under `<sys>/class/net` whose USB device is a
/// Kiseki device (manufacturer `Kiseki`): (interface, device id, up),
/// sorted by interface. The CAN bridges of `ks-device devices`.
pub fn kiseki_net_interfaces(sys: &Path) -> Vec<(String, String, bool)> {
    let mut v: Vec<(String, String, bool)> = std::fs::read_dir(sys.join("class/net"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n = net_interface(sys, &name);
            let id = n.usb.as_ref()?.kiseki_id()?.to_string();
            Some((name, id, n.up))
        })
        .collect();
    v.sort();
    v
}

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
        /// `pid N, program` as the owner recorded it, if readable.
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
    /// The node at the path changed (a board unplugged and another one, or
    /// the same one re-enumerated, took the name) between the claim and the
    /// open, every time it was tried; nothing was written to it.
    #[error(
        "{device} changed while it was being opened (the board was re-plugged or reset?); nothing was sent to it; try again"
    )]
    Changed {
        /// The device path.
        device: String,
    },
    /// The lock directory or file cannot be used.
    #[error(
        "cannot lock {device}: lock file {}: {err} (the lock directory must be a directory owned by root or this user, sticky if group- or world-writable, and writable by every Kiseki process; set {LOCK_DIR_ENV} to another directory for all of them)",
        lock.display()
    )]
    LockDir {
        /// The device.
        device: String,
        /// The lock file or directory.
        lock: PathBuf,
        /// The OS error or why the directory or file was refused.
        err: std::io::Error,
    },
}

/// A held device lock. Clones share it; the lock is released when the
/// last clone (and every other handle this process took on the same
/// device) is dropped.
#[derive(Debug, Clone)]
pub struct Ownership {
    held: Arc<Held>,
    persistent: bool,
}

impl Ownership {
    /// The lock file.
    pub fn lock_path(&self) -> &Path {
        &self.held.path
    }

    /// Whether a long-lived owner keeps this lock while the device's port
    /// is closed: true for identity locks, CAN interfaces and nodes without
    /// a USB identity; false for the node of a USB device (whose identity
    /// lock is what is kept, so the node number can go to another board).
    pub fn persistent(&self) -> bool {
        self.persistent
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

/// Process-wide lock directory override ([`set_lock_dir`]).
static DIR_OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Set (or with `None` clear) a lock directory for this process that wins
/// over `$KISEKI_LOCK_DIR` and the default. For tests: see
/// [`private_lock_dir_for_tests`].
pub fn set_lock_dir(dir: Option<PathBuf>) {
    *DIR_OVERRIDE.lock().unwrap_or_else(|p| p.into_inner()) = dir;
}

/// The one helper every test that opens a device path uses: a lock
/// directory private to this test process (created on first use, under
/// the system temporary directory), set as this process's lock directory.
/// Pass it to child processes as `$KISEKI_LOCK_DIR`. Tests never touch
/// the system lock directory.
pub fn private_lock_dir_for_tests() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let d = DIR
        .get_or_init(|| {
            let d = std::env::temp_dir().join(format!("kiseki-test-locks-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&d);
            // Not group-writable whatever the umask (the lock directory rule).
            let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755));
            d
        })
        .clone();
    set_lock_dir(Some(d.clone()));
    d
}

/// The lock directory in effect: the test override ([`set_lock_dir`]),
/// else [`resolve_lock_dir`] of `$KISEKI_LOCK_DIR`, [`DEFAULT_LOCK_DIR`]
/// and `$XDG_RUNTIME_DIR`.
pub fn lock_dir() -> PathBuf {
    if let Some(d) = DIR_OVERRIDE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
    {
        return d;
    }
    let env = std::env::var_os(LOCK_DIR_ENV);
    let runtime = std::env::var_os(RUNTIME_DIR_ENV);
    resolve_lock_dir(
        env.as_deref(),
        Path::new(DEFAULT_LOCK_DIR),
        runtime.as_deref(),
    )
}

/// The per-user base directory of the fallback ([`resolve_lock_dir`]).
pub const RUNTIME_DIR_ENV: &str = "XDG_RUNTIME_DIR";

/// Name of the per-user lock directory inside `$XDG_RUNTIME_DIR`.
pub const RUNTIME_LOCK_SUBDIR: &str = "kiseki";

/// Per-user lock directories [`resolve_lock_dir`] returned, with the
/// `$XDG_RUNTIME_DIR` they came from. A claim there checks the directory
/// again (created `0700` if missing, the directory rule) and is refused,
/// with `$KISEKI_LOCK_DIR` named as the way out, if it is unusable. Only
/// fixed facts are kept, so a resolution in another thread never changes
/// what a claim does.
static USER_DIRS: Mutex<Vec<(PathBuf, Option<PathBuf>)>> = Mutex::new(Vec::new());

fn user_dir_base(dir: &Path) -> Option<Option<PathBuf>> {
    USER_DIRS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .find(|(d, _)| d == dir)
        .map(|(_, r)| r.clone())
}

/// Resolve the lock directory (user decision 2026-12-02), by user, with
/// the base paths given (tests pass temporary ones):
///
/// 1. `env` (`$KISEKI_LOCK_DIR`) if set and not empty, as it is: an
///    unusable one is refused at the claim, never replaced;
/// 2. else for root (effective uid 0): `system` (`/run/lock/kiseki`),
///    created `0755` if missing, the directory rule; unusable is refused;
/// 3. else `runtime/kiseki` (`$XDG_RUNTIME_DIR/kiseki`): `runtime` must be
///    absolute and a real directory owned by this user; `kiseki` is created
///    `0700` if missing and must pass the directory rule; unusable (or
///    `$XDG_RUNTIME_DIR` unset) is refused at the claim. A process that is
///    not root never looks at `system`.
///
/// A root process and one that is not do not see each other's locks
/// (accepted: printers are not shared between users).
pub fn resolve_lock_dir(
    env: Option<&std::ffi::OsStr>,
    system: &Path,
    runtime: Option<&std::ffi::OsStr>,
) -> PathBuf {
    resolve_lock_dir_as(nix::unistd::geteuid().as_raw(), env, system, runtime)
}

/// [`resolve_lock_dir`] for user `me`.
fn resolve_lock_dir_as(
    me: u32,
    env: Option<&std::ffi::OsStr>,
    system: &Path,
    runtime: Option<&std::ffi::OsStr>,
) -> PathBuf {
    if let Some(e) = env.filter(|v| !v.is_empty()) {
        return PathBuf::from(e);
    }
    if me == 0 {
        return system.to_path_buf();
    }
    let runtime = runtime.filter(|v| !v.is_empty()).map(PathBuf::from);
    // Unset: a name no claim can use; the claim refuses with the reason.
    let d = runtime
        .as_deref()
        .unwrap_or(Path::new("$XDG_RUNTIME_DIR"))
        .join(RUNTIME_LOCK_SUBDIR);
    let mut v = USER_DIRS.lock().unwrap_or_else(|p| p.into_inner());
    v.retain(|(x, _)| *x != d);
    v.push((d.clone(), runtime));
    d
}

/// `runtime/kiseki` for user `me`, created `0700` if missing, checked.
fn runtime_lock_dir(runtime: Option<&Path>, me: u32) -> Result<PathBuf, String> {
    let base = runtime
        .filter(|v| !v.as_os_str().is_empty())
        .ok_or_else(|| format!("${RUNTIME_DIR_ENV} is not set"))?;
    if !base.is_absolute() {
        return Err(format!(
            "${RUNTIME_DIR_ENV} ({}) is not absolute",
            base.display()
        ));
    }
    let m = std::fs::symlink_metadata(base).map_err(|e| format!("{}: {e}", base.display()))?;
    if !m.is_dir() || m.uid() != me {
        return Err(format!(
            "{} is not a directory owned by this user",
            base.display()
        ));
    }
    let d = base.join(RUNTIME_LOCK_SUBDIR);
    match std::fs::DirBuilder::new().mode(0o700).create(&d) {
        Ok(()) => {
            let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("{}: {e}", d.display())),
    }
    check_dir(&d, me).map_err(|e| e.to_string())?;
    Ok(d)
}

/// Linux `major()`/`minor()` of a 64-bit dev_t.
fn major_minor(r: u64) -> (u64, u64) {
    (
        ((r >> 8) & 0xfff) | ((r >> 32) & !0xfff),
        (r & 0xff) | ((r >> 12) & !0xff),
    )
}

/// Lock file name of the serial device at `path` (follows symlinks).
pub fn serial_lock_name(path: &str) -> Result<String, OwnershipError> {
    let m = std::fs::metadata(path).map_err(|err| OwnershipError::NotFound {
        device: path.to_string(),
        err,
    })?;
    Ok(NodeKey::of(&m).lock_name())
}

/// What names a node: a character device by its device number, anything
/// else (a plain file in tests) by (filesystem, inode).
#[derive(Debug, Clone, Copy)]
pub struct NodeKey {
    char_rdev: Option<u64>,
    dev: u64,
    ino: u64,
}

impl NodeKey {
    /// The key of a `stat` result (of a path, or of an open file).
    pub fn of(m: &std::fs::Metadata) -> Self {
        NodeKey {
            char_rdev: m.file_type().is_char_device().then(|| m.rdev()),
            dev: m.dev(),
            ino: m.ino(),
        }
    }

    /// The key of the file open as `fd` in this process (`stat` of
    /// `/proc/self/fd/N`, which resolves to the open file itself, not to
    /// whatever its path names now).
    pub fn of_fd(fd: std::os::fd::RawFd) -> std::io::Result<Self> {
        std::fs::metadata(format!("/proc/self/fd/{fd}")).map(|m| Self::of(&m))
    }

    /// Whether two keys name the same node.
    pub fn same(&self, o: &NodeKey) -> bool {
        match (self.char_rdev, o.char_rdev) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.dev == o.dev && self.ino == o.ino,
            _ => false,
        }
    }

    fn lock_name(&self) -> String {
        match self.char_rdev {
            Some(r) => {
                let (major, minor) = major_minor(r);
                format!("dev-{major}-{minor}.lock")
            }
            // Not a device node (tests): the file's identity.
            None => format!("file-{}-{}.lock", self.dev, self.ino),
        }
    }
}

/// Where [`usb_ids_of_node`] looks: the sysfs root and the by-id
/// directory (injectable for tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityRoots {
    /// sysfs (`/sys`).
    pub sys: PathBuf,
    /// The udev by-id directory ([`USB_BY_ID_DIR`]).
    pub by_id: PathBuf,
}

impl Default for IdentityRoots {
    fn default() -> Self {
        IdentityRoots {
            sys: PathBuf::from("/sys"),
            by_id: PathBuf::from(USB_BY_ID_DIR),
        }
    }
}

/// Process-wide identity roots override ([`set_identity_roots`]).
static ROOTS_OVERRIDE: Mutex<Option<IdentityRoots>> = Mutex::new(None);

/// Set (or with `None` clear) the sysfs and by-id roots this process
/// reads node identities from. For tests (a fake by-id directory).
pub fn set_identity_roots(roots: Option<IdentityRoots>) {
    *ROOTS_OVERRIDE.lock().unwrap_or_else(|p| p.into_inner()) = roots;
}

/// Test-only environment variables naming a fake by-id directory and a
/// fake sysfs root, so a test can give a pty a USB identity in a child
/// process (the real `ks-printer` or `ks-device`). Read only by debug builds
/// (`debug_assertions`): a release build ignores them, so they cannot
/// change which locks an installed binary takes.
pub const TEST_BY_ID_ENV: &str = "KISEKI_TEST_BY_ID_DIR";
/// See [`TEST_BY_ID_ENV`].
pub const TEST_SYS_ENV: &str = "KISEKI_TEST_SYS_DIR";

/// The identity roots in effect: [`set_identity_roots`], else (debug
/// builds only) [`TEST_BY_ID_ENV`] / [`TEST_SYS_ENV`], else the system's.
pub fn identity_roots() -> IdentityRoots {
    if let Some(r) = ROOTS_OVERRIDE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
    {
        return r;
    }
    #[allow(unused_mut)]
    let mut r = IdentityRoots::default();
    #[cfg(debug_assertions)]
    {
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        if let Some(d) = env(TEST_BY_ID_ENV) {
            r.by_id = PathBuf::from(d);
        }
        if let Some(d) = env(TEST_SYS_ENV) {
            r.sys = PathBuf::from(d);
        }
    }
    r
}

/// A sysfs attribute, trimmed.
fn attr(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name))
        .ok()
        .map(|s| s.trim().to_string())
}

/// A USB string as udev puts it into a by-id name: surrounding white space
/// removed, each run of white space one `_`, any other character outside
/// ASCII letters, digits and `#+-.:=@_` replaced by `_`.
fn udev_name_part(s: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.trim().chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space {
            out.push('_');
            space = false;
        }
        out.push(if c.is_ascii_alphanumeric() || "#+-.:=@_".contains(c) {
            c
        } else {
            '_'
        });
    }
    out
}

/// The by-id style name of the USB interface behind the character device
/// `rdev`, read from sysfs (`<sys>/dev/char/<major>:<minor>` up to the
/// interface's `bInterfaceNumber` and the device's `manufacturer`,
/// `product` and `serial`). The device is the first ancestor of the
/// interface that is a USB device (has `idVendor`); one without a `serial`
/// has no name (never its hub's). Nothing is opened but sysfs attribute
/// files.
fn sysfs_usb_name(sys: &Path, rdev: u64) -> Option<String> {
    let (major, minor) = major_minor(rdev);
    let node = std::fs::canonicalize(sys.join("dev/char").join(format!("{major}:{minor}"))).ok()?;
    let sys = std::fs::canonicalize(sys).ok()?;
    let mut iface: Option<String> = None;
    for dir in node.ancestors() {
        if !dir.starts_with(&sys) || dir == sys {
            break;
        }
        if iface.is_none() {
            iface = attr(dir, "bInterfaceNumber");
            continue;
        }
        if dir.join("idVendor").exists() {
            let serial = attr(dir, "serial")?;
            let iface = iface?;
            return Some(format!(
                "usb-{}_{}_{}-if{}",
                udev_name_part(&attr(dir, "manufacturer").unwrap_or_default()),
                udev_name_part(&attr(dir, "product").unwrap_or_default()),
                udev_name_part(&serial),
                iface
            ));
        }
    }
    None
}

/// The Kiseki device ids of the USB board behind the serial node at
/// `path`, found without talking to the device: from sysfs (the kernel's
/// own record of the tty's USB device: present as soon as the node is,
/// with or without udev) and from the by-id links that resolve to the
/// same node (udev's record). Both are mapped to an id by [`usb_id_of`].
/// Empty for a pty, a non-USB tty, a board that is not a Kiseki device
/// (a bootloader) and a path that does not resolve.
pub fn usb_ids_of_node(roots: &IdentityRoots, path: &str) -> Vec<String> {
    match std::fs::metadata(path) {
        Ok(m) => usb_ids_of_key(roots, &NodeKey::of(&m)),
        Err(_) => Vec::new(),
    }
}

/// [`usb_ids_of_node`] of the node `node` (from its device number, so it
/// can be asked of an open file: [`NodeKey::of_fd`]).
pub fn usb_ids_of_key(roots: &IdentityRoots, node: &NodeKey) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(rdev) = node.char_rdev
        && let Some(name) = sysfs_usb_name(&roots.sys, rdev)
        && let Some(id) = usb_id_of(&name)
    {
        ids.push(id.to_string());
    }
    if let Ok(rd) = std::fs::read_dir(&roots.by_id) {
        for e in rd.flatten() {
            if let Ok(name) = e.file_name().into_string()
                && let Some(id) = usb_id_of(&name)
                && std::fs::metadata(e.path()).is_ok_and(|m| NodeKey::of(&m).same(node))
            {
                ids.push(id.to_string());
            }
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

/// Lock file name of a CAN interface.
pub fn can_lock_name(iface: &str) -> String {
    format!("can-{}.lock", sanitize(iface))
}

/// Claim the serial device at `path` (any alias of it) and the USB
/// identity of the board behind it, all or nothing.
pub fn claim_serial(path: &str) -> Result<Vec<Ownership>, OwnershipError> {
    claim_all(&[Claim::Serial(path.to_string())])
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

fn refused(why: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, why)
}

/// How often a claim retries when the lock file it locked was replaced or
/// removed under it before it could check.
const REPLACED_RETRIES: usize = 4;

/// Claim the lock file `lock` for `device` (the name used in errors).
pub fn claim(device: &str, lock: &Path) -> Result<Ownership, OwnershipError> {
    claim_kind(device, lock, true)
}

fn claim_kind(device: &str, lock: &Path, persistent: bool) -> Result<Ownership, OwnershipError> {
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    held.retain(|(_, w)| w.strong_count() > 0);
    if let Some(h) = held_by_us(&held, lock) {
        return Ok(Ownership {
            held: h,
            persistent,
        });
    }
    if let Some(dir) = lock.parent() {
        match user_dir_base(dir) {
            Some(runtime) => {
                let me = nix::unistd::geteuid().as_raw();
                runtime_lock_dir(runtime.as_deref(), me).map_err(|why| {
                    lock_err(
                        device,
                        dir,
                        refused(format!(
                            "no usable per-user lock directory: {why}; set ${LOCK_DIR_ENV} to a directory of this user"
                        )),
                    )
                })?;
            }
            None => ensure_dir(dir).map_err(|e| lock_err(device, dir, e))?,
        }
    }
    for _ in 0..REPLACED_RETRIES {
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
        #[cfg(test)]
        tests::after_lock(lock);
        // The path must still name the file we locked: one removed or
        // replaced in between would let a second process lock another file
        // under the same name.
        let mine = file.metadata().map_err(|e| lock_err(device, lock, e))?;
        let now = std::fs::symlink_metadata(lock);
        if !now.is_ok_and(|m| {
            m.file_type().is_file() && m.dev() == mine.dev() && m.ino() == mine.ino()
        }) {
            continue;
        }
        write_owner(&file);
        let h = register(&mut held, lock, file);
        return Ok(Ownership {
            held: h,
            persistent,
        });
    }
    Err(lock_err(
        device,
        lock,
        refused("the lock file was replaced or removed while it was being locked".into()),
    ))
}

/// Record `file`, locked, as this process's lock on `lock`.
fn register(held: &mut Vec<(PathBuf, Weak<Held>)>, lock: &Path, file: File) -> Arc<Held> {
    let h = Arc::new(Held {
        path: lock.to_path_buf(),
        _file: file,
    });
    held.push((lock.to_path_buf(), Arc::downgrade(&h)));
    h
}

/// The live lock this process holds on `lock`, if any.
fn held_by_us(held: &[(PathBuf, Weak<Held>)], lock: &Path) -> Option<Arc<Held>> {
    held.iter()
        .find(|(p, _)| p == lock)
        .and_then(|(_, w)| w.upgrade())
}

/// Whether this process holds the lock file `lock`, through any handle.
pub fn held_here(lock: &Path) -> bool {
    HELD.lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .any(|(p, w)| p == lock && w.strong_count() > 0)
}

/// Create the lock directory if missing, then check it (always: an
/// existing path is never trusted), `0755`: only its creator's processes
/// use it (root's `/run/lock/kiseki`, a user's `$KISEKI_LOCK_DIR`).
fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    let me = nix::unistd::geteuid();
    if let Err(e) = std::fs::symlink_metadata(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e);
        }
        let mode = 0o755;
        match std::fs::DirBuilder::new()
            .recursive(true)
            .mode(mode)
            .create(dir)
        {
            Ok(()) => {
                // Our own directory (checked next): the exact mode, not the
                // umask's. Another process of ours may have made it first.
                if std::fs::symlink_metadata(dir)
                    .is_ok_and(|m| m.is_dir() && m.uid() == me.as_raw())
                {
                    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    check_dir(dir, me.as_raw())
}

/// The lock directory rule: a real directory (not a symbolic link), owned
/// by root or `me`, sticky if group- or world-writable (any other writer
/// could remove a held lock file and split ownership).
fn check_dir(dir: &Path, me: u32) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(dir)?;
    if m.file_type().is_symlink() {
        return Err(refused(format!(
            "{} is a symbolic link, not a directory",
            dir.display()
        )));
    }
    if !m.is_dir() {
        return Err(refused(format!("{} is not a directory", dir.display())));
    }
    if m.uid() != 0 && m.uid() != me {
        return Err(refused(format!(
            "{} is owned by user {}, neither root nor this user ({me})",
            dir.display(),
            m.uid()
        )));
    }
    if m.mode() & 0o022 != 0 && m.mode() & 0o1000 == 0 {
        return Err(refused(format!(
            "{} is group- or world-writable without the sticky bit",
            dir.display()
        )));
    }
    Ok(())
}

/// Open (or create) the lock file read-write, never through a symbolic
/// link (`O_NOFOLLOW`), never as a controlling terminal, closed on exec.
/// An existing file is opened without `O_CREAT`: in a sticky
/// world-writable directory the kernel (`fs.protected_regular`) refuses
/// `O_CREAT` on another user's file. The opened file must be a regular
/// file with one link (a hard link to some other file is refused).
fn open_lock_file(lock: &Path) -> std::io::Result<File> {
    let flags = libc::O_NOFOLLOW | libc::O_NOCTTY | libc::O_CLOEXEC;
    let opened = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(flags)
        .open(lock)
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(flags)
            .mode(0o666)
            .open(lock)
        {
            Ok(f) => {
                let _ = f.set_permissions(std::fs::Permissions::from_mode(0o666));
                Ok(f)
            }
            // Created by another process just now.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(flags)
                .open(lock),
            Err(e) => Err(e),
        },
        r => r,
    };
    let f = opened.map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            refused("is a symbolic link".into())
        } else {
            e
        }
    })?;
    let m = f.metadata()?;
    if !m.file_type().is_file() {
        return Err(refused("is not a regular file".into()));
    }
    if m.nlink() != 1 {
        return Err(refused(format!("has {} hard links", m.nlink())));
    }
    Ok(f)
}

/// Record this process as the owner (best effort: the lock, not the text,
/// is what excludes). Called only with the lock held on a file checked by
/// [`open_lock_file`] that the path still names.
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

/// The owner text as the holder recorded it (printable characters only:
/// the file is writable by any local user).
fn read_owner(mut f: &File) -> Option<String> {
    let mut s = String::new();
    f.seek(SeekFrom::Start(0)).ok()?;
    f.take(256).read_to_string(&mut s).ok()?;
    let s: String = s
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    (!s.is_empty()).then_some(s)
}

/// Claim every device in `claims` in a fixed order (identity locks first,
/// then by lock file),
/// all or nothing: on a refusal the locks taken by this call are released
/// again (locks the process already held stay held). Claims never block,
/// so two processes claiming overlapping sets cannot deadlock. A serial
/// path also claims the USB identity of the board behind it
/// ([`usb_ids_of_node`]).
pub fn claim_all(claims: &[Claim]) -> Result<Vec<Ownership>, OwnershipError> {
    claim_all_with(&lock_dir(), &identity_roots(), claims)
}

/// [`claim_all`] with lock files in `dir`.
pub fn claim_all_in(dir: &Path, claims: &[Claim]) -> Result<Vec<Ownership>, OwnershipError> {
    claim_all_with(dir, &identity_roots(), claims)
}

/// [`claim_all`] with lock files in `dir` and node identities from
/// `roots`.
pub fn claim_all_with(
    dir: &Path,
    roots: &IdentityRoots,
    claims: &[Claim],
) -> Result<Vec<Ownership>, OwnershipError> {
    // (lock, device, persistent)
    let mut keyed: Vec<(PathBuf, String, bool)> = Vec::new();
    let mut add = |lock: PathBuf, device: String, persistent: bool| match keyed
        .iter_mut()
        .find(|(l, _, _)| *l == lock)
    {
        Some(k) => k.2 |= persistent,
        None => keyed.push((lock, device, persistent)),
    };
    for c in claims {
        match c {
            Claim::Serial(p) => {
                let m = std::fs::metadata(p).map_err(|err| OwnershipError::NotFound {
                    device: p.clone(),
                    err,
                })?;
                let node = NodeKey::of(&m);
                let ids = usb_ids_of_key(roots, &node);
                add_serial(dir, p, &node, &ids, &mut add);
            }
            Claim::Can(i) => add(
                dir.join(can_lock_name(i)),
                format!("CAN interface `{i}`"),
                true,
            ),
            Claim::UsbId(id) => add(
                dir.join(usb_id_lock_name(id)),
                format!("USB device `{id}`"),
                true,
            ),
            Claim::CanDevice { interface, id } => add(
                dir.join(can_device_lock_name(interface, id)),
                format!("CAN device `{id}` on `{interface}`"),
                true,
            ),
        }
    }
    claim_keyed(keyed)
}

/// The locks of serial node `node` at `path` with the USB ids `ids`
/// behind it.
fn add_serial(
    dir: &Path,
    path: &str,
    node: &NodeKey,
    ids: &[String],
    add: &mut impl FnMut(PathBuf, String, bool),
) {
    add(dir.join(node.lock_name()), path.to_string(), ids.is_empty());
    for id in ids {
        add(
            dir.join(usb_id_lock_name(id)),
            format!("USB device `{id}` (at {path})"),
            true,
        );
    }
}

/// Take `(lock, device, persistent)` all or nothing, in the fixed order:
/// identity locks (`usb-*`) first, then the rest, each group by name. A
/// process refused on a board's identity therefore never holds that
/// board's node lock, even briefly, against its owner's retry.
fn claim_keyed(mut keyed: Vec<(PathBuf, String, bool)>) -> Result<Vec<Ownership>, OwnershipError> {
    keyed.sort_by(|a, b| {
        let ident = |l: &Path| {
            !l.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("usb-"))
        };
        (ident(&a.0), &a.0).cmp(&(ident(&b.0), &b.0))
    });
    // Taken in order; on an error the vector drops, releasing what this
    // call took (handles shared with earlier holders keep those).
    keyed
        .iter()
        .map(|(lock, device, persistent)| claim_kind(device, lock, *persistent))
        .collect()
}

/// How often [`claim_and_open`] retries when the opened node is not the
/// one it claimed.
pub const CHANGED_RETRIES: usize = 3;

/// Claim the serial node at `path` and the USB identity behind it, then
/// open it with `open`, which returns the opened handle and the key of the
/// node it actually opened ([`NodeKey::of_fd`]); `open` must not write to
/// the device. The open is accepted only if it is the node that was locked
/// and the USB ids recomputed from it are among those claimed: a board
/// unplugged and another one (or the same one re-enumerated) on that name
/// between the claim and the open is not taken as ours. Otherwise the
/// handle is closed, the locks released and the whole claim and open tried
/// again, up to [`CHANGED_RETRIES`] times, then refused
/// ([`OwnershipError::Changed`]).
pub fn claim_and_open<T, E: From<OwnershipError>>(
    path: &str,
    dir: &Path,
    roots: &IdentityRoots,
    mut open: impl FnMut(&str) -> Result<(T, NodeKey), E>,
) -> Result<(Vec<Ownership>, T), E> {
    for _ in 0..CHANGED_RETRIES {
        let m = std::fs::metadata(path).map_err(|err| OwnershipError::NotFound {
            device: path.to_string(),
            err,
        })?;
        let node = NodeKey::of(&m);
        let ids = usb_ids_of_key(roots, &node);
        let mut keyed: Vec<(PathBuf, String, bool)> = Vec::new();
        add_serial(dir, path, &node, &ids, &mut |l, d, p| keyed.push((l, d, p)));
        let owned = claim_keyed(keyed)?;
        let (handle, opened) = open(path)?;
        if opened.same(&node)
            && usb_ids_of_key(roots, &opened)
                .iter()
                .all(|i| ids.contains(i))
        {
            return Ok((owned, handle));
        }
        drop(handle);
        drop(owned);
    }
    Err(OwnershipError::Changed {
        device: path.to_string(),
    }
    .into())
}

/// One device to claim with [`claim_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// A serial device path (any alias), with the USB identity behind it.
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

    type Hook = Box<dyn FnMut(&Path)>;

    thread_local! {
        static AFTER_LOCK: std::cell::RefCell<Option<Hook>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Test hook run by `claim` right after it took the flock.
    pub(super) fn after_lock(lock: &Path) {
        AFTER_LOCK.with(|h| {
            if let Some(f) = h.borrow_mut().as_mut() {
                f(lock)
            }
        });
    }

    fn tmp(name: &str) -> PathBuf {
        // Directories the tests make must pass the lock directory rule
        // (not group-writable) whatever the user's umask.
        nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o022));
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
            writeln!(w, "pid 4242, ks-printer").unwrap();
        }
        let e = claim("/dev/ttyX", &lock).unwrap_err();
        let s = e.to_string();
        assert!(matches!(e, OwnershipError::InUse { .. }), "{s}");
        assert!(
            s.contains("/dev/ttyX is in use") && s.contains("pid 4242, ks-printer"),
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
        // Root and users alike make it their own (0755).
        assert_eq!(mode & 0o7777, 0o755);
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

    /// Review finding 1: a symbolic link planted in the lock directory is
    /// refused and its target neither locked nor written.
    #[test]
    fn a_symlink_in_the_lock_dir_is_refused_and_its_target_untouched() {
        let _g = no_fork();
        let d = tmp("symlink");
        let target = d.join("precious");
        let body = vec![b'x'; 1400];
        std::fs::write(&target, &body).unwrap();
        let locks = d.join("locks");
        std::fs::create_dir(&locks).unwrap();
        let lock = locks.join("usb-x.lock");
        std::os::unix::fs::symlink(&target, &lock).unwrap();
        let e = claim("USB device `x`", &lock).unwrap_err();
        assert!(matches!(e, OwnershipError::LockDir { .. }), "{e}");
        assert!(e.to_string().contains("symbolic link"), "{e}");
        assert_eq!(std::fs::read(&target).unwrap(), body);
        // Not locked either.
        assert!(File::open(&target).unwrap().try_lock().is_ok());
    }

    /// A hard link to another file and a non-regular file are refused.
    #[test]
    fn a_hard_link_or_a_fifo_is_refused() {
        let _g = no_fork();
        let d = tmp("hardlink");
        let target = d.join("precious");
        std::fs::write(&target, b"keep").unwrap();
        let locks = d.join("locks");
        std::fs::create_dir(&locks).unwrap();
        let lock = locks.join("x.lock");
        std::fs::hard_link(&target, &lock).unwrap();
        let e = claim("x", &lock).unwrap_err();
        assert!(e.to_string().contains("hard links"), "{e}");
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        let fifo = locks.join("y.lock");
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let e = claim("y", &fifo).unwrap_err();
        assert!(e.to_string().contains("not a regular file"), "{e}");
    }

    /// The lock directory must be a real directory owned by root or us,
    /// sticky if group- or world-writable; a symlinked directory is refused.
    #[test]
    fn an_unsafe_lock_dir_is_refused() {
        let _g = no_fork();
        let d = tmp("dirs");
        let real = d.join("real");
        std::fs::create_dir(&real).unwrap();
        let link = d.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let e = claim("x", &link.join("x.lock")).unwrap_err();
        assert!(e.to_string().contains("symbolic link"), "{e}");
        assert!(!real.join("x.lock").exists());

        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = claim("x", &real.join("x.lock")).unwrap_err();
        assert!(e.to_string().contains("without the sticky bit"), "{e}");
        assert!(!real.join("x.lock").exists());
        // Delta review 4: group-writable (a shared `dialout` directory)
        // needs the sticky bit too.
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o775)).unwrap();
        let e = claim("x", &real.join("x.lock")).unwrap_err();
        assert!(e.to_string().contains("without the sticky bit"), "{e}");
        assert!(!real.join("x.lock").exists());
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o1775)).unwrap();
        drop(claim("x", &real.join("x.lock")).unwrap());
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o1777)).unwrap();
        drop(claim("x", &real.join("x.lock")).unwrap());

        // Another user's directory (stands in: we are not `me`).
        let me = nix::unistd::geteuid().as_raw();
        let e = check_dir(&real, me.wrapping_add(1)).unwrap_err();
        if me != 0 {
            assert!(e.to_string().contains("neither root nor this user"), "{e}");
        }
        let file = d.join("file");
        std::fs::write(&file, b"").unwrap();
        let e = claim("x", &file.join("x.lock")).unwrap_err();
        assert!(matches!(e, OwnershipError::LockDir { .. }), "{e}");
    }

    /// Review note 8: a lock file removed or replaced between our open and
    /// our lock is not taken as ours; the claim retries on the new file.
    #[test]
    fn a_lock_file_replaced_while_locking_is_retried() {
        let _g = no_fork();
        let d = tmp("replaced");
        let lock = d.join("x.lock");
        let mut first = true;
        AFTER_LOCK.with(|h| {
            *h.borrow_mut() = Some(Box::new(move |l: &Path| {
                if std::mem::take(&mut first) {
                    std::fs::remove_file(l).unwrap();
                }
            }))
        });
        let a = claim("x", &lock);
        AFTER_LOCK.with(|h| *h.borrow_mut() = None);
        let a = a.unwrap();
        // The lock held is the one the path names now.
        assert!(open_lock_file(&lock).unwrap().try_lock().is_err());
        drop(a);
        // Replaced every time: refused, not split.
        AFTER_LOCK.with(|h| {
            *h.borrow_mut() = Some(Box::new(|l: &Path| {
                std::fs::remove_file(l).unwrap();
            }))
        });
        let e = claim("x", &lock);
        AFTER_LOCK.with(|h| *h.borrow_mut() = None);
        assert!(e.unwrap_err().to_string().contains("replaced or removed"));
    }

    /// Review note 9: the lock descriptor is close-on-exec, so a child
    /// process (a program run by the lock's holder, such as `stty`) never holds a lock.
    #[test]
    fn a_child_process_does_not_inherit_a_lock() {
        let _g = no_fork();
        let d = tmp("cloexec");
        let lock = d.join("x.lock");
        let o = claim("x", &lock).unwrap();
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        drop(o);
        let free = open_lock_file(&lock).unwrap().try_lock().is_ok();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(free, "the child holds the lock");
    }

    /// A fake sysfs with a Kiseki board's tty at character device 1:3
    /// (`/dev/null`'s number, so `/dev/null` stands in for its node).
    fn fake_sys(d: &Path, manufacturer: &str, serial: &str) -> PathBuf {
        let sys = d.join("sys");
        let dev = sys.join("devices/pci0000:00/usb1/1-1");
        let tty = dev.join("1-1:1.0/tty/ttyACM9");
        std::fs::create_dir_all(&tty).unwrap();
        std::fs::write(dev.join("idVendor"), "1d50\n").unwrap();
        std::fs::write(dev.join("manufacturer"), format!("{manufacturer}\n")).unwrap();
        std::fs::write(dev.join("product"), "Kiseki device\n").unwrap();
        std::fs::write(dev.join("serial"), format!("{serial}\n")).unwrap();
        std::fs::write(dev.join("1-1:1.0/bInterfaceNumber"), "00\n").unwrap();
        std::fs::create_dir_all(sys.join("dev/char")).unwrap();
        std::os::unix::fs::symlink(
            "../../devices/pci0000:00/usb1/1-1/1-1:1.0/tty/ttyACM9",
            sys.join("dev/char/1:3"),
        )
        .unwrap();
        sys
    }

    #[test]
    fn the_usb_identity_of_a_node_from_sysfs_and_by_id() {
        let d = tmp("ident-node");
        let empty = d.join("empty");
        std::fs::create_dir(&empty).unwrap();
        // sysfs: the kernel's record, no by-id links (udev not run yet).
        let roots = IdentityRoots {
            sys: fake_sys(&d, "Kiseki", "jv4d97r6md1r"),
            by_id: empty.clone(),
        };
        assert_eq!(usb_ids_of_node(&roots, "/dev/null"), ["jv4d97r6md1r"]);
        // Another node number: nothing.
        assert!(usb_ids_of_node(&roots, "/dev/zero").is_empty());
        // Not a Kiseki device (a bootloader, another vendor's board).
        let d2 = tmp("ident-node-other");
        let other = IdentityRoots {
            sys: fake_sys(&d2, "Some Vendor", "123"),
            by_id: empty.clone(),
        };
        assert!(usb_ids_of_node(&other, "/dev/null").is_empty());
        // by-id: udev's links that resolve to the node.
        let by_id = d.join("by-id");
        std::fs::create_dir(&by_id).unwrap();
        let name = format!("{USB_NAME_PREFIX}abc{USB_NAME_SUFFIX}");
        std::os::unix::fs::symlink("/dev/null", by_id.join(&name)).unwrap();
        let zero = format!("{USB_NAME_PREFIX}zzz{USB_NAME_SUFFIX}");
        std::os::unix::fs::symlink("/dev/zero", by_id.join(&zero)).unwrap();
        std::os::unix::fs::symlink("/dev/null", by_id.join("usb-Other_x_1-if00")).unwrap();
        let roots2 = IdentityRoots {
            sys: empty.clone(),
            by_id: by_id.clone(),
        };
        assert_eq!(usb_ids_of_node(&roots2, "/dev/null"), ["abc"]);
        // Through an alias of the node too.
        let alias = d.join("ttyALIAS");
        std::os::unix::fs::symlink("/dev/null", &alias).unwrap();
        assert_eq!(usb_ids_of_node(&roots2, alias.to_str().unwrap()), ["abc"]);
        // Both sources, merged.
        let both = IdentityRoots {
            sys: roots.sys.clone(),
            by_id,
        };
        assert_eq!(usb_ids_of_node(&both, "/dev/null"), ["abc", "jv4d97r6md1r"]);
        // A pty on this machine: no USB identity (sysfs and by-id read
        // only; nothing opened).
        #[cfg(feature = "serial")]
        {
            let (_m, s) = serialport::TTYPort::pair().unwrap();
            let s = serialport::SerialPort::name(&s).unwrap();
            assert!(usb_ids_of_node(&IdentityRoots::default(), &s).is_empty());
        }
        assert!(usb_ids_of_node(&roots, "/nonexistent/tty").is_empty());
    }

    /// Delta review 2: the device level is the first ancestor that is a
    /// USB device; one without a `serial` has no identity, even when the
    /// hub above it has a `serial` (root hubs do: the PCI address).
    #[test]
    fn a_device_without_a_serial_has_no_identity_not_its_hubs() {
        let d = tmp("ident-hub");
        let sys = d.join("sys");
        let hub = sys.join("devices/pci0000:00/usb1/1-1");
        let dev = hub.join("1-1.2");
        let tty = dev.join("1-1.2:1.0/tty/ttyACM9");
        std::fs::create_dir_all(&tty).unwrap();
        for (dir, serial) in [(&hub, Some("hubserial")), (&dev, None)] {
            std::fs::write(dir.join("idVendor"), "1d50\n").unwrap();
            std::fs::write(dir.join("manufacturer"), "Kiseki\n").unwrap();
            std::fs::write(dir.join("product"), "Kiseki device\n").unwrap();
            if let Some(s) = serial {
                std::fs::write(dir.join("serial"), format!("{s}\n")).unwrap();
            }
        }
        std::fs::write(dev.join("1-1.2:1.0/bInterfaceNumber"), "00\n").unwrap();
        std::fs::create_dir_all(sys.join("dev/char")).unwrap();
        std::os::unix::fs::symlink(
            "../../devices/pci0000:00/usb1/1-1/1-1.2/1-1.2:1.0/tty/ttyACM9",
            sys.join("dev/char/1:3"),
        )
        .unwrap();
        let empty = d.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let roots = IdentityRoots {
            sys: sys.clone(),
            by_id: empty,
        };
        assert!(sysfs_usb_name(&sys, std::fs::metadata("/dev/null").unwrap().rdev()).is_none());
        assert!(usb_ids_of_node(&roots, "/dev/null").is_empty());
        // With its own serial the device is named, not the hub.
        std::fs::write(dev.join("serial"), "own\n").unwrap();
        assert_eq!(usb_ids_of_node(&roots, "/dev/null"), ["own"]);
    }

    /// Delta review 1: a board re-plugged between the claim and the open
    /// (the opened node is another one, or the same node now has another
    /// USB identity) is closed again, the locks released and the claim
    /// retried; a node that keeps changing is refused.
    #[test]
    fn a_node_that_changed_between_claim_and_open_is_not_taken() {
        let _g = no_fork();
        let d = tmp("ident-replug");
        let empty = d.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let roots = IdentityRoots {
            sys: fake_sys(&d, "Kiseki", "abc"),
            by_id: empty,
        };
        let locks = d.join("locks");
        std::fs::create_dir(&locks).unwrap();
        let key = |p: &str| NodeKey::of(&std::fs::metadata(p).unwrap());
        let free = |name: &str| {
            open_lock_file(&locks.join(name))
                .unwrap()
                .try_lock()
                .is_ok()
        };
        // Opened node: another device number first, then the claimed one.
        let mut opens = 0;
        let (owned, got) = claim_and_open("/dev/null", &locks, &roots, |p| {
            opens += 1;
            let k = if opens == 1 { key("/dev/zero") } else { key(p) };
            // The locks are held while opening.
            assert!(!free("dev-1-3.lock") && !free(&usb_id_lock_name("abc")));
            Ok::<_, OwnershipError>((opens, k))
        })
        .unwrap();
        assert_eq!((opens, got), (2, 2));
        assert_eq!(owned.len(), 2);
        drop(owned);
        // Same node, but the board behind it changed: retried, and the
        // retry claims the new identity.
        let serial = roots.sys.join("devices/pci0000:00/usb1/1-1/serial");
        let mut opens = 0;
        let (owned, _) = claim_and_open("/dev/null", &locks, &roots, |p| {
            opens += 1;
            if opens == 1 {
                std::fs::write(&serial, "xyz\n").unwrap();
            }
            Ok::<_, OwnershipError>(((), key(p)))
        })
        .unwrap();
        assert_eq!(opens, 2);
        let mut names: Vec<_> = owned.iter().map(|o| o.lock_path().to_path_buf()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                locks.join("dev-1-3.lock"),
                locks.join(usb_id_lock_name("xyz"))
            ]
        );
        drop(owned);
        assert!(free(&usb_id_lock_name("abc")) && free(&usb_id_lock_name("xyz")));
        // Always another node: refused after the bounded retries, nothing
        // held, every handle closed.
        let mut opens = 0;
        let e = claim_and_open("/dev/null", &locks, &roots, |_| {
            opens += 1;
            Ok::<_, OwnershipError>(((), key("/dev/zero")))
        })
        .unwrap_err();
        assert!(matches!(e, OwnershipError::Changed { .. }), "{e}");
        assert_eq!(opens, CHANGED_RETRIES);
        assert!(free("dev-1-3.lock") && free(&usb_id_lock_name("xyz")));
        // An owned identity refuses before anything is opened.
        let owner = foreign(&locks.join(usb_id_lock_name("xyz")));
        let e = claim_and_open(
            "/dev/null",
            &locks,
            &roots,
            |_| -> Result<((), NodeKey), OwnershipError> {
                panic!("opened a node whose identity is owned")
            },
        )
        .unwrap_err();
        assert!(matches!(e, OwnershipError::InUse { .. }), "{e}");
        // Identity first: the refused claim never took the node lock.
        assert!(free("dev-1-3.lock"));
        drop(owner);
    }

    /// Delta review note 8: identity locks are taken before node locks.
    #[test]
    fn identity_locks_are_taken_first() {
        let _g = no_fork();
        let d = tmp("ident-order");
        let empty = d.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let roots = IdentityRoots {
            sys: fake_sys(&d, "Kiseki", "abc"),
            by_id: empty,
        };
        let locks = d.join("locks");
        std::fs::create_dir(&locks).unwrap();
        let got = claim_all_with(&locks, &roots, &[Claim::Serial("/dev/null".into())]).unwrap();
        assert_eq!(
            got.iter()
                .map(|o| o.lock_path().to_path_buf())
                .collect::<Vec<_>>(),
            [
                locks.join(usb_id_lock_name("abc")),
                locks.join("dev-1-3.lock")
            ]
        );
    }

    #[test]
    fn the_udev_name_rule() {
        assert_eq!(udev_name_part("  Kiseki   device "), "Kiseki_device");
        assert_eq!(udev_name_part("a/b*c"), "a_b_c");
        assert_eq!(udev_name_part("q0eysk1s87ex"), "q0eysk1s87ex");
    }

    /// Review finding 2: opening a node by path also takes the identity
    /// lock of the board behind it, all or nothing; a board owned by id
    /// is refused under its node's name, and nothing stays held.
    #[test]
    fn a_path_claim_contends_on_the_boards_identity() {
        let _g = no_fork();
        let d = tmp("ident-claim");
        let empty = d.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let roots = IdentityRoots {
            sys: fake_sys(&d, "Kiseki", "abc"),
            by_id: empty,
        };
        let locks = d.join("locks");
        std::fs::create_dir(&locks).unwrap();
        let node = locks.join("dev-1-3.lock");
        let ident = locks.join(usb_id_lock_name("abc"));
        // The owner holds the board by id only (absent, or between retries).
        let owner = foreign(&ident);
        let e = claim_all_with(&locks, &roots, &[Claim::Serial("/dev/null".into())]).unwrap_err();
        assert!(matches!(e, OwnershipError::InUse { .. }), "{e}");
        assert!(e.to_string().contains("USB device `abc`"), "{e}");
        assert!(
            open_lock_file(&node).unwrap().try_lock().is_ok(),
            "the node lock was released again"
        );
        drop(owner);
        let got = claim_all_with(&locks, &roots, &[Claim::Serial("/dev/null".into())]).unwrap();
        assert_eq!(got.len(), 2);
        for o in &got {
            // The node of a USB board goes with its port; the identity stays.
            assert_eq!(
                o.persistent(),
                o.lock_path() == ident,
                "{:?}",
                o.lock_path()
            );
        }
        assert!(open_lock_file(&ident).unwrap().try_lock().is_err());
        drop(got);
        // A node with no USB identity keeps its lock (nothing else names it).
        let none = IdentityRoots {
            sys: d.join("empty"),
            by_id: d.join("empty"),
        };
        let got = claim_all_with(&locks, &none, &[Claim::Serial("/dev/null".into())]).unwrap();
        assert_eq!(got.len(), 1);
        assert!(got[0].persistent());
    }

    /// On a machine with Kiseki boards plugged in: the kernel's sysfs
    /// record alone (no by-id directory) gives each board's id as udev's
    /// by-id name does. Reads sysfs and stats the nodes only; never opens
    /// a device. Passes trivially where no board is plugged in.
    #[test]
    fn sysfs_agrees_with_udev_on_this_machine() {
        let Ok(entries) = std::fs::read_dir(USB_BY_ID_DIR) else {
            return;
        };
        let sys_only = IdentityRoots {
            sys: PathBuf::from("/sys"),
            by_id: PathBuf::from("/nonexistent-by-id"),
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = usb_id_of(&name) {
                let ids = usb_ids_of_node(&sys_only, e.path().to_str().unwrap());
                assert_eq!(ids, [id], "{name}");
            }
        }
    }

    /// Two base directories for `resolve_lock_dir`: a system one (not
    /// created) and a runtime one (created, ours, 0700).
    fn bases(name: &str) -> (PathBuf, PathBuf) {
        let d = tmp(name);
        let run = d.join("run");
        std::fs::create_dir(&run).unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        (d.join("sys"), run)
    }

    fn os(p: &Path) -> Option<&std::ffi::OsStr> {
        Some(p.as_os_str())
    }

    fn me() -> u32 {
        nix::unistd::geteuid().as_raw()
    }

    /// The environment wins for root and for other users alike, and is
    /// never checked or replaced at resolution.
    #[test]
    fn the_environment_overrides_for_every_user() {
        let (sys, run) = bases("env");
        let env = Path::new("/proc/kiseki-no-such-dir");
        for uid in [0, me().max(1)] {
            assert_eq!(resolve_lock_dir_as(uid, os(env), &sys, os(&run)), env);
        }
        let e = claim("dev", &env.join("x.lock")).unwrap_err();
        assert!(matches!(e, OwnershipError::LockDir { .. }), "{e}");
        assert!(!sys.exists() && !run.join(RUNTIME_LOCK_SUBDIR).exists());
        // Empty counts as unset.
        assert_eq!(
            resolve_lock_dir_as(0, Some(std::ffi::OsStr::new("")), &sys, os(&run)),
            sys
        );
    }

    /// Root uses the system directory whatever `$XDG_RUNTIME_DIR` says.
    #[test]
    fn root_uses_the_system_dir() {
        let (sys, run) = bases("root");
        assert_eq!(resolve_lock_dir_as(0, None, &sys, os(&run)), sys);
        assert_eq!(resolve_lock_dir_as(0, None, &sys, None), sys);
        assert!(!run.join(RUNTIME_LOCK_SUBDIR).exists());
    }

    /// Any other user uses `$XDG_RUNTIME_DIR/kiseki`, created 0700, and
    /// never looks at the system directory, even one that exists and that
    /// it can write.
    #[test]
    fn other_users_use_the_runtime_dir_and_never_the_system_dir() {
        if me() == 0 {
            return;
        }
        let (sys, run) = bases("user");
        let d = resolve_lock_dir(None, &sys, os(&run));
        assert_eq!(d, run.join(RUNTIME_LOCK_SUBDIR));
        drop(claim("dev", &d.join("x.lock")).unwrap());
        let m = std::fs::symlink_metadata(&d).unwrap();
        assert_eq!(m.mode() & 0o7777, 0o700);
        assert!(!sys.exists(), "the system directory was created");
        std::fs::create_dir(&sys).unwrap();
        std::fs::set_permissions(&sys, std::fs::Permissions::from_mode(0o1777)).unwrap();
        assert_eq!(resolve_lock_dir(None, &sys, os(&run)), d);
        drop(claim("dev", &d.join("x.lock")).unwrap());
        assert_eq!(std::fs::read_dir(&sys).unwrap().count(), 0);
    }

    /// An unusable per-user directory is refused at the claim (naming
    /// `$KISEKI_LOCK_DIR`), never replaced by the system directory.
    #[test]
    fn an_unusable_runtime_dir_is_refused() {
        if me() == 0 {
            return;
        }
        let (sys, run) = bases("refuse");
        std::fs::create_dir(&sys).unwrap();
        std::fs::set_permissions(&sys, std::fs::Permissions::from_mode(0o1777)).unwrap();
        let file = run.with_file_name("file");
        std::fs::write(&file, b"").unwrap();
        let k = run.join(RUNTIME_LOCK_SUBDIR);
        let check = |d: PathBuf, want: &str| {
            assert_ne!(d.parent(), Some(sys.as_path()));
            let e = claim("dev", &d.join("x.lock")).unwrap_err().to_string();
            assert!(e.contains(want) && e.contains(LOCK_DIR_ENV), "{e}");
            assert_eq!(std::fs::read_dir(&sys).unwrap().count(), 0);
        };
        check(resolve_lock_dir(None, &sys, None), "is not set");
        check(
            resolve_lock_dir(None, &sys, Some(std::ffi::OsStr::new("relative"))),
            "not absolute",
        );
        check(
            resolve_lock_dir(None, &sys, os(&file)),
            "not a directory owned",
        );
        // runtime/kiseki group-writable without sticky.
        std::fs::create_dir(&k).unwrap();
        std::fs::set_permissions(&k, std::fs::Permissions::from_mode(0o770)).unwrap();
        check(
            resolve_lock_dir(None, &sys, os(&run)),
            "without the sticky bit",
        );
        // runtime/kiseki a symbolic link.
        std::fs::remove_dir(&k).unwrap();
        std::os::unix::fs::symlink(&sys, &k).unwrap();
        check(resolve_lock_dir(None, &sys, os(&run)), "symbolic link");
        // The base itself a symbolic link to our directory.
        let (sys2, run2) = bases("refuse2");
        let link = run2.with_file_name("runlink");
        std::os::unix::fs::symlink(&run2, &link).unwrap();
        let d = resolve_lock_dir(None, &sys2, os(&link));
        let e = claim("dev", &d.join("x.lock")).unwrap_err().to_string();
        assert!(e.contains("not a directory owned"), "{e}");
    }

    /// Review finding 4: the claim checks the per-user directory when it
    /// claims, so a directory that became unusable after the resolution is
    /// refused, not used.
    #[test]
    fn the_claim_checks_the_dir_at_the_claim() {
        if me() == 0 {
            return;
        }
        let (sys, run) = bases("late");
        let d = resolve_lock_dir(None, &sys, os(&run));
        drop(claim("dev", &d.join("x.lock")).unwrap());
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o770)).unwrap();
        let e = claim("dev", &d.join("x.lock")).unwrap_err().to_string();
        assert!(e.contains("sticky"), "{e}");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod bridge_tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kiseki-owner-br-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn both_tty_suffixes_map_to_the_id() {
        assert_eq!(
            usb_id_of("usb-Kiseki_Kiseki_device_manta-if00"),
            Some("manta")
        );
        assert_eq!(
            usb_id_of("usb-Kiseki_Kiseki_device_manta-if01"),
            Some("manta")
        );
        assert_eq!(usb_id_of("usb-Kiseki_Kiseki_device_manta-if02"), None);
        assert_eq!(usb_id_of("usb-Kiseki_Kiseki_device_-if01"), None);
        assert_eq!(usb_id_of("usb-Other_x_manta-if01"), None);
    }

    /// A fake sysfs: a USB device `1-1.4` with strings, its interface 0
    /// carrying network interface `iface` with `flags`, and a `vcan0`
    /// without a device.
    fn fake_net(d: &Path, manufacturer: &str, serial: &str, iface: &str, flags: &str) -> PathBuf {
        let sys = d.join("sys");
        let dev = sys.join("devices/pci0000:00/usb1/1-1/1-1.4");
        let net = dev.join("1-1.4:1.0/net").join(iface);
        std::fs::create_dir_all(&net).unwrap();
        std::fs::write(dev.join("idVendor"), "1d50\n").unwrap();
        std::fs::write(dev.join("manufacturer"), format!("{manufacturer}\n")).unwrap();
        std::fs::write(dev.join("product"), "Kiseki device\n").unwrap();
        std::fs::write(dev.join("serial"), format!("{serial}\n")).unwrap();
        std::fs::write(net.join("flags"), format!("{flags}\n")).unwrap();
        std::os::unix::fs::symlink("../../../1-1.4:1.0", net.join("device")).unwrap();
        let class = sys.join("class/net");
        std::fs::create_dir_all(&class).unwrap();
        std::os::unix::fs::symlink(
            format!("../../devices/pci0000:00/usb1/1-1/1-1.4/1-1.4:1.0/net/{iface}"),
            class.join(iface),
        )
        .unwrap();
        let vcan = sys.join("devices/virtual/net/vcan0");
        std::fs::create_dir_all(&vcan).unwrap();
        std::fs::write(vcan.join("flags"), "0xc1\n").unwrap();
        std::os::unix::fs::symlink("../../devices/virtual/net/vcan0", class.join("vcan0")).unwrap();
        sys
    }

    #[test]
    fn a_can_interface_and_the_strings_of_its_usb_device() {
        let d = tmp("net");
        let sys = fake_net(&d, "Kiseki", "trident-manta", "can0", "0xc1");
        let n = net_interface(&sys, "can0");
        assert!(n.present && n.up, "{n:?}");
        let usb = n.usb.unwrap();
        assert_eq!(usb.kiseki_id(), Some("trident-manta"));
        assert_eq!(usb.product, "Kiseki device");
        // No USB device behind it.
        let v = net_interface(&sys, "vcan0");
        assert!(v.present && v.up && v.usb.is_none(), "{v:?}");
        // Absent, and names that are not one interface.
        for name in ["can1", "", "..", "../class"] {
            assert_eq!(net_interface(&sys, name), NetInterface::default(), "{name}");
        }
        assert_eq!(
            kiseki_net_interfaces(&sys),
            [("can0".to_string(), "trident-manta".to_string(), true)]
        );
        // Down; another manufacturer (a candleLight with the same VID:PID).
        let d2 = tmp("net-other");
        let sys2 = fake_net(&d2, "bytewerk", "003C00435141", "can0", "0x1080");
        let n2 = net_interface(&sys2, "can0");
        assert!(n2.present && !n2.up);
        let u = n2.usb.unwrap();
        assert_eq!(u.kiseki_id(), None);
        assert!(u.to_string().contains("manufacturer `bytewerk`"), "{u}");
        assert!(kiseki_net_interfaces(&sys2).is_empty());
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&d2);
    }
}
