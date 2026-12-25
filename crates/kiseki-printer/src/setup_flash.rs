// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Flashing a device from the daemon (`setup.flash.*`): the pieces that
//! do not need the daemon's core. The core (`core.rs`) holds the one job,
//! ends the session before the tool starts and brings it back after.
//!
//! * Which devices: a device of the printer config **on disk** whose
//!   method, as `ks-fw` chooses it, is one the tool drives without a
//!   person: Katapult over USB, CAN or a UART and the RP2040 ROM bootloader
//!   ([`DRIVEN`]); the board is found by its device id and its identity
//!   checked by the tool. A debug probe (wiring, the heaters stay on), a
//!   UF2 copy (a mounted drive), an SD card and a board without a method
//!   are refused with the by-hand route ([`refusal`]).
//! * The child: `ks-fw flash --config=<file> --device=<name>
//!   [--board-dir=<d>].. [--include-dir=<d>].. [--elf=<image>] --yes`
//!   (`--dry-run` for the plan, [`args`]). `--elf` only in a deploy tree:
//!   the device's image there, which the plan shown to the user names.
//!   Every argument comes from the daemon's own options and the config;
//!   the device name is the config's, after the client's text was matched
//!   against it. No shell; standard input
//!   closed (a question the tool would ask is a refusal); `NO_COLOR=1` and
//!   `KISEKI_DATA` (the daemon's data directory) added to the daemon's
//!   environment; its own process group (a terminal's Ctrl-C on the daemon
//!   does not reach it, and the daemon's signals go to the whole group).
//! * Its output goes to a file (`<state>/flash/job.log`), not a pipe, so
//!   that its writes never fail for a reader that went away. The daemon
//!   reads the file as it grows into a bounded log ([`Jobs`]).
//! * **A daemon stop interrupts the flash where the daemon runs as the
//!   shipped systemd unit**: a stop or restart of the unit (and the
//!   restart after a crash) signals every process of the unit, `ks-fw`
//!   included; `ks-fw` stops between two blocks and leaves the board in its
//!   bootloader, possibly with a partial image. The daemon itself does not
//!   stop the tool when it stops: where the tool survives (a daemon started
//!   by hand or by another supervisor), the next start follows it. A record
//!   (`<state>/flash/job.json`: pid, start time, boot) is written before
//!   the tool starts, so the next start finds the flash whether the tool
//!   still runs, has ended, or never started ([`adopt`]); none of those is
//!   silent.
//! * Time limit ([`FlashOptions::time_limit`], real time, counted from the
//!   tool's start also across a daemon restart): past it the tool's group
//!   gets SIGTERM (`ks-fw` stops between two Katapult blocks and leaves the
//!   board in its bootloader), past [`FlashOptions::kill_grace`] more
//!   SIGKILL, and past the grace again the daemon stops waiting for a tool
//!   it cannot end ([`Watched::Unstoppable`]).
//! * What the job left the board in comes from the exit status and, where
//!   that does not tell, `ks-fw`'s closing line ([`outcome`]); when neither
//!   tells, the board is taken to hold a partial image.
// A child process and a file it writes: the time limit is real time (the
// child is real); the polls go through the daemon's clock, so a virtual
// world runs on while a child runs.

use crate::setup::Setup;
use crate::setup_firmware::{FwHost, Observed};
use kiseki_api::setup_firmware::{FirmwareStatus, FwDevice};
use kiseki_api::setup_flash::{
    FLASH_LOG_LINE, FLASH_LOG_LINES, FlashBoard, FlashJob, FlashJobResult, FlashPhase, FlashPlan,
    FlashState,
};
use kiseki_api::{ApiError, ErrorCode};
use kiseki_time::Clock;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The methods the daemon runs `ks-fw flash` for: the tool finds the
/// board by its id and checks its identity, so `--yes` is the only answer
/// it needs.
pub const DRIVEN: [&str; 4] = [
    "katapult-usb",
    "katapult-can",
    "katapult-uart",
    "rp2040-rom",
];

/// A heater reading above this refuses a flash (°C; decision 8's
/// recommendation).
pub const HEATER_LIMIT_C: f64 = 50.0;

/// The longest a flash may run (a build in a checkout included).
pub const FLASH_TIME_LIMIT: Duration = Duration::from_secs(20 * 60);

/// After SIGTERM, the wait before SIGKILL; after SIGKILL, the wait before
/// the daemon gives up on the tool.
pub const KILL_GRACE: Duration = Duration::from_secs(30);

/// The line the stand-in for `ks-fw` (`tests/fw-standin.sh`) prints in its
/// dry run. A `--sim --sim-flash` daemon runs no tool whose dry run lacks
/// it: a real `ks-fw` would reach a real board on this computer.
pub const STANDIN_MARK: &str = "stand-in: this tool touches no board";

/// `ks-fw`'s closing lines (`kiseki_flash::NOTHING_TOUCHED` and
/// `NOTHING_WRITTEN`; a test ties them).
pub const NOTHING_TOUCHED: &str = "Nothing was touched.";
/// See [`NOTHING_TOUCHED`].
pub const NOTHING_WRITTEN: &str = "Nothing was written.";

/// The longest a dry run may take.
pub const PLAN_TIME_LIMIT: Duration = Duration::from_secs(60);

/// The bytes of a dry run's output kept.
pub const PLAN_MAX: usize = 64 * 1024;

/// The bytes of a flash log the daemon reads; the rest stays in the file.
pub const LOG_READ_MAX: u64 = 16 << 20;

/// The directory under the printer's data directory.
pub const FLASH_DIR: &str = "flash";

/// How often a running tool is looked at.
const POLL: Duration = Duration::from_millis(50);

/// Called with a device's name after the tool flashed it (exit 0).
pub type OnFlashed = std::sync::Arc<dyn Fn(&str) + Send + Sync>;

/// How the daemon flashes (`ks-printer serve` options).
#[derive(Clone)]
pub struct FlashOptions {
    /// A `--sim` daemon may run its `--fw-tool`'s flash (`--sim-flash`:
    /// for a stand-in tool; a real `ks-fw` would reach a real board).
    pub sim_allowed: bool,
    /// [`FLASH_TIME_LIMIT`].
    pub time_limit: Duration,
    /// [`KILL_GRACE`].
    pub kill_grace: Duration,
    /// Called after a flash that succeeded, before the session comes back
    /// (`--sim-flash`: the simulated device then runs the config's build).
    pub on_flashed: Option<OnFlashed>,
}

impl std::fmt::Debug for FlashOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlashOptions")
            .field("sim_allowed", &self.sim_allowed)
            .field("time_limit", &self.time_limit)
            .field("kill_grace", &self.kill_grace)
            .field("on_flashed", &self.on_flashed.is_some())
            .finish()
    }
}

impl Default for FlashOptions {
    fn default() -> Self {
        FlashOptions {
            sim_allowed: false,
            time_limit: FLASH_TIME_LIMIT,
            kill_grace: KILL_GRACE,
            on_flashed: None,
        }
    }
}

fn err(code: ErrorCode, m: impl Into<String>) -> ApiError {
    ApiError::new(code, m)
}

/// What to do by hand for a method the daemon does not drive.
pub fn by_hand(method: &str) -> &'static str {
    match method {
        "probe-rs" => {
            "a debug probe must be wired to the board, and it leaves the heater outputs as they \
             are: flash it by hand (\"Manual instructions\", or 05-flashing.md \"Debug probe\")"
        }
        "uf2-copy" => {
            "copying a UF2 file needs the board's boot drive mounted: flash it by hand (\"Manual \
             instructions\")"
        }
        _ => "flash it by hand (\"Manual instructions\")",
    }
}

/// Why the daemon cannot flash `d` itself, `None` when it can (as far as
/// the config, the method, the tool and the image tell; the printer's
/// state is checked at the start).
pub fn refusal(st: &FirmwareStatus, d: &FwDevice, host: &FwHost) -> Option<String> {
    if host.tool.is_none() {
        return Some(
            "the daemon has no ks-fw to run (a release package and a deploy have one beside \
             ks-printer; in a checkout give --fw-tool): flash by hand"
                .into(),
        );
    }
    if host.sim && !host.flash.sim_allowed {
        return Some(
            "the daemon simulates the printer (--sim): its ks-fw would reach a real board on this \
             computer, so flashing from the page is off (--sim-flash turns it on, for a stand-in \
             tool)"
                .into(),
        );
    }
    if d.simulated {
        return Some(
            d.no_method
                .clone()
                .unwrap_or_else(|| "a simulated board: nothing to flash".into()),
        );
    }
    let Some(auto) = d.methods.iter().find(|m| m.auto) else {
        return Some(format!(
            "{}: flash it by hand (\"Manual instructions\")",
            d.no_method
                .as_deref()
                .unwrap_or("ks-fw has no method for it")
        ));
    };
    if !DRIVEN.contains(&auto.id.as_str()) {
        return Some(by_hand(&auto.id).to_string());
    }
    if let Some(u) = &d.unbuildable {
        return Some(format!("no firmware can be built for it: {u}"));
    }
    if let Some(deploy) = &st.deploy {
        return d.deployed_image.is_none().then(|| {
            format!(
                "no ELF file in {deploy}/fw/ is named for this device (<deployed config>-{}.elf): \
                 deploy again with this printer's config, or flash by hand with --elf",
                d.name
            )
        });
    }
    if !d.saved_image && !st.toolchain {
        return Some(format!(
            "no saved image of this build and no toolchain here ({}): build it on another machine \
             (Request zip), import the images, then flash",
            st.toolchain_note
        ));
    }
    None
}

/// A device name that is safe as an argument even without the `=` form.
fn plain_name(n: &str) -> bool {
    let mut c = n.chars();
    c.next().is_some_and(|f| f.is_ascii_alphanumeric())
        && c.all(|x| x.is_ascii_alphanumeric() || matches!(x, '.' | '-' | '_'))
}

/// A device of the config on disk that the daemon can flash: the
/// firmware status and the device, its method (`ks-fw`'s choice).
pub fn resolve(
    setup: &Setup,
    device: &str,
) -> Result<(FirmwareStatus, FwDevice, String), ApiError> {
    let st = crate::setup_firmware::status(setup, &Observed::default());
    if st.devices.is_empty() {
        return Err(err(
            ErrorCode::Refused,
            format!(
                "the printer config does not load ({}): nothing to flash",
                st.problem.as_deref().unwrap_or("no devices")
            ),
        ));
    }
    let Some(d) = st.devices.iter().find(|d| d.name == device).cloned() else {
        let names: Vec<&str> = st.devices.iter().map(|d| d.name.as_str()).collect();
        return Err(err(
            ErrorCode::NotFound,
            format!(
                "no device `{}` in the printer config (its devices: {})",
                device.chars().take(64).collect::<String>(),
                names.join(", ")
            ),
        ));
    };
    if !plain_name(&d.name) {
        return Err(err(
            ErrorCode::Refused,
            format!(
                "the device name `{}` is not plain (letters, digits, `.`, `-`, `_`): flash it by hand",
                d.name
            ),
        ));
    }
    if let Some(why) = &d.flash_refusal {
        return Err(err(ErrorCode::Refused, format!("{}: {why}", d.name)));
    }
    let method = d
        .methods
        .iter()
        .find(|m| m.auto)
        .map(|m| m.id.clone())
        .unwrap_or_default();
    Ok((st, d, method))
}

/// `ks-fw flash`'s arguments for `d` (a device of the config).
pub fn args(setup: &Setup, d: &FwDevice, dry_run: bool) -> Vec<OsString> {
    let device = &d.name;
    let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let eq = |flag: &str, p: &Path| {
        let mut s = OsString::from(flag);
        s.push("=");
        s.push(abs(p).as_os_str());
        s
    };
    let o = setup.setup_options();
    let mut a: Vec<OsString> = vec![
        "flash".into(),
        eq("--config", setup.config_path()),
        format!("--device={device}").into(),
    ];
    for d in &o.board_dirs {
        a.push(eq("--board-dir", d));
    }
    for d in &o.include_dirs {
        a.push(eq("--include-dir", d));
    }
    if let Some(image) = &d.deployed_image {
        a.push(eq("--elf", Path::new(image)));
    }
    a.push(if dry_run { "--dry-run" } else { "--yes" }.into());
    a
}

/// The flash directory under the printer's data directory, made (0700).
pub fn flash_dir(setup: &Setup) -> Result<PathBuf, ApiError> {
    let d = setup.data_dir().join(FLASH_DIR);
    std::fs::create_dir_all(&d)
        .and_then(|()| {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))
        })
        .map_err(|e| err(ErrorCode::Io, format!("{}: {e}", d.display())))?;
    Ok(d)
}

/// Start the tool with `args`, its output (both streams) appended to
/// `log` (made anew, mode 0600).
pub fn spawn(
    tool: &Path,
    args: &[OsString],
    kiseki_data: Option<&Path>,
    log: &Path,
) -> std::io::Result<std::process::Child> {
    spawn_job(tool, args, kiseki_data, log, None)
}

/// [`spawn`], for a flash job: `job` is given to the tool (and to every
/// process it starts) as [`JOB_ENV`], so that a record that names no
/// process still finds it ([`find_marked`]).
pub fn spawn_job(
    tool: &Path,
    args: &[OsString],
    kiseki_data: Option<&Path>,
    log: &Path,
    job: Option<&str>,
) -> std::io::Result<std::process::Child> {
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::os::unix::process::CommandExt as _;
    let _ = std::fs::remove_file(log);
    let f = std::fs::OpenOptions::new()
        .create_new(true)
        .append(true)
        .mode(0o600)
        .open(log)?;
    let mut cmd = std::process::Command::new(tool);
    if let Some(d) = kiseki_data {
        cmd.env(kiseki_config::data_dir::ENV, d);
    }
    if let Some(j) = job {
        cmd.env(JOB_ENV, j);
    }
    cmd.args(args)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .stdout(f.try_clone()?)
        .stderr(f)
        .process_group(0)
        .spawn()
}

/// The environment variable that carries a flash job's id into its tool.
pub const JOB_ENV: &str = "KISEKI_FLASH_JOB";

/// A process of this computer that carries `JOB_ENV=<job>` and runs:
/// its pid and [`start_ticks`] (the earliest started, if several: the
/// tool before its children). `Ok(None)`: no such process (the tool never
/// started or has ended). `Err`: `/proc` cannot be listed, so it is not
/// known. A process whose environment cannot be read (another user's)
/// is not this daemon's tool, which runs as the daemon's user.
pub fn find_marked(job: &str) -> std::io::Result<Option<(u32, u64)>> {
    let want = format!("{JOB_ENV}={job}");
    let mut best: Option<(u32, u64)> = None;
    for e in std::fs::read_dir("/proc")? {
        let Some(pid) = e
            .ok()
            .and_then(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()))
        else {
            continue;
        };
        let Ok(env) = std::fs::read(format!("/proc/{pid}/environ")) else {
            continue;
        };
        if !env.split(|b| *b == 0).any(|v| v == want.as_bytes()) {
            continue;
        }
        if let Some(t) = start_ticks(pid)
            && best.is_none_or(|(_, b)| t < b)
        {
            best = Some((pid, t));
        }
    }
    Ok(best)
}

/// A child's start time in clock ticks since boot (`/proc/<pid>/stat`,
/// field 22): with the pid, it names one process (a pid is reused).
pub fn start_ticks(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &s[s.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // Fields from 3 (the state) on: 22 is index 19.
    if f.first() == Some(&"Z") {
        return None;
    }
    f.get(19)?.parse().ok()
}

/// The process `pid` started at `ticks` still runs.
pub fn alive(pid: u32, ticks: u64) -> bool {
    start_ticks(pid) == Some(ticks)
}

/// This boot of the computer (`/proc/sys/kernel/random/boot_id`): a record
/// from another boot names no process of this one.
pub fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_string())
}

/// How long the process that started at `ticks` ([`start_ticks`], this
/// boot) has run: from the computer's uptime, a clock that no time step
/// moves (NTP, an RTC-less computer setting its clock at boot). `None`
/// when the uptime or the tick rate cannot be read, or `ticks` lies ahead.
pub fn ran_for(ticks: u64) -> Option<Duration> {
    let up = std::fs::read_to_string("/proc/uptime").ok()?;
    let up: f64 = up.split_whitespace().next()?.parse().ok()?;
    let hz = nix::unistd::sysconf(nix::unistd::SysconfVar::CLK_TCK)
        .ok()
        .flatten()
        .filter(|h| *h > 0)?;
    #[allow(clippy::cast_precision_loss)]
    let started = ticks as f64 / hz as f64;
    (up >= started).then(|| Duration::from_secs_f64(up - started))
}

/// Milliseconds since the Unix epoch (wall clock; a record's start, shown
/// only: the time limit counts with [`ran_for`]).
pub fn wall_ms() -> u64 {
    // A real child's start, compared across daemon runs (and in job ids):
    // the wall clock, outside any virtual world.
    #[allow(clippy::disallowed_methods)]
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// SIGTERM or SIGKILL to the process group `pid` leads (the tool is
/// started as one, [`spawn`]): its own children get it too. A child the
/// tool put in a group of its own (`ks-fw`'s cargo or probe-rs) is the
/// tool's to stop.
fn signal_group(pid: u32, sig: nix::sys::signal::Signal) {
    if let Ok(p) = i32::try_from(pid)
        && p > 1
    {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(p), sig);
    }
}

/// A running tool: the daemon's own child, or one an earlier run of the
/// daemon started.
pub enum Proc {
    /// Started by this daemon.
    Own(std::process::Child),
    /// Started by an earlier run (`pid`, its start time).
    Adopted {
        /// Process id.
        pid: u32,
        /// [`start_ticks`] at the start.
        ticks: u64,
    },
    /// Tests: a process that signals do not reach (as one stuck in the
    /// kernel on its device).
    #[cfg(feature = "test-hooks")]
    Deaf {
        /// Process id.
        pid: u32,
        /// [`start_ticks`] at the start.
        ticks: u64,
    },
}

impl Proc {
    /// `Some(status)` once ended (`None` inside: no status known).
    fn poll(&mut self) -> Option<Option<i32>> {
        match self {
            Proc::Own(c) => match c.try_wait() {
                Ok(Some(st)) => Some(st.code()),
                Ok(None) => None,
                Err(_) => Some(None),
            },
            Proc::Adopted { pid, ticks } => (!alive(*pid, *ticks)).then_some(None),
            #[cfg(feature = "test-hooks")]
            Proc::Deaf { pid, ticks } => (!alive(*pid, *ticks)).then_some(None),
        }
    }

    /// The process id.
    pub fn pid(&self) -> u32 {
        match self {
            Proc::Own(c) => c.id(),
            Proc::Adopted { pid, .. } => *pid,
            #[cfg(feature = "test-hooks")]
            Proc::Deaf { pid, .. } => *pid,
        }
    }

    /// Its start time ([`start_ticks`]), while it runs.
    pub fn ticks(&self) -> Option<u64> {
        match self {
            Proc::Own(c) => start_ticks(c.id()),
            Proc::Adopted { ticks, .. } => Some(*ticks),
            #[cfg(feature = "test-hooks")]
            Proc::Deaf { ticks, .. } => Some(*ticks),
        }
    }

    fn signal(&mut self, sig: nix::sys::signal::Signal) {
        let pid = match self {
            // Not reaped yet, so its pid (and group) is not reused.
            Proc::Own(c) => c.id(),
            Proc::Adopted { pid, ticks } => {
                if !alive(*pid, *ticks) {
                    return;
                }
                *pid
            }
            #[cfg(feature = "test-hooks")]
            Proc::Deaf { .. } => return,
        };
        signal_group(pid, sig);
    }
}

/// How a watch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watched {
    /// The tool ended with this status (`None`: by a signal, or not known).
    Exited(Option<i32>),
    /// The time limit passed; the tool was stopped (its status, if seen).
    TimedOut(Option<i32>),
    /// The time limit passed and the tool did not end after SIGTERM and
    /// SIGKILL (a process stuck in the kernel): the daemon stopped waiting.
    Unstoppable,
    /// The daemon is stopping: the daemon leaves the tool alone (under the
    /// shipped systemd unit the stop ends it too).
    Detached,
}

/// The log file read as it grows, into [`Jobs`].
pub struct LogTail {
    path: PathBuf,
    pos: u64,
    partial: Vec<u8>,
    capped: bool,
}

impl LogTail {
    /// Read `path` from its start.
    pub fn new(path: PathBuf) -> Self {
        LogTail {
            path,
            pos: 0,
            partial: Vec::new(),
            capped: false,
        }
    }

    /// Read what was added since the last call (at most 256 KiB at a time)
    /// into `jobs`' log.
    pub fn pump(&mut self, jobs: &std::sync::Mutex<Jobs>) {
        if self.capped {
            return;
        }
        let Ok(mut f) = std::fs::File::open(&self.path) else {
            return;
        };
        if f.seek(SeekFrom::Start(self.pos)).is_err() {
            return;
        }
        let room = LOG_READ_MAX.saturating_sub(self.pos).min(256 * 1024);
        let mut buf = Vec::new();
        if (&mut f).take(room).read_to_end(&mut buf).is_err() {
            return;
        }
        self.pos += buf.len() as u64;
        let mut lines = Vec::new();
        for b in buf {
            if b == b'\n' || b == b'\r' {
                if !self.partial.is_empty() {
                    lines.push(std::mem::take(&mut self.partial));
                }
            } else if self.partial.len() < FLASH_LOG_LINE * 4 {
                self.partial.push(b);
            }
        }
        if self.pos >= LOG_READ_MAX {
            self.capped = true;
            lines.push(
                format!(
                    "(the log is longer than {} MiB; the rest is in {})",
                    LOG_READ_MAX >> 20,
                    self.path.display()
                )
                .into_bytes(),
            );
        }
        if !lines.is_empty() {
            let mut j = jobs.lock().unwrap_or_else(|e| e.into_inner());
            for l in lines {
                j.push_line(&String::from_utf8_lossy(&l));
            }
        }
    }

    /// The last line, which had no line end, goes in too.
    pub fn finish(&mut self, jobs: &std::sync::Mutex<Jobs>) {
        self.pump(jobs);
        if !self.partial.is_empty() {
            let l = std::mem::take(&mut self.partial);
            jobs.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_line(&String::from_utf8_lossy(&l));
        }
    }
}

/// Watch `proc` until it ends, reading its log into `jobs`: past
/// `limit` (real time) SIGTERM to its group, past `grace` more SIGKILL,
/// and past `grace` again [`Watched::Unstoppable`] (the process is left to
/// the system). `stop`: the daemon is stopping ([`Watched::Detached`]).
/// Polls on `clock`.
pub fn watch(
    proc: &mut Proc,
    tail: &mut LogTail,
    jobs: &std::sync::Mutex<Jobs>,
    clock: &Clock,
    limit: Duration,
    grace: Duration,
    stop: &dyn Fn() -> bool,
) -> Watched {
    let real = Clock::real();
    let t0 = real.now();
    let mut termed: Option<Instant> = None;
    let mut killed: Option<Instant> = None;
    loop {
        tail.pump(jobs);
        if let Some(code) = proc.poll() {
            tail.finish(jobs);
            return if termed.is_some() {
                Watched::TimedOut(code)
            } else {
                Watched::Exited(code)
            };
        }
        if stop() {
            tail.pump(jobs);
            return Watched::Detached;
        }
        match termed {
            None if real.elapsed(t0) >= limit => {
                jobs.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_line(&format!(
                        "(the daemon: ks-fw did not end within {} s; sent SIGTERM)",
                        limit.as_secs()
                    ));
                proc.signal(nix::sys::signal::Signal::SIGTERM);
                termed = Some(real.now());
            }
            Some(t) if killed.is_none() && real.elapsed(t) >= grace => {
                jobs.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_line("(the daemon: ks-fw did not end after SIGTERM; sent SIGKILL)");
                proc.signal(nix::sys::signal::Signal::SIGKILL);
                killed = Some(real.now());
            }
            _ => {}
        }
        if let Some(k) = killed
            && real.elapsed(k) >= grace
        {
            tail.pump(jobs);
            jobs.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_line(&format!(
                    "(the daemon: ks-fw, pid {}, did not end after SIGKILL either; no longer waited for)",
                    proc.pid()
                ));
            return Watched::Unstoppable;
        }
        clock.sleep(POLL);
    }
}

/// `ks-fw`'s closing line among the last lines of its log: what a refusal
/// left alone (`None`: no such line). The daemon's own lines (`(the
/// daemon: ...)`, such as an emergency stop's note) are not the tool's.
pub fn closing(lines: &[String]) -> Option<FlashBoard> {
    let l = lines
        .iter()
        .rev()
        .filter(|l| !l.starts_with("(the daemon"))
        .take(6)
        .map(|l| l.trim())
        .find(|l| !l.is_empty() && *l != "Failed.")?;
    match l {
        NOTHING_TOUCHED => Some(FlashBoard::Untouched),
        NOTHING_WRITTEN => Some(FlashBoard::NotWritten),
        _ => None,
    }
}

/// What a tool's end means: the job's state, what it left the board in,
/// and the message (`last`: the log's last lines, for `ks-fw`'s closing
/// line). `05-flashing.md`, "Flashing from the Setup page", has the table.
pub fn outcome(w: Watched, adopted: bool, last: &[String]) -> (FlashState, FlashBoard, String) {
    const PARTIAL: &str = "Until it says otherwise, treat the board as holding a partial image.";
    let said = closing(last);
    match w {
        Watched::Exited(Some(0)) => (
            FlashState::Ok,
            FlashBoard::Flashed,
            "ks-fw wrote the image, verified it and saw the board come back with it.".into(),
        ),
        Watched::Exited(Some(2)) => match said {
            Some(FlashBoard::Untouched) => (
                FlashState::Refused,
                FlashBoard::Untouched,
                "ks-fw refused before it sent anything to the board (\"Nothing was touched.\"): \
                 the board runs what it ran before. The log says why."
                    .into(),
            ),
            Some(_) => (
                FlashState::Refused,
                FlashBoard::NotWritten,
                "ks-fw refused after it had asked the board to enter its bootloader (\"Nothing \
                 was written.\"): the old image is intact, but the board may be waiting in its \
                 bootloader. The log says why."
                    .into(),
            ),
            None => (
                FlashState::Refused,
                FlashBoard::Unknown,
                format!(
                    "ks-fw refused (exit status 2) without saying what it left alone. The log \
                     says how far it got. {PARTIAL}"
                ),
            ),
        },
        Watched::Exited(Some(3)) => (
            FlashState::Bootloader,
            FlashBoard::Partial,
            "ks-fw left the board waiting in its bootloader (exit status 3), possibly with a \
             partial image or none: flash it again by hand with the command the log gives."
                .into(),
        ),
        Watched::Exited(Some(1)) => (
            FlashState::Failed,
            FlashBoard::Unknown,
            format!(
                "ks-fw failed (exit status 1), which does not say how far it got: a build error \
                 touches nothing, a failure after the reset leaves the old image, a failed \
                 come-back check follows a complete write. The log says which. {PARTIAL}"
            ),
        ),
        Watched::Exited(Some(n)) => (
            FlashState::Failed,
            FlashBoard::Unknown,
            format!(
                "ks-fw ended with exit status {n}, which is none of its own. The log says how far \
                 it got. {PARTIAL}"
            ),
        ),
        Watched::Exited(None) if adopted => (
            FlashState::Unknown,
            said.unwrap_or(FlashBoard::Unknown),
            format!(
                "The daemon restarted while ks-fw ran, so its exit status is not known here. The \
                 log shows how it ended; the firmware status shows what the device runs now.{}",
                if said.is_some() {
                    ""
                } else {
                    " Until they say otherwise, treat the board as holding a partial image."
                }
            ),
        ),
        Watched::Exited(None) => (
            FlashState::Failed,
            FlashBoard::Unknown,
            format!("ks-fw was ended by a signal. The log says how far it got. {PARTIAL}"),
        ),
        Watched::TimedOut(_) => (
            FlashState::Timeout,
            FlashBoard::Unknown,
            format!(
                "ks-fw did not end within its time limit and was stopped. The log says how far \
                 it got. {PARTIAL}"
            ),
        ),
        Watched::Unstoppable => (
            FlashState::Timeout,
            FlashBoard::Unknown,
            format!(
                "ks-fw did not end within its time limit, nor after SIGTERM and SIGKILL (a \
                 process stuck on its device): the daemon no longer waits for it, and the \
                 printer session stays down while it lives. If it does not end, restart the \
                 printer's computer. {PARTIAL}"
            ),
        ),
        Watched::Detached => (
            FlashState::Running,
            FlashBoard::Unknown,
            "The daemon stopped while ks-fw ran. Under the shipped systemd unit the stop ends \
             ks-fw too, between two blocks: the board is left in its bootloader, possibly with a \
             partial image. A ks-fw that survives (a daemon started by hand) is followed by the \
             next daemon start."
                .into(),
        ),
    }
}

/// The method a dry run's plan says `ks-fw` will use (its `method` line):
/// one of [`DRIVEN`], `Some("")` for any other, `None` when the plan names
/// none.
pub fn plan_method(plan: &str) -> Option<&'static str> {
    let v = plan
        .lines()
        .find_map(|l| l.strip_prefix("  method "))?
        .trim_start();
    Some(if v.starts_with("katapult over CAN") {
        "katapult-can"
    } else if v.starts_with("katapult over UART") {
        "katapult-uart"
    } else if v.starts_with("katapult (") && v.contains("USB") {
        "katapult-usb"
    } else if v.starts_with("rp2040-rom (") {
        "rp2040-rom"
    } else {
        ""
    })
}

/// The record of a running flash (`job.json`), for the next daemon start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The job's id.
    pub id: String,
    /// The device.
    pub device: String,
    /// The method.
    pub method: String,
    /// The tool's process id (`None`: written before the start, and the
    /// daemon stopped before it could add it).
    #[serde(default)]
    pub pid: Option<u32>,
    /// Its [`start_ticks`].
    #[serde(default)]
    pub ticks: Option<u64>,
    /// [`boot_id`] when it was written.
    #[serde(default)]
    pub boot: Option<String>,
    /// When the flash started ([`wall_ms`]), for people reading the
    /// file. The time limit and the job's elapsed time count across a
    /// daemon restart from the tool's own start ([`ran_for`] of
    /// `ticks`), never from this: the wall clock can be stepped.
    #[serde(default)]
    pub started_ms: u64,
    /// The daemon stopped while the tool ran.
    #[serde(default)]
    pub daemon_stopped: bool,
    /// The tool did not end after SIGTERM and SIGKILL: the record stays
    /// while it lives, and every daemon start holds the bring-up for it.
    #[serde(default)]
    pub stuck: bool,
}

impl Record {
    /// The tool it names still runs (same boot, pid and start time).
    pub fn alive(&self) -> bool {
        match (self.pid, self.ticks) {
            (Some(p), Some(t)) => (self.boot.is_none() || self.boot == boot_id()) && alive(p, t),
            _ => false,
        }
    }
}

/// The record's file in `dir`.
pub fn record_path(dir: &Path) -> PathBuf {
    dir.join("job.json")
}

/// The log's file in `dir`.
pub fn log_path(dir: &Path) -> PathBuf {
    dir.join("job.log")
}

/// Write the record (replaced atomically).
pub fn write_record(dir: &Path, r: &Record) -> std::io::Result<()> {
    let tmp = dir.join("job.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(r).unwrap_or_default())?;
    std::fs::rename(&tmp, record_path(dir))
}

/// What the next daemon start finds of a flash an earlier run started.
#[derive(Debug)]
pub enum Found {
    /// No record.
    None,
    /// The tool still runs.
    Running(Record),
    /// The tool is gone: it ended while no daemon watched it, or it never
    /// started, or the computer restarted since (the text says which).
    Ended(Record, String),
    /// The record names no process (no pid or no start time) and no
    /// process could be looked for: the tool may still run (the text says
    /// why). The bring-up waits until the record is removed.
    Unknown(Record, String),
    /// A record that does not read (the text says why): a flash may have
    /// been interrupted.
    Unreadable(String),
}

/// Read the record in `dir`. Every record found is reported by the
/// caller, also one that names no process. A record without a pid or a
/// start time (the daemon stopped between the tool's start and the
/// record's second write) is matched by its job id in the environment of
/// the running processes ([`find_marked`]); it is "ended" only when none
/// carries it.
pub fn adopt(dir: &Path) -> Found {
    let p = record_path(dir);
    let text = match std::fs::read(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Found::None,
        Err(e) => return Found::Unreadable(format!("{}: {e}", p.display())),
    };
    let mut r = match serde_json::from_slice::<Record>(&text) {
        Ok(r) => r,
        Err(e) => return Found::Unreadable(format!("{}: {e}", p.display())),
    };
    if r.boot.is_some() && r.boot != boot_id() {
        return Found::Ended(
            r,
            "the computer restarted since: ks-fw was stopped by the restart, at a point not known"
                .into(),
        );
    }
    if r.alive() {
        return Found::Running(r);
    }
    if r.pid.is_some() && r.ticks.is_some() {
        let why = if r.daemon_stopped {
            "ks-fw ended after the daemon stopped (under the shipped systemd unit the stop ends it too)"
        } else {
            "ks-fw ended while no daemon watched it (the daemon stopped or crashed meanwhile)"
        };
        return Found::Ended(r, why.into());
    }
    // No pid, or no start time: look for the job's own processes.
    let started = if r.pid.is_none() {
        "the daemon stopped as it was starting ks-fw"
    } else {
        "the daemon could not record when ks-fw started"
    };
    match find_marked(&r.id) {
        Ok(Some((pid, ticks))) => {
            r.pid = Some(pid);
            r.ticks = Some(ticks);
            Found::Running(r)
        }
        Ok(None) => Found::Ended(
            r,
            format!(
                "{started}; no process of this flash runs now (ks-fw never started, or has ended)"
            ),
        ),
        Err(e) => {
            let why = format!(
                "{started}, and the running processes cannot be listed (/proc: {e}): ks-fw may still run"
            );
            Found::Unknown(r, why)
        }
    }
}

/// The plan's hash: of the device, the method and the tool's output.
pub fn plan_hash(device: &str, method: &str, plan: &str) -> String {
    let mut b = Vec::with_capacity(plan.len() + 64);
    b.extend_from_slice(device.as_bytes());
    b.push(0);
    b.extend_from_slice(method.as_bytes());
    b.push(0);
    b.extend_from_slice(plan.as_bytes());
    crate::setup::hash(&b)[..32].to_string()
}

static PLAN_SEQ: AtomicU64 = AtomicU64::new(0);

/// `setup.flash.plan`: the tool's dry run for `device` (polls on
/// `clock`, at most [`PLAN_TIME_LIMIT`] of real time). `stop`: the daemon
/// is stopping; the dry run is killed at once (`cancelled`). A dry run
/// that succeeds must name a method the daemon drives, the one it chose
/// itself, and under `--sim` carry [`STANDIN_MARK`]; else `refused`.
pub fn plan(
    setup: &Setup,
    device: &str,
    clock: &Clock,
    stop: &dyn Fn() -> bool,
) -> Result<FlashPlan, ApiError> {
    let (_, d, method) = resolve(setup, device)?;
    let host = setup.fw_host().cloned().unwrap_or_default();
    let Some(tool) = host.tool.clone() else {
        return Err(err(ErrorCode::Unavailable, "the daemon has no ks-fw"));
    };
    let dir = flash_dir(setup)?;
    let log = dir.join(format!(
        "plan-{}-{}.log",
        std::process::id(),
        PLAN_SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let child = spawn(&tool, &args(setup, &d, true), host.data.as_deref(), &log)
        .map_err(|e| err(ErrorCode::Io, format!("{}: {e}", tool.display())))?;
    let jobs = std::sync::Mutex::new(Jobs::default());
    let mut proc = Proc::Own(child);
    let mut tail = LogTail::new(log.clone());
    let w = watch(
        &mut proc,
        &mut tail,
        &jobs,
        clock,
        PLAN_TIME_LIMIT,
        Duration::from_secs(2),
        stop,
    );
    if w == Watched::Detached {
        // A dry run touches nothing: killed at once.
        proc.signal(nix::sys::signal::Signal::SIGKILL);
    }
    let mut text = Vec::new();
    if let Ok(f) = std::fs::File::open(&log) {
        let _ = f.take(PLAN_MAX as u64).read_to_end(&mut text);
    }
    let _ = std::fs::remove_file(&log);
    if let Proc::Own(c) = &mut proc {
        let _ = c.wait();
    }
    let plan = String::from_utf8_lossy(&text).into_owned();
    if w == Watched::Detached {
        return Err(err(
            ErrorCode::Cancelled,
            "the daemon is shutting down: the dry run was stopped",
        ));
    }
    let exit = match w {
        Watched::Exited(c) => c,
        _ => None,
    };
    if host.sim && !plan.lines().any(|l| l.trim() == STANDIN_MARK) {
        return Err(err(
            ErrorCode::Refused,
            format!(
                "the daemon simulates the printer (--sim): --sim-flash runs only a stand-in for \
                 ks-fw, whose dry run says `{STANDIN_MARK}`, and {} does not: a real ks-fw would \
                 reach a real board on this computer",
                tool.display()
            ),
        ));
    }
    if exit == Some(0) {
        match plan_method(&plan) {
            Some(m) if m == method && DRIVEN.contains(&m) => {}
            said => {
                return Err(err(
                    ErrorCode::Refused,
                    format!(
                        "{}: ks-fw's dry run plans {}, not {method}, the method the daemon drives \
                         for it: {}",
                        d.name,
                        match said {
                            None => "no method".to_string(),
                            Some("") => "another method".to_string(),
                            Some(m) => format!("`{m}`"),
                        },
                        by_hand("")
                    ),
                ));
            }
        }
    }
    Ok(FlashPlan {
        plan_hash: plan_hash(&d.name, &method, &plan),
        device: d.name,
        method,
        ok: exit == Some(0),
        exit,
        plan,
    })
}

/// The one flash job of a daemon (the running one or the last) and its
/// log.
#[derive(Debug, Default)]
pub struct Jobs {
    /// The job.
    pub job: Option<FlashJob>,
    /// When it was accepted, and when it ended (the daemon's clock).
    pub started: Option<Instant>,
    /// When it ended.
    pub ended: Option<Instant>,
    /// A cancel was asked and taken (only in a cancellable phase).
    pub cancel: bool,
    lines: VecDeque<String>,
    /// The number of the line after the last one.
    next: u64,
    /// Jobs started so far (the N of `flash-<run>-N`).
    pub seq: u64,
    /// This daemon run's part of a job id ([`Jobs::new`]).
    run: String,
    /// A tool that could not be stopped ([`Watched::Unstoppable`]): its pid
    /// and start time. The session stays down while it lives.
    pub stuck: Option<(u32, u64)>,
    /// A record that names no process, found when the processes could
    /// not be listed ([`Found::Unknown`]): the session stays down until
    /// this file is gone.
    pub held_by: Option<PathBuf>,
}

impl Jobs {
    /// The jobs of one daemon run: `run` (such as the start time) makes
    /// their ids differ from every other run's.
    pub fn new(run: &str) -> Self {
        Jobs {
            run: run.into(),
            ..Jobs::default()
        }
    }

    /// A new job (the log of the last one goes).
    pub fn begin(&mut self, device: &str, method: &str, now: Instant) -> FlashJob {
        self.seq += 1;
        self.lines.clear();
        self.next = 0;
        self.cancel = false;
        self.started = Some(now);
        self.ended = None;
        let j = FlashJob {
            id: if self.run.is_empty() {
                format!("flash-{}", self.seq)
            } else {
                format!("flash-{}-{}", self.run, self.seq)
            },
            device: device.into(),
            method: method.into(),
            state: FlashState::Running,
            phase: FlashPhase::Queued,
            cancellable: true,
            elapsed_s: 0.0,
            exit: None,
            message: None,
            adopted: false,
            matches: None,
            running: None,
            board: None,
        };
        self.job = Some(j.clone());
        j
    }

    /// A log line (cut at [`FLASH_LOG_LINE`] bytes; the oldest goes past
    /// [`FLASH_LOG_LINES`]).
    pub fn push_line(&mut self, l: &str) {
        let mut l = l.trim_end().to_string();
        if l.len() > FLASH_LOG_LINE {
            let mut cut = FLASH_LOG_LINE;
            while !l.is_char_boundary(cut) {
                cut -= 1;
            }
            l.truncate(cut);
            l.push_str(" ...");
        }
        self.lines.push_back(l);
        self.next += 1;
        while self.lines.len() > FLASH_LOG_LINES {
            self.lines.pop_front();
        }
    }

    /// Set the phase (and whether a cancel is taken).
    pub fn phase(&mut self, p: FlashPhase) {
        if let Some(j) = &mut self.job {
            j.phase = p;
            j.cancellable = p.cancellable() && !self.cancel;
        }
    }

    /// End the job.
    pub fn end(
        &mut self,
        state: FlashState,
        board: FlashBoard,
        message: String,
        exit: Option<i32>,
        now: Instant,
    ) {
        self.ended = Some(now);
        if let Some(j) = &mut self.job {
            j.board = Some(board);
            j.state = state;
            j.phase = FlashPhase::Done;
            j.cancellable = false;
            j.message = Some(message);
            j.exit = exit;
        }
    }

    /// The job as it stands at `now`.
    pub fn current(&self, now: Instant) -> Option<FlashJob> {
        let mut j = self.job.clone()?;
        if let Some(s) = self.started {
            j.elapsed_s = self
                .ended
                .unwrap_or(now)
                .saturating_duration_since(s)
                .as_secs_f64();
        }
        Some(j)
    }

    /// `setup.flash.job`. A `since` past `next` (a client that followed
    /// another job) gets no lines and no `dropped`.
    pub fn view(&self, since: u64, now: Instant) -> FlashJobResult {
        let first = self.next - self.lines.len() as u64;
        let from = since.max(first);
        let skip = usize::try_from(from.saturating_sub(first)).unwrap_or(usize::MAX);
        FlashJobResult {
            job: self.current(now),
            lines: self.lines.iter().skip(skip).cloned().collect(),
            next: self.next,
            dropped: if since >= self.next { 0 } else { from - since },
        }
    }

    /// The last `n` log lines kept.
    pub fn last_lines(&self, n: usize) -> Vec<String> {
        let skip = self.lines.len().saturating_sub(n);
        self.lines.iter().skip(skip).cloned().collect()
    }

    /// The job runs (its slot is taken).
    pub fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !j.state.ended())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_api::setup::ConfigKind;
    use kiseki_api::setup_firmware::FlashMethod;

    fn st(toolchain: bool) -> FirmwareStatus {
        FirmwareStatus {
            config: ConfigKind::Ok,
            config_path: "/p.kdl".into(),
            problem: None,
            board_dirs: vec![],
            include_dirs: vec![],
            fw_tool: Some("/bin/ks-fw".into()),
            fw_tool_from: Some("option".into()),
            package: true,
            deploy: None,
            release: Some("r".into()),
            saved_dir: None,
            data_dir: None,
            toolchain,
            toolchain_note: "no cargo on the daemon's PATH".into(),
            sim: false,
            session: true,
            devices: vec![],
            flash_job: None,
        }
    }

    fn dev(method: &str) -> FwDevice {
        FwDevice {
            name: "main".into(),
            board: "b".into(),
            board_file: "/b".into(),
            chip: "STM32G0B1RE".into(),
            bootloader: "katapult".into(),
            link: "usb".into(),
            transport: "usb".into(),
            can_interface: None,
            can_bitrate: None,
            simulated: false,
            methods: vec![FlashMethod {
                id: method.into(),
                auto: true,
            }],
            no_method: None,
            expected: "00".into(),
            options: vec![],
            unbuildable: None,
            running: None,
            image_id: None,
            matches: None,
            mismatch_allowed: false,
            why: None,
            saved_image: true,
            saved_path: None,
            imported: None,
            deployed_image: None,
            flash_refusal: None,
        }
    }

    fn host() -> FwHost {
        FwHost {
            tool: Some("/bin/ks-fw".into()),
            ..FwHost::default()
        }
    }

    #[test]
    fn the_driven_methods_are_the_ones_ks_fw_runs_without_a_person() {
        for m in DRIVEN {
            assert_eq!(refusal(&st(true), &dev(m), &host()), None, "{m}");
        }
        for m in ["probe-rs", "uf2-copy"] {
            let r = refusal(&st(true), &dev(m), &host()).unwrap();
            assert!(r.contains("by hand"), "{m}: {r}");
        }
        let r = refusal(&st(true), &dev("probe-rs"), &host()).unwrap();
        assert!(r.contains("heater"), "{r}");
        // No method of ks-fw's own: the reason it gave.
        let mut d = dev("probe-rs");
        d.methods[0].auto = false;
        d.no_method = Some("the board is built for its SD-card bootloader".into());
        assert!(refusal(&st(true), &d, &host()).unwrap().contains("SD-card"));
    }

    #[test]
    fn refusals_name_the_tool_the_simulator_and_the_image() {
        let d = dev("katapult-usb");
        assert!(
            refusal(&st(true), &d, &FwHost::default())
                .unwrap()
                .contains("no ks-fw")
        );
        let mut h = host();
        h.sim = true;
        assert!(refusal(&st(true), &d, &h).unwrap().contains("--sim-flash"));
        h.flash.sim_allowed = true;
        assert_eq!(refusal(&st(true), &d, &h), None);
        let mut sim = dev("katapult-usb");
        sim.simulated = true;
        sim.methods.clear();
        assert!(refusal(&st(true), &sim, &host()).is_some());
        let mut d = dev("katapult-usb");
        d.saved_image = false;
        assert!(
            refusal(&st(false), &d, &host())
                .unwrap()
                .contains("no saved image")
        );
        assert_eq!(refusal(&st(true), &d, &host()), None, "ks-fw builds it");
        d.unbuildable = Some("no such pin".into());
        assert!(
            refusal(&st(true), &d, &host())
                .unwrap()
                .contains("no such pin")
        );
    }

    /// In a deploy tree the image is the one found by name; no toolchain
    /// or saved image stands in for it.
    #[test]
    fn a_deploy_needs_the_devices_image() {
        let mut s = st(false);
        s.package = false;
        s.deploy = Some("/home/p/kiseki-dev/x".into());
        let mut d = dev("katapult-usb");
        let r = refusal(&s, &d, &host()).unwrap();
        assert!(
            r.contains("/home/p/kiseki-dev/x/fw/") && r.contains("-main.elf"),
            "{r}"
        );
        d.saved_image = false;
        d.deployed_image = Some("/home/p/kiseki-dev/x/fw/p-main.elf".into());
        assert_eq!(refusal(&s, &d, &host()), None);
    }

    fn ends(last: &str) -> Vec<String> {
        last.lines().map(String::from).collect()
    }

    /// The exit status, and `ks-fw`'s closing line where the status does
    /// not tell, decide the state and what the board was left in; when
    /// neither tells, the board is taken to hold a partial image.
    #[test]
    fn exit_statuses_and_closing_lines_follow_ks_fw() {
        use FlashBoard as B;
        use FlashState as S;
        let touched = ends("error: main is in use\nNothing was touched.\n\nFailed.");
        let written = ends("error: no answer\nNothing was written.\n\nFailed.");
        let none = ends("error: something\n\nFailed.");
        let o = |w, adopted, l: &[String]| {
            let (s, b, _) = outcome(w, adopted, l);
            (s, b)
        };
        assert_eq!(
            o(Watched::Exited(Some(0)), false, &none),
            (S::Ok, B::Flashed)
        );
        assert_eq!(
            o(Watched::Exited(Some(2)), false, &touched),
            (S::Refused, B::Untouched)
        );
        assert_eq!(
            o(Watched::Exited(Some(2)), false, &written),
            (S::Refused, B::NotWritten)
        );
        assert_eq!(
            o(Watched::Exited(Some(2)), false, &none),
            (S::Refused, B::Unknown)
        );
        assert_eq!(
            o(Watched::Exited(Some(3)), false, &none),
            (S::Bootloader, B::Partial)
        );
        // Exit 1: a build error, a failure after the reset or a failed
        // come-back check; the status does not say which.
        assert_eq!(
            o(Watched::Exited(Some(1)), false, &none),
            (S::Failed, B::Unknown)
        );
        assert_eq!(
            o(Watched::Exited(Some(143)), false, &touched),
            (S::Failed, B::Unknown)
        );
        assert_eq!(
            o(Watched::Exited(None), false, &none),
            (S::Failed, B::Unknown)
        );
        assert_eq!(
            o(Watched::Exited(None), true, &none),
            (S::Unknown, B::Unknown)
        );
        assert_eq!(
            o(Watched::Exited(None), true, &touched),
            (S::Unknown, B::Untouched)
        );
        assert_eq!(
            o(Watched::TimedOut(Some(0)), false, &none),
            (S::Timeout, B::Unknown)
        );
        assert_eq!(
            o(Watched::Unstoppable, false, &none),
            (S::Timeout, B::Unknown)
        );
        // What is said: nothing claims an old image where it may be gone.
        for (w, l) in [
            (Watched::Exited(Some(1)), &none),
            (Watched::Exited(Some(3)), &none),
            (Watched::TimedOut(None), &none),
            (Watched::Unstoppable, &none),
        ] {
            let m = outcome(w, false, l).2;
            assert!(!m.contains("runs what it ran before"), "{m}");
            assert!(!m.contains("power-cycle"), "{m}");
        }
        assert!(
            outcome(Watched::Exited(Some(2)), false, &written)
                .2
                .contains("may be waiting in its bootloader")
        );
        assert!(
            outcome(Watched::Detached, false, &none)
                .2
                .contains("systemd unit the stop ends ks-fw too")
        );
    }

    /// The dry run's `method` line, as `ks-fw` prints it (the real dry
    /// runs of an SKR Mini E3 and an Eddy USB, and the CAN form).
    #[test]
    fn the_plans_method_is_read_from_its_method_line() {
        let usb = "flash plan for main:\n  method        katapult (bootloader katapult, USB link)\n  image ...";
        let rp =
            "flash plan for eddy:\n  method        rp2040-rom (bootloader none, RP2040 on USB)\n";
        let can = "flash plan for tool:\n  method        katapult over CAN (bootloader katapult, CAN link)\n";
        let uart = "flash plan for main:\n  method        katapult over UART (bootloader katapult, UART link)\n";
        let probe = "flash plan for main:\n  method        probe-rs (a debug probe)\n";
        assert_eq!(plan_method(usb), Some("katapult-usb"));
        assert_eq!(plan_method(rp), Some("rp2040-rom"));
        assert_eq!(plan_method(can), Some("katapult-can"));
        assert_eq!(plan_method(uart), Some("katapult-uart"));
        assert_eq!(plan_method(probe), Some(""));
        assert_eq!(plan_method("board: x\n"), None);
    }

    #[test]
    fn the_log_is_bounded_and_read_from_a_line_number() {
        let mut j = Jobs::default();
        let t = Clock::real().now();
        j.begin("main", "katapult-usb", t);
        for i in 0..(FLASH_LOG_LINES + 10) {
            j.push_line(&format!("line {i}"));
        }
        let v = j.view(0, t);
        assert_eq!(v.lines.len(), FLASH_LOG_LINES);
        assert_eq!(v.lines[0], "line 10");
        assert_eq!(v.dropped, 10);
        assert_eq!(v.next, (FLASH_LOG_LINES + 10) as u64);
        let v = j.view(v.next - 2, t);
        assert_eq!(v.lines, ["line 2008", "line 2009"]);
        assert_eq!(v.dropped, 0);
        let v = j.view(v.next + 5, t);
        assert!(v.lines.is_empty());
        assert_eq!(v.dropped, 0, "asked past the end: nothing was dropped");
        j.push_line(&"é".repeat(FLASH_LOG_LINE));
        let last = j.view(0, t).lines.pop().unwrap();
        assert!(last.len() <= FLASH_LOG_LINE + 4 && last.ends_with(" ..."));
        // A new job starts a new log.
        j.begin("main", "katapult-usb", t);
        assert!(j.view(0, t).lines.is_empty());
        assert_eq!(j.job.as_ref().unwrap().id, "flash-2");
        // Ids name the daemon run: another run never repeats one.
        let mut a = Jobs::new("r1");
        let mut b = Jobs::new("r2");
        assert_ne!(a.begin("main", "", t).id, b.begin("main", "", t).id);
    }

    #[test]
    fn device_names_are_plain() {
        assert!(plain_name("main") && plain_name("eddy_1.a-b"));
        for n in ["", "-x", "--yes", "a b", "a;b", ".x", "a/b"] {
            assert!(!plain_name(n), "{n}");
        }
    }

    /// A tool past its limit gets SIGTERM. The limit is real time (the
    /// child is real), so this test waits 0.3 s.
    #[test]
    fn a_tool_past_its_limit_is_stopped() {
        let d = std::env::temp_dir().join(format!("kiseki-flash-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("job.log");
        let child = spawn(
            Path::new("/bin/sh"),
            &["-c".into(), "echo started; exec sleep 30".into()],
            None,
            &log,
        )
        .unwrap();
        let jobs = std::sync::Mutex::new(Jobs::default());
        let mut proc = Proc::Own(child);
        let mut tail = LogTail::new(log);
        let w = watch(
            &mut proc,
            &mut tail,
            &jobs,
            &Clock::real(),
            Duration::from_millis(300),
            Duration::from_secs(5),
            &|| false,
        );
        assert_eq!(w, Watched::TimedOut(None), "ended by SIGTERM");
        let v = jobs.lock().unwrap().view(0, Clock::real().now());
        assert_eq!(v.lines[0], "started");
        assert!(v.lines[1].contains("SIGTERM"), "{:?}", v.lines);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The signals go to the tool's process group: a child of the tool
    /// (here a `sleep` of a shell that ignores SIGTERM) dies with it.
    #[test]
    fn the_time_limit_stops_the_tools_children_too() {
        let d = std::env::temp_dir().join(format!("kiseki-flash-grp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("job.log");
        let pidf = d.join("child.pid");
        let child = spawn(
            Path::new("/bin/sh"),
            &[
                "-c".into(),
                format!(
                    "trap '' TERM; sleep 60 & echo $! > {}; wait",
                    pidf.display()
                )
                .into(),
            ],
            None,
            &log,
        )
        .unwrap();
        let jobs = std::sync::Mutex::new(Jobs::default());
        let mut proc = Proc::Own(child);
        let mut tail = LogTail::new(log);
        // The child's pid is written before the limit passes.
        let real = Clock::real();
        let t0 = real.now();
        while !pidf.exists() && real.elapsed(t0) < Duration::from_secs(5) {
            real.sleep(Duration::from_millis(10));
        }
        let w = watch(
            &mut proc,
            &mut tail,
            &jobs,
            &real,
            Duration::from_millis(200),
            Duration::from_millis(300),
            &|| false,
        );
        assert_eq!(w, Watched::TimedOut(None), "ended by SIGKILL");
        let pid: u32 = std::fs::read_to_string(&pidf)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // The grandchild was killed with the group (a zombie until its
        // parent, init, reaps it: no start time read).
        let t0 = real.now();
        while start_ticks(pid).is_some() && real.elapsed(t0) < Duration::from_secs(5) {
            real.sleep(Duration::from_millis(10));
        }
        let alive = start_ticks(pid).is_some();
        if alive {
            signal_group(pid, nix::sys::signal::Signal::SIGKILL);
        }
        let _ = std::fs::remove_dir_all(&d);
        assert!(!alive, "the tool's child outlived the SIGKILL");
    }

    #[test]
    fn a_record_names_a_live_process_only() {
        let d = std::env::temp_dir().join(format!("kiseki-flash-rec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(matches!(adopt(&d), Found::None));
        let me = std::process::id();
        let r = Record {
            id: "flash-1".into(),
            device: "main".into(),
            method: "katapult-usb".into(),
            pid: Some(me),
            ticks: start_ticks(me),
            boot: boot_id(),
            started_ms: wall_ms(),
            daemon_stopped: false,
            stuck: false,
        };
        write_record(&d, &r).unwrap();
        assert!(matches!(adopt(&d), Found::Running(x) if x == r));
        // Every other record is reported, never dropped silently.
        let ended = |r: Record| {
            write_record(&d, &r).unwrap();
            match adopt(&d) {
                Found::Ended(_, why) => why,
                f => panic!("{f:?}"),
            }
        };
        let why = ended(Record {
            ticks: r.ticks.map(|t| t + 1),
            ..r.clone()
        });
        assert!(why.contains("no daemon watched"), "pid reused: {why}");
        let why = ended(Record {
            boot: Some("another-boot".into()),
            ..r.clone()
        });
        assert!(why.contains("computer restarted"), "{why}");
        // No pid, or no start time, and no process carries the job's id:
        // shown ended, and said how.
        let why = ended(Record {
            pid: None,
            ticks: None,
            ..r.clone()
        });
        assert!(why.contains("as it was starting"), "{why}");
        assert!(why.contains("no process of this flash runs"), "{why}");
        let why = ended(Record {
            ticks: None,
            ..r.clone()
        });
        assert!(why.contains("could not record"), "{why}");
        let why = ended(Record {
            ticks: Some(0),
            daemon_stopped: true,
            ..r.clone()
        });
        assert!(why.contains("systemd"), "{why}");
        std::fs::write(record_path(&d), "junk").unwrap();
        assert!(matches!(adopt(&d), Found::Unreadable(_)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A record that names no process (the daemon stopped between the
    /// tool's start and the record's second write, or the start time did
    /// not read) finds the tool by the job id in its environment: it runs,
    /// so it is followed, never called ended.
    #[test]
    fn a_record_without_pid_or_ticks_finds_its_tool_by_job_id() {
        let d = std::env::temp_dir().join(format!("kiseki-flash-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let id = format!("flash-mark-{}", std::process::id());
        let mut child = spawn_job(
            Path::new("/bin/sh"),
            &["-c".into(), "exec sleep 30".into()],
            None,
            &log_path(&d),
            Some(&id),
        )
        .unwrap();
        let pid = child.id();
        let r = Record {
            id: id.clone(),
            device: "main".into(),
            method: "katapult-usb".into(),
            pid: None,
            ticks: None,
            boot: boot_id(),
            started_ms: 0,
            daemon_stopped: false,
            stuck: false,
        };
        for rec in [
            r.clone(),
            Record {
                pid: Some(pid),
                ..r.clone()
            },
        ] {
            write_record(&d, &rec).unwrap();
            match adopt(&d) {
                Found::Running(x) => {
                    assert_eq!((x.pid, x.ticks), (Some(pid), start_ticks(pid)), "{x:?}");
                }
                f => panic!("{f:?}"),
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        write_record(&d, &r).unwrap();
        assert!(matches!(adopt(&d), Found::Ended(..)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// How long a process has run comes from the uptime clock, which no
    /// wall-clock step moves; a start ahead of the uptime reads as unknown.
    #[test]
    fn a_process_runtime_comes_from_the_uptime() {
        let me = std::process::id();
        let ran = ran_for(start_ticks(me).unwrap()).unwrap();
        assert!(ran < Duration::from_secs(3600), "{ran:?}");
        assert_eq!(ran_for(u64::MAX / 2), None);
    }

    /// A line the daemon adds after the tool's closing line (an
    /// emergency stop's note as a refusing tool ends) does not hide it.
    #[test]
    fn a_daemon_line_after_the_closing_line_does_not_hide_it() {
        let tail: Vec<String> = [
            "error: main is in use by another Kiseki process (pid 1, ks-printer)",
            NOTHING_TOUCHED,
            "",
            "Failed.",
            "(the daemon: emergency stop by client 3: flash-x-1 of `main`: ks-fw runs on)",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (st, b, _) = outcome(Watched::Exited(Some(2)), false, &tail);
        assert_eq!((st, b), (FlashState::Refused, FlashBoard::Untouched));
    }

    #[test]
    fn plan_hashes_tell_plans_apart() {
        let a = plan_hash("main", "katapult-usb", "plan");
        assert_eq!(a.len(), 32);
        assert_eq!(a, plan_hash("main", "katapult-usb", "plan"));
        assert_ne!(a, plan_hash("main", "katapult-usb", "plan2"));
        assert_ne!(a, plan_hash("eddy", "katapult-usb", "plan"));
    }
}
