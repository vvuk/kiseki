// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the flash step needs from the machine it runs on, behind a trait
//! ([`Env`]) so the whole sequence runs against fakes in tests; and the
//! system's implementation ([`SystemEnv`]).

use kiseki_host::Client;
use kiseki_link::serial::SerialLink;
use kiseki_proto::identity::Identity;
use kiseki_proto::{Describe, GetPosition, MAX_WIRE_HEATERS, Position, SCHEMA_HASH};
use kiseki_time::Clock;
use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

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
    /// Heaters armed or with a duty above 0: (heater, duty 0..=65535).
    pub heaters_on: Vec<(u8, u16)>,
    /// `kiseki/describe`'s hash of the chip's unique id (`None`: the chip
    /// has none).
    pub uid_hash: Option<u64>,
}

/// Every request the flash step sends to a board before the flash
/// (`Session::identify` and `read_state`). Each is a read: none restarts
/// the board's host-loss timer, so retrying a refused flash can never keep
/// a dead host's drivers or heaters on (ksk-nku4 review finding 2; the
/// table is `kiseki_proto::ENDPOINTS`, checked below at compile time and
/// against the wire in `tests/dead_host.rs`).
pub const PRE_FLASH_REQUESTS: &[kiseki_proto::WireKey] = &[
    <kiseki_proto::Identify as kiseki_proto::EndpointId>::REQ_ID,
    <Describe as kiseki_proto::EndpointId>::REQ_ID,
    <Position as kiseki_proto::EndpointId>::REQ_ID,
    <kiseki_proto::ThermalInfoEp as kiseki_proto::EndpointId>::REQ_ID,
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
    /// Every motor's enable/stream state and the heaters' state. Only
    /// called when Identify gave this host's schema.
    fn read_state(&mut self) -> Result<BoardState, String>;
}

/// The machine the flash step runs on.
pub trait Env {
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
    /// Ask a yes/no question; true only for `y` or `yes`.
    fn ask(&mut self, prompt: &str) -> bool;
    /// Tell the user something.
    fn say(&mut self, line: &str);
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
}

impl SystemEnv {
    /// The system environment with this clock.
    pub fn new(clock: Clock) -> Self {
        SystemEnv {
            clock,
            path: None,
            interactive: None,
            tool_poll: Duration::from_millis(20),
        }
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

    fn wait(
        &self,
        child: &mut std::process::Child,
        cmd: &ExtCommand,
        timeout: Duration,
    ) -> Result<Option<i32>, String> {
        let end = self.clock.now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(st)) => return Ok(st.code()),
                Ok(None) => {}
                Err(e) => return Err(format!("{}: {e}", cmd.program)),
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
        let mut child = self
            .command(cmd)
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot run `{}`: {e}", cmd.program))?;
        self.wait(&mut child, cmd, timeout)
    }

    fn capture(
        &mut self,
        cmd: &ExtCommand,
        timeout: Duration,
    ) -> Result<(Option<i32>, String), String> {
        let mut child = self
            .command(cmd)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot run `{}`: {e}", cmd.program))?;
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

    fn ask(&mut self, prompt: &str) -> bool {
        if !self.interactive() {
            return false;
        }
        print!("{prompt} [y/N] ");
        let _ = std::io::stdout().flush();
        let mut l = String::new();
        if std::io::stdin().lock().read_line(&mut l).is_err() {
            return false;
        }
        matches!(l.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    }

    fn say(&mut self, line: &str) {
        println!("{line}");
    }
}

/// A session over a serial link.
struct SerialSession {
    client: Client<SerialLink>,
}

impl Session for SerialSession {
    fn identify(&mut self) -> Result<Identity, String> {
        self.client.identify_stable().map_err(|e| e.to_string())
    }

    fn read_state(&mut self) -> Result<BoardState, String> {
        read_state(&mut self.client)
    }
}

/// The state reads over any link (requests that exist in this schema:
/// Describe, Position per motor, ThermalInfo, and the next thermal report).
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
    let ti = c.thermal_info().map_err(|e| e.to_string())?;
    if ti.heaters == 0 || ti.configured == 0 {
        // A heater is armed only once configured.
        return Ok(st);
    }
    // Reports come at `report_ticks` while the last host's session has not
    // timed out (these reads do not count as host traffic, so they do not
    // make it so); wait for two periods, at most 2 s. No report: the state
    // is unknown (after a host-loss timeout the heaters are off, but this
    // cannot tell that from a lost report).
    let period = Duration::from_nanos(
        u64::from(ti.report_ticks) * 1_000_000_000 / u64::from(info.caps.tick_rate_hz.max(1)),
    );
    // Only a report sent after this point counts: drop any taken in by
    // earlier requests on this client.
    c.pump(Duration::ZERO).map_err(|e| e.to_string())?;
    let _ = c.take_thermal();
    let clock = c.clock().clone();
    let end = clock.now() + (period * 2 + Duration::from_millis(100)).min(Duration::from_secs(2));
    loop {
        let left = end.saturating_duration_since(clock.now());
        if left.is_zero() {
            return Err("no thermal report arrived: the heaters' state is unknown".into());
        }
        c.pump(left.min(Duration::from_millis(50)))
            .map_err(|e| e.to_string())?;
        if let Some(r) = c.take_thermal().pop() {
            for h in 0..usize::from(ti.heaters).min(MAX_WIRE_HEATERS) {
                let armed = r.armed & (1u8.checked_shl(h as u32).unwrap_or(0)) != 0;
                if armed || r.duty[h] > 0 {
                    st.heaters_on.push((h as u8, r.duty[h]));
                }
            }
            return Ok(st);
        }
    }
}
