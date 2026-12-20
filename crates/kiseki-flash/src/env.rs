// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the flash step needs from the machine it runs on, behind a trait
//! ([`Env`]) so the whole sequence runs against fakes in tests; and the
//! system's implementation ([`SystemEnv`]).

use kiseki_host::Client;
use kiseki_link::serial::SerialLink;
use kiseki_proto::identity::Identity;
use kiseki_proto::{Describe, GetPosition, Position, SCHEMA_HASH};
use kiseki_time::Clock;
use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long an open that follows a re-enumeration is retried (ksk-betq): the
/// node exists a moment before udev gives it its group, so the first open
/// can fail with `Permission denied` (or `No such file`, `busy`).
pub(crate) const OPEN_RETRY: Duration = Duration::from_secs(3);
/// The pause between two tries of such an open.
const OPEN_RETRY_STEP: Duration = Duration::from_millis(100);

/// Whether an open failure can be the node still being set up. A node that
/// is missing ("No such file", "not found") counts only while `same_node`:
/// once it has enumerated, a vanished node may be gone for good, and the
/// name could soon be another board's.
pub(crate) fn transient_open_error(e: &str, same_node: bool) -> bool {
    let e = e.to_ascii_lowercase();
    if e.contains("another kiseki process") {
        return false;
    }
    e.contains("permission denied")
        || e.contains("busy")
        || (same_node && (e.contains("no such file") || e.contains("not found")))
}

/// Run `f` (an open of a node that has just appeared); on a failure that
/// looks like udev not being done, try again every 100 ms for up to
/// [`OPEN_RETRY`], on the env's clock. `same_node` says whether the node
/// still belongs to the same USB device (asked after each failure); a
/// missing node is retried only while it does. An interrupt ends the retry
/// at once. The last error is returned.
pub(crate) fn retry_open<T>(
    env: &mut dyn Env,
    same_node: impl Fn(&dyn Env) -> bool,
    mut f: impl FnMut(&mut dyn Env) -> Result<T, String>,
) -> Result<T, String> {
    let clock = env.clock();
    let end = clock.now() + OPEN_RETRY;
    loop {
        match f(env) {
            Err(e)
                if clock.now() < end
                    && !env.interrupted()
                    && transient_open_error(&e, same_node(env)) =>
            {
                clock.sleep(OPEN_RETRY_STEP);
            }
            r => return r,
        }
    }
}

/// An external command: program and arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtCommand {
    /// Program, found on `PATH`.
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
}

impl ExtCommand {
    /// A command.
    pub fn new<S: Into<String>>(program: &str, args: impl IntoIterator<Item = S>) -> Self {
        ExtCommand {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    /// As a shell would show it (arguments with spaces quoted).
    pub fn render(&self) -> String {
        let mut s = self.program.clone();
        for a in &self.args {
            s.push(' ');
            if a.is_empty() || a.contains([' ', '\'', '"', '\\', '$']) {
                s.push('\'');
                s.push_str(&a.replace('\'', "'\\''"));
                s.push('\'');
            } else {
                s.push_str(a);
            }
        }
        s
    }
}

/// What the running firmware said about its outputs (schema matching only).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardState {
    /// Motors whose driver is enabled (holding).
    pub enabled: Vec<u8>,
    /// Motors with a stream running or queued.
    pub moving: Vec<u8>,
    /// `kiseki/describe`'s hash of the chip's unique id (`None`: the chip
    /// has none).
    pub uid_hash: Option<u64>,
}

/// Every request the flash step sends to a board before the flash
/// (`Session::identify` and `read_state`). Each is a read: none restarts
/// the board's host-loss timer, so retrying a refused flash can never keep
/// a dead host's drivers on (ksk-nku4 review finding 2; the
/// table is `kiseki_proto::ENDPOINTS`, checked below at compile time and
/// against the wire in `tests/dead_host.rs`).
pub const PRE_FLASH_REQUESTS: &[kiseki_proto::WireKey] = &[
    <kiseki_proto::Identify as kiseki_proto::EndpointId>::REQ_ID,
    <Describe as kiseki_proto::EndpointId>::REQ_ID,
    <Position as kiseki_proto::EndpointId>::REQ_ID,
    <kiseki_proto::ChipIdEp as kiseki_proto::EndpointId>::REQ_ID,
];

const _: () = {
    let mut i = 0;
    while i < PRE_FLASH_REQUESTS.len() {
        assert!(
            matches!(
                kiseki_proto::host_liveness(PRE_FLASH_REQUESTS[i]),
                Some(kiseki_proto::Liveness::Never)
            ),
            "a pre-flash request restarts the host-loss timer"
        );
        i += 1;
    }
};

/// An open session to a device on its link. Only Identify and the state
/// reads exist here: the flash step never enables, moves, heats or switches
/// anything.
pub trait Session {
    /// The stable Identify (any schema).
    fn identify(&mut self) -> Result<Identity, String>;
    /// Every motor's enable/stream state. Only
    /// called when Identify gave this host's schema.
    fn read_state(&mut self) -> Result<BoardState, String>;
    /// `kiseki/bootloader/enter`, frozen across schemas (K-924), so sent
    /// whatever schema the image has: the kind of bootloader the device
    /// resets into, or why not.
    fn enter_bootloader(&mut self) -> Result<kiseki_proto::BootloaderKind, EnterError> {
        Err(EnterError::NoReply(
            "bootloader entry not supported by this session".into(),
        ))
    }
}

/// Why the bootloader request gave no bootloader kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnterError {
    /// The device answered and refused (a motor moving, a kind that cannot
    /// be entered from the application).
    Refused(kiseki_proto::BootloaderError),
    /// The device answered with the error reply: its image does not know
    /// the request (firmware from before 2026-12-03). It did not reset.
    NotUnderstood(String),
    /// No usable reply (lost, or cut by the reset itself): whether it
    /// reset is what the wait for the bootloader shows.
    NoReply(String),
}

impl std::fmt::Display for EnterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EnterError::Refused(e) => write!(f, "refused: {e:?}"),
            EnterError::NotUnderstood(e) => write!(f, "not understood: {e}"),
            EnterError::NoReply(e) => f.write_str(e),
        }
    }
}

/// A stage of a flash that reports progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Writing the image (a bootloader that erases as it writes shows no
    /// separate erase stage).
    Writing,
    /// Reading the image back and comparing.
    Verifying,
    /// Reading the application area for a backup.
    Reading,
}

impl Phase {
    /// The label of the progress bar.
    pub fn label(self) -> &'static str {
        match self {
            Phase::Writing => "writing",
            Phase::Verifying => "verifying",
            Phase::Reading => "reading",
        }
    }
}

/// `writing   [##########..........]  52%`, 20 cells wide.
pub fn progress_bar(phase: Phase, done: usize, total: usize) -> String {
    let pct = (done * 100).checked_div(total).unwrap_or(100).min(100);
    let filled = pct / 5;
    format!(
        "{:<9} [{}{}] {pct:>3}%",
        phase.label(),
        "#".repeat(filled),
        ".".repeat(20 - filled)
    )
}

/// The machine the flash step runs on. What it says to the user goes
/// through its [`kiseki_term::Term`] (the real one ends an open progress
/// bar first).
pub trait Env: kiseki_term::Term {
    /// Time source of every wait.
    fn clock(&self) -> Clock;
    /// The Kiseki USB devices present: (device id, serial path).
    fn usb_devices(&self) -> Vec<(String, PathBuf)>;
    /// The USB physical path of a serial device, if it is a USB one.
    fn usb_path(&self, path: &Path) -> Option<String>;
    /// Open a session to the device at `path` (claiming its serial node and
    /// USB identity; the identity locks the run holds are shared).
    fn open(&mut self, path: &str) -> Result<Box<dyn Session>, String>;
    /// Run a command, its output going to the user as it comes; the exit
    /// code (`None`: killed by a signal). `Err`: could not be started or
    /// timed out (then killed).
    fn run(&mut self, cmd: &ExtCommand, timeout: Duration) -> Result<Option<i32>, String>;
    /// Run a command and capture its standard output.
    fn capture(
        &mut self,
        cmd: &ExtCommand,
        timeout: Duration,
    ) -> Result<(Option<i32>, String), String>;
    /// Whether a person can answer questions (standard input is a terminal).
    fn interactive(&self) -> bool;
    /// A step of `phase` finished: `done` of `total` units. Drawn as a
    /// progress bar by the real environment; the default shows nothing.
    fn progress(&self, _phase: Phase, _done: usize, _total: usize) {}
    /// Whether the user interrupted the run (SIGINT, SIGTERM or SIGHUP)
    /// while an external tool ran. A signal during `probe-rs download` is
    /// held until the write ends; the flow then stops before the reset.
    /// One counted before the confirmation (the probe's UID read) stops
    /// the flow there, nothing touched (K-776).
    fn interrupted(&self) -> bool {
        false
    }
    /// Whether the serial node `node` is a USB device with Katapult's USB
    /// ids (looked up in sysfs, nothing sent).
    fn is_katapult(&self, _node: &Path) -> bool {
        false
    }
    /// Every USB serial device present (sysfs), Katapult's and others.
    fn usb_ttys(&self) -> Vec<crate::usb::TtyDevice> {
        Vec::new()
    }
    /// The kernel driver of the serial node `node` (`cdc_acm`: a board's
    /// own USB; `ftdi_sio`, `ch341`...: a USB-to-UART adapter), if known.
    fn tty_driver(&self, _node: &Path) -> Option<String> {
        None
    }
    /// The 1200-baud touch on `path` (open at 1200 baud, DTR up, DTR down,
    /// close): the reboot request an image on another schema understands.
    /// `Err`: the port could not be claimed or opened, nothing was sent.
    /// `Ok(Some(e))`: the port was open at 1200 baud and a DTR request then
    /// failed with `e`. The firmware resets on DTR falling, so the request
    /// that asks for it can fail because the device is already leaving the
    /// bus (seen on the SKR Mini E3 V3.0: `Broken pipe`, ksk-pkgs): whether
    /// the board reset is not known, the wait for Katapult decides.
    fn touch_1200(&mut self, path: &str) -> Result<Option<String>, String> {
        Err(format!("{path}: the 1200-baud touch is not available here"))
    }
    /// Open the Katapult serial node `node` as a raw byte port, holding its
    /// node lock while open.
    fn open_katapult(
        &mut self,
        node: &Path,
    ) -> Result<Box<dyn crate::katapult::client::Port>, String> {
        Err(format!("{}: cannot open", node.display()))
    }
    /// Claim the serial node `path` for the caller (the lock a daemon takes
    /// for a device on it), held while the handles live; the opens below
    /// share it within this process.
    fn claim_port(
        &mut self,
        _path: &str,
    ) -> Result<Vec<kiseki_link::owner::Ownership>, kiseki_link::owner::OwnershipError> {
        Ok(Vec::new())
    }
    /// Open a session to the device on the UART `path` at `baud` (claiming
    /// its serial node, as [`Env::open`]).
    fn open_uart(&mut self, path: &str, _baud: u32) -> Result<Box<dyn Session>, String> {
        Err(format!("{path}: a UART cannot be opened here"))
    }
    /// Open the UART `path` at `baud` as a raw byte port to Katapult,
    /// holding its node lock while open (as [`Env::open_katapult`]).
    fn open_katapult_uart(
        &mut self,
        path: &str,
        _baud: u32,
    ) -> Result<Box<dyn crate::katapult::client::Port>, String> {
        Err(format!("{path}: a UART cannot be opened here"))
    }
    /// Every RP2040 ROM boot device present (sysfs; nothing opened).
    fn rp_boot_devices(&self) -> Vec<crate::picoboot::usb::BootDevice> {
        Vec::new()
    }
    /// The ROM loaders a Klipper board without Katapult reboots into, as
    /// seen on USB now ([`crate::klipper::ROM_LOADERS`]; sysfs, nothing
    /// opened): `<vid:pid> <name> on <USB path>`.
    fn rom_loaders(&self) -> Vec<String> {
        Vec::new()
    }
    /// Open a serial port exclusively at `baud` as raw bytes, to ask it
    /// Klipper's `identify` and send the bootloader request
    /// ([`crate::klipper`]). An open another process holds fails as busy.
    fn open_klipper(
        &mut self,
        path: &str,
        _baud: u32,
    ) -> Result<Box<dyn crate::katapult::client::Port>, String> {
        Err(format!("{path}: no raw serial port here"))
    }
    /// Open the PICOBOOT interface of the boot device that was scanned
    /// (`dev`): refused if the device found now is another one.
    fn open_picoboot(
        &mut self,
        dev: &crate::picoboot::usb::BootDevice,
    ) -> Result<Box<dyn crate::picoboot::PicobootUsb>, String> {
        Err(format!(
            "USB {}: PICOBOOT is not available here",
            dev.usb_path
        ))
    }
    /// The RP2040 boot drive mounted at `dir`: its `INFO_UF2.TXT` and the
    /// USB port path of the device the mount belongs to, if sysfs shows it.
    fn uf2_drive(&self, dir: &Path) -> Result<(String, Option<String>), String> {
        crate::usb::uf2_drive(&kiseki_link::owner::identity_roots().sys, dir)
    }
    /// Write `uf2` as a new file into the mounted drive `dir` and sync it;
    /// the error says whether every byte had been handed over.
    fn write_uf2(&mut self, dir: &Path, uf2: &[u8]) -> Result<(), crate::usb::Uf2WriteError> {
        crate::usb::write_uf2(dir, uf2)
    }
    /// Raw frame access to CAN interface `iface`, receiving the standard
    /// frames that match one of `filters` (`(id, mask)`; empty: every
    /// frame). The interface's lock is the run's (held by [`crate::flash`]).
    fn can_port(
        &mut self,
        iface: &str,
        _filters: &[(u32, u32)],
    ) -> Result<Box<dyn crate::katapult::can::CanPort>, String> {
        Err(format!("CAN interface {iface}: not available here"))
    }
    /// Read the image file.
    fn read_image(&self, elf: &Path) -> Result<Vec<u8>, String> {
        std::fs::read(elf).map_err(|e| format!("{}: {e}", elf.display()))
    }
    /// From `true` to `false`: a signal (SIGINT, SIGTERM, SIGHUP) does not
    /// end the process but is counted ([`Env::interrupted`]); the Katapult
    /// transfer stops between blocks.
    fn hold_interrupts(&mut self, _on: bool) {}
}

/// Environment variables a tool keeps; everything else is removed (a
/// `PROBE_RS_*` preset or chip override from the caller's shell must not
/// change what is written).
pub const KEEP_ENV: &[&str] = &["PATH", "HOME", "USER", "LANG", "LC_ALL", "TERM", "NO_COLOR"];

/// The system: `/dev/serial/by-id`, sysfs, real serial ports, real programs,
/// the terminal. The lock directory and identity roots are `kiseki-link`'s
/// (`owner::lock_dir`, `owner::identity_roots`).
pub struct SystemEnv {
    clock: Clock,
    /// `PATH` for the tools (`None`: the caller's).
    pub path: Option<OsString>,
    /// Override of [`Env::interactive`] (tests).
    pub interactive: Option<bool>,
    /// Poll interval of a running tool.
    pub tool_poll: Duration,
    /// Where serial nodes are (`/dev`; tests: a private directory).
    pub dev_root: PathBuf,
    /// A progress bar is drawn and not yet ended by a newline.
    bar_open: AtomicBool,
}

impl SystemEnv {
    /// The system environment with this clock.
    pub fn new(clock: Clock) -> Self {
        SystemEnv {
            clock,
            path: None,
            interactive: None,
            tool_poll: Duration::from_millis(20),
            dev_root: PathBuf::from("/dev"),
            bar_open: AtomicBool::new(false),
        }
    }

    /// Ends a bar left open (a failed or interrupted stage) with a
    /// newline on stderr, before anything else is printed.
    fn end_bar(&self) {
        let mut err = std::io::stderr();
        end_open_bar(&self.bar_open, &mut err);
    }

    fn command(&self, cmd: &ExtCommand) -> Command {
        use std::os::unix::process::CommandExt;
        let mut c = Command::new(&cmd.program);
        // Its own process group, so a timeout stops whatever it started
        // too (a wrapper script's children).
        c.args(&cmd.args)
            .env_clear()
            .stdin(Stdio::null())
            .process_group(0);
        for k in KEEP_ENV {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        if let Some(p) = &self.path {
            c.env("PATH", p);
        }
        c
    }

    /// Start `c` with the interrupt handling of [`interrupt`] armed: from
    /// here until [`SystemEnv::wait`] has reaped it, a signal is counted
    /// instead of ending this process.
    fn spawn(&self, mut c: Command, cmd: &ExtCommand) -> Result<std::process::Child, String> {
        let irq = interrupt::install();
        if let Some(i) = irq {
            let sub = cmd.args.first().map(String::as_str);
            i.arm(sub == Some("download"), sub == Some("run"));
        }
        c.spawn().map_err(|e| {
            if let Some(i) = irq {
                i.disarm();
            }
            format!("cannot run `{}`: {e}", cmd.program)
        })
    }

    fn wait(
        &self,
        child: &mut std::process::Child,
        cmd: &ExtCommand,
        timeout: Duration,
    ) -> Result<Option<i32>, String> {
        let irq = interrupt::install();
        let r = self.wait_armed(child, cmd, timeout, irq);
        if let Some(i) = irq {
            i.disarm();
        }
        r
    }

    fn wait_armed(
        &self,
        child: &mut std::process::Child,
        cmd: &ExtCommand,
        timeout: Duration,
        irq: Option<&interrupt::Interrupts>,
    ) -> Result<Option<i32>, String> {
        let end = self.clock.now() + timeout;
        let deferrable = cmd.args.first().is_some_and(|a| a == "download");
        // `probe-rs run` (`debug-run`) streams the log until the user stops it:
        // the first interrupt is passed on as SIGINT, probe-rs's own way
        // out (it leaves the board running); a second one, or no end
        // within STOP_GRACE, stops its group as below.
        let forwards = cmd.args.first().is_some_and(|a| a == "run");
        let mut forwarded: Option<std::time::Instant> = None;
        loop {
            match child.try_wait() {
                Ok(Some(st)) => return Ok(st.code()),
                Ok(None) => {}
                Err(e) => return Err(format!("{}: {e}", cmd.program)),
            }
            let n = irq.map_or(0, interrupt::Interrupts::count);
            if forwards && n == 1 && forwarded.is_none() {
                if let Ok(pid) = i32::try_from(child.id()) {
                    let _ = nix::sys::signal::killpg(
                        nix::unistd::Pid::from_raw(pid),
                        nix::sys::signal::Signal::SIGINT,
                    );
                }
                forwarded = Some(self.clock.now());
            }
            let grace_over = forwarded.is_some_and(|t| self.clock.now() >= t + STOP_GRACE);
            if n >= 2 || (n >= 1 && !deferrable && !forwards) || grace_over {
                self.stop_group(child);
                return Err(format!(
                    "interrupted: `{}` was stopped (SIGTERM to its process group, SIGKILL after {} s) and reaped",
                    cmd.render(),
                    STOP_GRACE.as_secs()
                ));
            }
            if self.clock.now() >= end {
                // The whole group (the child leads it: `process_group(0)`),
                // then reap the child: no zombie is left. Grandchildren
                // are reaped by their new parent (init or a subreaper).
                if let Ok(pid) = i32::try_from(child.id()) {
                    let _ = nix::sys::signal::killpg(
                        nix::unistd::Pid::from_raw(pid),
                        nix::sys::signal::Signal::SIGKILL,
                    );
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "`{}` did not finish within {} s and was stopped",
                    cmd.render(),
                    timeout.as_secs()
                ));
            }
            self.clock.sleep(self.tool_poll);
        }
    }

    /// SIGTERM to the child's process group, SIGKILL to it after
    /// [`STOP_GRACE`] if the child has not ended, then reap the child.
    fn stop_group(&self, child: &mut std::process::Child) {
        use nix::sys::signal::{Signal, killpg};
        let pg = i32::try_from(child.id())
            .ok()
            .map(nix::unistd::Pid::from_raw);
        if let Some(pg) = pg {
            let _ = killpg(pg, Signal::SIGTERM);
        }
        let end = self.clock.now() + STOP_GRACE;
        while self.clock.now() < end {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            self.clock.sleep(self.tool_poll);
        }
        // The group may hold more than the child (a wrapper's children).
        if let Some(pg) = pg {
            let _ = killpg(pg, Signal::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// How long an interrupted tool's process group gets between SIGTERM and
/// SIGKILL.
pub const STOP_GRACE: Duration = Duration::from_secs(2);

/// SIGINT, SIGTERM and SIGHUP while the flash step runs an external tool.
///
/// The tool runs in its own process group (so a timeout can stop all of
/// it), so a terminal's Ctrl-C reaches only this process. Without a
/// handler this process would die and leave `probe-rs` writing, with the
/// identity lock released. So, installed at the first external command
/// (the daemon's mechanism, `signal-hook`, no `unsafe`):
///
/// - no tool running: the signal ends this process at once (exit
///   128 + signal number, like the default action; nothing is being
///   written, the locks go with the process);
/// - a tool running: the signal is counted; [`SystemEnv::wait`] stops the
///   tool's group, reaps it and returns an error, holding the locks until
///   then. One signal during `probe-rs download` is held until the write
///   ends (a cut-off write leaves a partial image; letting a write of a
///   few seconds finish leaves a whole one) and the flow then stops
///   before the reset; a second one stops the write at once.
pub mod interrupt {
    use std::io::Write as _;
    use std::sync::Arc;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// The process-wide state.
    pub struct Interrupts {
        /// No tool runs: a signal ends the process.
        idle: Arc<AtomicBool>,
        /// The running tool is `probe-rs download`.
        download: AtomicBool,
        /// The running tool is `probe-rs run` (an interrupt is passed on).
        run: AtomicBool,
        /// Signals counted while the current tool ran.
        count: AtomicUsize,
        /// A signal was counted at some point.
        ever: AtomicBool,
        /// A Katapult transfer runs: signals are only counted.
        transfer: AtomicBool,
    }

    impl Interrupts {
        /// Signals counted while the current (or last) tool ran.
        pub fn count(&self) -> usize {
            self.count.load(Ordering::SeqCst)
        }
        /// Whether any signal was counted in this process.
        pub fn ever(&self) -> bool {
            self.ever.load(Ordering::SeqCst)
        }
        pub(crate) fn arm_transfer(&self) {
            self.transfer.store(true, Ordering::SeqCst);
            self.idle.store(false, Ordering::SeqCst);
        }
        pub(crate) fn disarm_transfer(&self) {
            self.transfer.store(false, Ordering::SeqCst);
            self.idle.store(true, Ordering::SeqCst);
        }
        pub(crate) fn arm(&self, download: bool, run: bool) {
            self.count.store(0, Ordering::SeqCst);
            self.download.store(download, Ordering::SeqCst);
            self.run.store(run, Ordering::SeqCst);
            self.idle.store(false, Ordering::SeqCst);
        }
        pub(crate) fn disarm(&self) {
            self.idle.store(true, Ordering::SeqCst);
        }
    }

    static STATE: OnceLock<Option<Interrupts>> = OnceLock::new();

    /// Install the handlers (once per process); `None` if they could not
    /// be installed (then the default actions stay).
    pub fn install() -> Option<&'static Interrupts> {
        STATE.get_or_init(init).as_ref()
    }

    fn init() -> Option<Interrupts> {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        let idle = Arc::new(AtomicBool::new(true));
        for sig in [SIGINT, SIGTERM, SIGHUP] {
            signal_hook::flag::register_conditional_shutdown(sig, 128 + sig, Arc::clone(&idle))
                .ok()?;
        }
        let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP]).ok()?;
        // A plain OS thread blocking on signal-hook's pipe, outside any
        // virtual world (as the daemon's): it only counts and prints.
        #[allow(clippy::disallowed_methods)]
        std::thread::Builder::new()
            .name("flash-signals".into())
            .spawn(move || {
                for sig in signals.forever() {
                    let Some(Some(s)) = STATE.get() else { continue };
                    if s.idle.load(Ordering::SeqCst) {
                        continue;
                    }
                    s.ever.store(true, Ordering::SeqCst);
                    let n = s.count.fetch_add(1, Ordering::SeqCst) + 1;
                    let name = match sig {
                        SIGINT => "SIGINT",
                        SIGTERM => "SIGTERM",
                        _ => "SIGHUP",
                    };
                    // Writes ignore errors: after a hangup the terminal
                    // returns EIO, and `eprintln!` would panic.
                    let mut e = std::io::stderr();
                    if s.transfer.load(Ordering::SeqCst) {
                        let _ = writeln!(
                            e,
                            "\n{name}: stopping after the current Katapult block (the bootloader stays waiting; locks are held until then)"
                        );
                    } else if n == 1 && s.download.load(Ordering::SeqCst) {
                        let _ = writeln!(
                            e,
                            "\n{name}: interrupt held until `probe-rs download` ends (a cut-off write leaves a partial image); \
                             the board will NOT be reset afterwards. Interrupt again to stop the write now."
                        );
                    } else if n == 1 && s.run.load(Ordering::SeqCst) {
                        let _ = writeln!(
                            e,
                            "\n{name}: passed on to `probe-rs run` as SIGINT (it ends and leaves the board running). Interrupt again to stop it at once."
                        );
                    } else {
                        let _ = writeln!(e, "\n{name}: stopping the running probe-rs");
                    }
                }
            })
            .ok()?;
        Some(Interrupts {
            idle,
            download: AtomicBool::new(false),
            run: AtomicBool::new(false),
            count: AtomicUsize::new(0),
            ever: AtomicBool::new(false),
            transfer: AtomicBool::new(false),
        })
    }
}

impl kiseki_term::Term for SystemEnv {
    fn line(&mut self, text: &str) {
        // A failed write is ignored (StdTerm): after a hangup `println!`
        // would panic (exit 101 instead of the flash's own code).
        self.end_bar();
        kiseki_term::StdTerm::stdout().line(text);
    }

    fn confirm(&mut self, question: &str) -> bool {
        if !self.interactive() {
            return false;
        }
        self.end_bar();
        kiseki_term::StdTerm::stdout().prompt(question)
    }
}

impl Env for SystemEnv {
    fn clock(&self) -> Clock {
        self.clock.clone()
    }

    fn usb_devices(&self) -> Vec<(String, PathBuf)> {
        crate::usb::kiseki_devices(&kiseki_link::owner::identity_roots().by_id)
    }

    fn usb_path(&self, path: &Path) -> Option<String> {
        crate::usb::usb_path(&kiseki_link::owner::identity_roots().sys, path)
    }

    fn open(&mut self, path: &str) -> Result<Box<dyn Session>, String> {
        let link = SerialLink::open(path).map_err(|e| format!("{path}: {e}"))?;
        let mut client = Client::new(link);
        client.timeout = Duration::from_millis(500);
        Ok(Box::new(SerialSession { client }))
    }

    fn run(&mut self, cmd: &ExtCommand, timeout: Duration) -> Result<Option<i32>, String> {
        let mut c = self.command(cmd);
        c.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        let mut child = self.spawn(c, cmd)?;
        self.wait(&mut child, cmd, timeout)
    }

    fn capture(
        &mut self,
        cmd: &ExtCommand,
        timeout: Duration,
    ) -> Result<(Option<i32>, String), String> {
        let mut c = self.command(cmd);
        c.stdout(Stdio::piped()).stderr(Stdio::inherit());
        let mut child = self.spawn(c, cmd)?;
        // `probe-rs list` prints a few lines: far below a pipe's buffer, so
        // reading after the exit cannot block the child.
        let code = self.wait(&mut child, cmd, timeout)?;
        let mut out = String::new();
        if let Some(mut o) = child.stdout.take() {
            let _ = o.read_to_string(&mut out);
        }
        Ok((code, out))
    }

    fn interactive(&self) -> bool {
        self.interactive
            .unwrap_or_else(|| std::io::stdin().is_terminal())
    }

    fn progress(&self, phase: Phase, done: usize, total: usize) {
        let mut err = std::io::stderr();
        if !err.is_terminal() {
            return;
        }
        draw_bar(&self.bar_open, &mut err, phase, done, total);
    }

    fn interrupted(&self) -> bool {
        interrupt::install().is_some_and(interrupt::Interrupts::ever)
    }

    fn is_katapult(&self, node: &Path) -> bool {
        crate::usb::is_katapult(&kiseki_link::owner::identity_roots().sys, node)
    }

    fn usb_ttys(&self) -> Vec<crate::usb::TtyDevice> {
        crate::usb::usb_ttys(&kiseki_link::owner::identity_roots().sys, &self.dev_root)
    }

    fn tty_driver(&self, node: &Path) -> Option<String> {
        crate::usb::tty_driver(&kiseki_link::owner::identity_roots().sys, node)
    }

    fn touch_1200(&mut self, path: &str) -> Result<Option<String>, String> {
        use serialport::SerialPort as _;
        let _own = kiseki_link::owner::claim_all(&[kiseki_link::owner::Claim::Serial(path.into())])
            .map_err(|e| format!("{path}: {e}"))?;
        let mut port = serialport::new(path, 1200)
            .open_native()
            .map_err(|e| format!("{path}: {e}"))?;
        // From here the device has seen 1200 baud: a failing DTR request is
        // not proof that nothing happened (the trait's doc).
        Ok(port
            .write_data_terminal_ready(true)
            .and_then(|()| port.write_data_terminal_ready(false))
            .err()
            .map(|e| format!("{path}: {e}")))
    }

    fn open_katapult(
        &mut self,
        node: &Path,
    ) -> Result<Box<dyn crate::katapult::client::Port>, String> {
        // USB CDC-ACM ignores the rate; 250000 is what a UART build would use.
        open_raw(&node.display().to_string(), 250_000)
    }

    fn claim_port(
        &mut self,
        path: &str,
    ) -> Result<Vec<kiseki_link::owner::Ownership>, kiseki_link::owner::OwnershipError> {
        kiseki_link::owner::claim_all(&[kiseki_link::owner::Claim::Serial(path.into())])
    }

    fn open_uart(&mut self, path: &str, baud: u32) -> Result<Box<dyn Session>, String> {
        let link = SerialLink::open_at(path, baud).map_err(|e| format!("{path}: {e}"))?;
        let mut client = Client::new(link);
        client.timeout = Duration::from_millis(500);
        Ok(Box::new(SerialSession { client }))
    }

    fn open_katapult_uart(
        &mut self,
        path: &str,
        baud: u32,
    ) -> Result<Box<dyn crate::katapult::client::Port>, String> {
        open_raw(path, baud)
    }

    fn can_port(
        &mut self,
        iface: &str,
        filters: &[(u32, u32)],
    ) -> Result<Box<dyn crate::katapult::can::CanPort>, String> {
        open_can_port(iface, filters)
    }

    fn rom_loaders(&self) -> Vec<String> {
        crate::usb::rom_loaders(&kiseki_link::owner::identity_roots().sys)
    }

    fn open_klipper(
        &mut self,
        path: &str,
        baud: u32,
    ) -> Result<Box<dyn crate::katapult::client::Port>, String> {
        open_raw(path, baud)
    }

    fn rp_boot_devices(&self) -> Vec<crate::picoboot::usb::BootDevice> {
        crate::picoboot::usb::boot_devices(
            &kiseki_link::owner::identity_roots().sys,
            &self.dev_root,
        )
    }

    fn open_picoboot(
        &mut self,
        dev: &crate::picoboot::usb::BootDevice,
    ) -> Result<Box<dyn crate::picoboot::PicobootUsb>, String> {
        Ok(Box::new(crate::picoboot::usb::open(dev)?))
    }

    fn hold_interrupts(&mut self, on: bool) {
        if let Some(i) = interrupt::install() {
            if on {
                i.arm_transfer();
            } else {
                i.disarm_transfer();
            }
        }
    }
}

/// Claim the serial node `shown` and open it at `baud`, 8N1 without flow
/// control, non-blocking: the raw byte port to Katapult.
fn open_raw(shown: &str, baud: u32) -> Result<Box<dyn crate::katapult::client::Port>, String> {
    let own = kiseki_link::owner::claim_all(&[kiseki_link::owner::Claim::Serial(shown.into())])
        .map_err(|e| format!("{shown}: {e}"))?;
    let port = serialport::new(shown, baud)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(serialport::FlowControl::None)
        .timeout(Duration::from_millis(10))
        .open_native()
        .map_err(|e| format!("{shown}: {e}"))?;
    set_nonblocking(&port).map_err(|e| format!("{shown}: {e}"))?;
    Ok(Box::new(RawPort { port, _own: own }))
}

/// A raw serial port to Katapult, with its node lock.
struct RawPort {
    port: serialport::TTYPort,
    _own: Vec<kiseki_link::owner::Ownership>,
}

impl crate::katapult::client::Port for RawPort {
    fn send(
        &mut self,
        bytes: &[u8],
        wait: Duration,
    ) -> Result<(), crate::katapult::client::SendError> {
        send_bounded(&mut self.port, bytes, wait)
    }

    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        use serialport::SerialPort as _;
        self.port
            .set_timeout(wait.max(Duration::from_millis(1)))
            .map_err(|e| e.to_string())?;
        read_result(self.port.read(buf))
    }
}

/// A read's result for [`Port::recv`]: a timeout or an interrupted read (a
/// signal, so Ctrl-C) is "nothing arrived" (the caller's wait loop
/// recomputes the time left), not a link failure.
fn read_result(r: std::io::Result<usize>) -> Result<usize, String> {
    match r {
        Ok(n) => Ok(n),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
            ) =>
        {
            Ok(0)
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Switch `port` to non-blocking mode: a write then takes what fits and
/// returns instead of blocking (without it a `write` that has begun waits
/// for the whole buffer however long the device does not read, past any
/// timeout); reads still wait in poll for serialport's timeout.
fn set_nonblocking(port: &serialport::TTYPort) -> std::io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let fd = port.as_raw_fd();
    let fl = nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_GETFL).map_err(std::io::Error::from)?;
    let fl = nix::fcntl::OFlag::from_bits_truncate(fl) | nix::fcntl::OFlag::O_NONBLOCK;
    nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_SETFL(fl)).map_err(std::io::Error::from)?;
    Ok(())
}

/// Write all of `bytes` to `port` (non-blocking, [`set_nonblocking`])
/// within `wait`, with the port's timeout
/// set explicitly for every write (a `recv` leaves it as low as 1 ms). A
/// write still blocked at the end is [`SendError::Timeout`]: Katapult busy
/// erasing flash does not read, the USB OUT transfer is NAKed and the
/// kernel's buffer fills; that is not a link failure.
///
/// [`SendError::Timeout`]: crate::katapult::client::SendError::Timeout
fn send_bounded(
    port: &mut serialport::TTYPort,
    bytes: &[u8],
    wait: Duration,
) -> Result<(), crate::katapult::client::SendError> {
    use crate::katapult::client::SendError;
    use serialport::SerialPort as _;
    let clock = kiseki_time::current();
    let end = clock.now() + wait;
    let mut rest = bytes;
    while !rest.is_empty() {
        let left = end.saturating_duration_since(clock.now());
        if left.is_zero() {
            return Err(SendError::Timeout);
        }
        port.set_timeout(left.max(Duration::from_millis(1)))
            .map_err(|e| SendError::Link(e.to_string()))?;
        match port.write(rest) {
            Ok(0) => return Err(SendError::Link("the port took no bytes".into())),
            Ok(n) => rest = &rest[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(SendError::Link(e.to_string())),
        }
    }
    Ok(())
}

/// Opens SocketCAN interface `iface`, with `filters` (none: every frame).
#[cfg(target_os = "linux")]
fn open_can_port(
    iface: &str,
    filters: &[(u32, u32)],
) -> Result<Box<dyn crate::katapult::can::CanPort>, String> {
    use kiseki_link::socketcan_io::SocketCanIo;
    let io = if filters.is_empty() {
        SocketCanIo::open(iface)
    } else {
        SocketCanIo::open_filtered(iface, filters)
    }
    .map_err(|e| format!("CAN interface {iface}: {e:?}"))?;
    Ok(Box::new(SockPort(io)))
}

/// CAN goes through SocketCAN, which only Linux has.
#[cfg(not(target_os = "linux"))]
fn open_can_port(
    iface: &str,
    _filters: &[(u32, u32)],
) -> Result<Box<dyn crate::katapult::can::CanPort>, String> {
    Err(format!(
        "CAN interface {iface}: CAN (SocketCAN) is only available on Linux"
    ))
}

/// A SocketCAN socket as a [`crate::katapult::can::CanPort`].
#[cfg(target_os = "linux")]
struct SockPort(kiseki_link::socketcan_io::SocketCanIo);

#[cfg(target_os = "linux")]
impl crate::katapult::can::CanPort for SockPort {
    fn send(&mut self, f: &kiseki_link::can::CanFrame) -> Result<(), String> {
        // The kernel's transmit queue can be full for a moment at 1 Mbit/s:
        // retry for up to the link's own send timeout.
        let clock = kiseki_time::current();
        let end = clock.now() + kiseki_link::canlink::SEND_TIMEOUT;
        loop {
            match kiseki_link::can::CanFrameIo::try_send_frame(&mut self.0, f) {
                Ok(()) => return Ok(()),
                Err(kiseki_link::can::TrySendError::Full) if clock.now() < end => {
                    clock.sleep(kiseki_link::canlink::FULL_RETRY);
                }
                Err(e) => return Err(format!("{e:?}")),
            }
        }
    }
    fn recv(&mut self, wait: Duration) -> Result<Option<kiseki_link::can::CanFrame>, String> {
        kiseki_link::mem::BlockingCanIo::recv_frame_timeout(&mut self.0, wait)
            .map_err(|e| format!("{e:?}"))
    }
}

/// A [`crate::katapult::can::CanPort`] as kiseki-link's frame I/O, for
/// discovery and node links (`CanLink`).
pub struct DynCan(pub Box<dyn crate::katapult::can::CanPort>);

impl kiseki_link::can::CanFrameIo for DynCan {
    type Error = String;
    fn try_send_frame(
        &mut self,
        f: &kiseki_link::can::CanFrame,
    ) -> Result<(), kiseki_link::can::TrySendError<String>> {
        self.0.send(f).map_err(kiseki_link::can::TrySendError::Io)
    }
    fn try_recv_frame(&mut self) -> Result<Option<kiseki_link::can::CanFrame>, String> {
        self.0.recv(Duration::ZERO)
    }
}

impl kiseki_link::mem::BlockingCanIo for DynCan {
    fn recv_frame_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<kiseki_link::can::CanFrame>, String> {
        self.0.recv(timeout)
    }
}

/// A session over a serial link.
type SerialSession = LinkSession<SerialLink>;

/// A session over any link (serial, or a CAN node link).
pub(crate) struct LinkSession<L: kiseki_link::BlockingLink> {
    pub(crate) client: Client<L>,
}

impl<L: kiseki_link::BlockingLink> Session for LinkSession<L>
where
    L::Error: std::fmt::Debug,
{
    fn identify(&mut self) -> Result<Identity, String> {
        self.client.identify_stable().map_err(|e| e.to_string())
    }

    fn read_state(&mut self) -> Result<BoardState, String> {
        read_state(&mut self.client)
    }

    fn enter_bootloader(&mut self) -> Result<kiseki_proto::BootloaderKind, EnterError> {
        use kiseki_proto::{BOOTLOADER_MAGIC, BootloaderEnter, BootloaderEnterEp};
        // `Client::request` checks no schema: the request and its reply are
        // frozen (K-924).
        match self.client.request::<BootloaderEnterEp>(&BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        }) {
            Ok(Ok(a)) => Ok(a.kind),
            Ok(Err(e)) => Err(EnterError::Refused(e)),
            Err(e @ kiseki_host::HostError::Wire(_)) => {
                Err(EnterError::NotUnderstood(e.to_string()))
            }
            Err(e) => Err(EnterError::NoReply(e.to_string())),
        }
    }
}

impl<L: kiseki_link::BlockingLink> LinkSession<L>
where
    L::Error: std::fmt::Debug,
{
    /// The frozen `kiseki/chip-id` (K-924): `Ok(Some(uid_hash))`, with 0
    /// for a chip without a unique id; `Ok(None)` when the image is older
    /// than the message (the unknown-key error reply); `Err` when nothing
    /// usable came back.
    pub(crate) fn chip_id(&mut self) -> Result<Option<u64>, String> {
        match self.client.chip_id_stable() {
            Ok(c) => Ok(Some(c.uid_hash)),
            Err(kiseki_host::HostError::Wire(_)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The state reads over any link (requests that exist in this schema:
/// Describe and Position per motor; heaters are not read, K-515).
pub fn read_state<L: kiseki_link::BlockingLink>(c: &mut Client<L>) -> Result<BoardState, String>
where
    L::Error: std::fmt::Debug,
{
    let id = c.identity().copied();
    if id.is_some_and(|i| i.schema_hash != SCHEMA_HASH) {
        return Err("the image's schema differs from this host's".into());
    }
    let info = c.request::<Describe>(&()).map_err(|e| e.to_string())?;
    let mut st = BoardState {
        uid_hash: (info.uid_hash != 0).then_some(info.uid_hash),
        ..BoardState::default()
    };
    for motor in 0..info.caps.motors {
        if info.caps.unavailable_motors & (1u8.checked_shl(u32::from(motor)).unwrap_or(0)) != 0 {
            continue;
        }
        match c
            .request::<Position>(&GetPosition { motor })
            .map_err(|e| e.to_string())?
        {
            Ok(r) => {
                if r.enabled {
                    st.enabled.push(motor);
                }
                if r.moving {
                    st.moving.push(motor);
                }
            }
            Err(e) => return Err(format!("motor {motor}: {e:?}")),
        }
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::{send_bounded, set_nonblocking};
    use crate::katapult::client::SendError;
    use std::time::Duration;

    /// A reader that does not read (Katapult erasing): the write blocks
    /// once the pty's buffer is full and ends as a timeout after its wait,
    /// not as a link failure. A reader that drains lets a large write
    /// through.
    #[test]
    fn a_blocked_write_is_a_timeout_not_a_link_failure() {
        use std::io::Read;
        let (mut master, mut slave) = serialport::TTYPort::pair().unwrap();
        set_nonblocking(&slave).unwrap();
        let big = vec![0x55u8; 1 << 20];
        let r = send_bounded(&mut slave, &big, Duration::from_millis(100));
        assert_eq!(r, Err(SendError::Timeout));
        // Drain on another thread: the next write completes.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = stop.clone();
        let j = kiseki_time::Clock::real()
            .spawn("drain", move || {
                use serialport::SerialPort as _;
                master.set_timeout(Duration::from_millis(10)).unwrap();
                let mut buf = [0u8; 4096];
                while !s2.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = master.read(&mut buf);
                }
            })
            .unwrap();
        let r = send_bounded(&mut slave, &big[..64 * 1024], Duration::from_secs(20));
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        j.join().unwrap();
        assert_eq!(r, Ok(()));
    }
}

#[cfg(test)]
mod read_result_tests {
    use super::read_result;
    use std::io::{Error, ErrorKind};

    #[test]
    fn an_interrupted_read_is_not_a_link_failure() {
        assert_eq!(read_result(Ok(5)), Ok(5));
        assert_eq!(read_result(Err(ErrorKind::Interrupted.into())), Ok(0));
        assert_eq!(read_result(Err(ErrorKind::TimedOut.into())), Ok(0));
        assert!(read_result(Err(Error::other("gone"))).is_err());
    }
}

/// Draws one frame of the bar; the line ends when `done >= total`,
/// otherwise `open` records that a newline is still owed.
fn draw_bar(open: &AtomicBool, w: &mut impl Write, phase: Phase, done: usize, total: usize) {
    let end = done >= total;
    let nl = if end { "\n" } else { "" };
    let _ = write!(w, "\r{}{nl}", progress_bar(phase, done, total));
    let _ = w.flush();
    open.store(!end, Ordering::Relaxed);
}

/// Writes the owed newline of an open bar.
fn end_open_bar(open: &AtomicBool, w: &mut impl Write) {
    if open.swap(false, Ordering::Relaxed) {
        let _ = writeln!(w);
        let _ = w.flush();
    }
}

#[cfg(test)]
mod progress_bar_tests {
    use super::{Phase, draw_bar, end_open_bar, progress_bar};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_bar_left_open_is_ended_before_a_message() {
        let open = AtomicBool::new(false);
        let mut out = Vec::new();
        draw_bar(&open, &mut out, Phase::Writing, 1, 4);
        // The stage fails here: the next `say` ends the line first.
        end_open_bar(&open, &mut out);
        end_open_bar(&open, &mut out); // nothing owed any more
        let s = String::from_utf8(out).unwrap();
        assert!(s.ends_with("25%\n"), "{s:?}");
        assert_eq!(s.matches('\n').count(), 1);
    }

    #[test]
    fn a_finished_bar_owes_no_newline() {
        let open = AtomicBool::new(false);
        let mut out = Vec::new();
        draw_bar(&open, &mut out, Phase::Verifying, 2, 2);
        end_open_bar(&open, &mut out);
        assert_eq!(String::from_utf8(out).unwrap().matches('\n').count(), 1);
    }

    #[test]
    fn the_bar_fills_up() {
        assert_eq!(
            progress_bar(Phase::Writing, 52, 100),
            "writing   [##########..........]  52%"
        );
        assert_eq!(
            progress_bar(Phase::Verifying, 0, 7),
            "verifying [....................]   0%"
        );
        assert_eq!(
            progress_bar(Phase::Verifying, 7, 7),
            "verifying [####################] 100%"
        );
    }
}
