// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-printer`: the host daemon (`docs/daemon-proposal.md`), slices 1
//! and 2: the config's real devices, or a simulated printer with `--sim`.
//!
//! ```text
//! kiseki-printer --config FILE [--sim [--seed N] [--pace N | --realtime]]
//!               [--board-dir DIR]... [--include-dir DIR]... [--no-rt]
//!               [--socket PATH] [--listen ADDR:PORT | --no-listen]
//!               [--allow-origin ORIGIN]... [--static DIR] [--data DIR]
//!               [--telemetry[=PATH|ADDR:PORT]]
//! ```
//!
//! * without `--sim`: the devices of the config over their links (serial
//!   path, USB id, CAN). A device that is absent or does not answer leaves
//!   the daemon in `no-device`, tried again every 2 s; a link lost later
//!   faults the machine and needs `session.reconnect`. The link threads
//!   ask for real-time priority as `kiseki-cli` does (config
//!   `realtime-priority #false` or `--no-rt` turns it off).
//! * `--sim`: a simulated printer in virtual time held to real time
//!   (`--pace N`: N times real time, default 1), or on the real clock with
//!   `--realtime`.
//! * `--socket PATH`: the Unix socket (default
//!   `$XDG_RUNTIME_DIR/kiseki.sock`, mode 0600; required when
//!   `XDG_RUNTIME_DIR` is not set).
//! * `--listen ADDR:PORT`: the WebSocket (`/api/ws`) and the web app
//!   (default `127.0.0.1:8780`). Any process of any local user can open
//!   the loopback port (`--no-listen`: the owner-only socket alone). An
//!   address that is not loopback is reachable from the network and has
//!   no authentication.
//! * `--allow-origin ORIGIN`: a further origin a browser page may connect
//!   from (the Vite dev server: `http://localhost:5173`; a host name the
//!   daemon is reached by).
//! * `--data DIR`: the data directory (default
//!   `$XDG_DATA_HOME/kiseki/<printer>/`); G-code files are in `DIR/gcode/`
//!   (uploads: `PUT /api/files/NAME` on the TCP port), the job journal is
//!   `DIR/job.json` (`job-sim.json` with `--sim`): a job the daemon was
//!   stopped in is reported `interrupted` at the next start, never
//!   resumed.
//! * `--telemetry`: the telemetry tap, as `kiseki-cli print --telemetry`.
//!
//! SIGINT or SIGTERM: a running job is cancelled, the machine is shut down
//! (every device halted, heaters off, motors released) and the socket
//! removed; a second signal exits at once (the devices' host-loss timeout
//! then releases the drivers).
//!
//! SIGUSR1: an emergency stop, exactly as the API's `estop` (latched until
//! a `machine.recover` requested afterwards); the daemon keeps running.
//! Works when no client can connect. Repeated signals are harmless.
//!
//! SIGHUP: a `config.reload`, queued exactly as the API's (refused in the
//! same states); its outcome is an event in the log.

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_machine::telemetry::{Listen, Tap, TapOptions};
use kiseki_printer::server::{self, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Simulated link delay and jitter (as `kiseki-cli --sim`: USB-like).
const SIM_LINK_DELAY: Duration = Duration::from_micros(100);
const SIM_LINK_JITTER: Duration = Duration::from_micros(50);

struct Opts {
    config: PathBuf,
    board_dirs: Vec<PathBuf>,
    include_dirs: Vec<PathBuf>,
    sim: bool,
    seed: u64,
    pace: f64,
    realtime: bool,
    no_rt: bool,
    socket: Option<PathBuf>,
    listen: Option<String>,
    allow_origins: Vec<String>,
    static_dir: Option<PathBuf>,
    data: Option<PathBuf>,
    telemetry: Option<Listen>,
}

const USAGE: &str = "usage: kiseki-printer --config FILE [--sim [--seed N] [--pace N | --realtime]] \
[--board-dir DIR]... [--include-dir DIR]... [--no-rt] [--socket PATH] [--listen ADDR:PORT | --no-listen] \
[--allow-origin ORIGIN]... [--static DIR] [--data DIR] [--telemetry[=PATH|ADDR:PORT]]";

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        config: PathBuf::new(),
        board_dirs: Vec::new(),
        include_dirs: Vec::new(),
        sim: false,
        seed: 1,
        pace: 1.0,
        realtime: false,
        no_rt: false,
        socket: kiseki_api::default_socket(),
        listen: Some(kiseki_api::DEFAULT_ADDR.into()),
        allow_origins: Vec::new(),
        static_dir: None,
        data: None,
        telemetry: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--config" => o.config = val("--config")?.into(),
            "--board-dir" => o.board_dirs.push(val("--board-dir")?.into()),
            "--include-dir" => o.include_dirs.push(val("--include-dir")?.into()),
            "--sim" => o.sim = true,
            "--realtime" => o.realtime = true,
            "--no-rt" => o.no_rt = true,
            "--seed" => {
                o.seed = val("--seed")?
                    .parse()
                    .map_err(|_| "--seed: an unsigned integer")?;
            }
            "--pace" => {
                o.pace = val("--pace")?
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite() && *v > 0.0)
                    .ok_or("--pace: a positive number (1 = real time)")?;
            }
            "--socket" => o.socket = Some(val("--socket")?.into()),
            "--listen" => o.listen = Some(val("--listen")?),
            "--no-listen" => o.listen = None,
            "--allow-origin" => o.allow_origins.push(val("--allow-origin")?),
            "--static" => o.static_dir = Some(val("--static")?.into()),
            "--data" => o.data = Some(val("--data")?.into()),
            "--telemetry" => o.telemetry = Some(Listen::default_unix()),
            "-h" | "--help" => return Err(USAGE.into()),
            a => match a.strip_prefix("--telemetry=") {
                Some(v) => o.telemetry = Some(Listen::parse(v)),
                None => return Err(format!("unknown argument `{a}`\n{USAGE}")),
            },
        }
    }
    if o.config.as_os_str().is_empty() {
        return Err(format!("--config FILE is required\n{USAGE}"));
    }
    if o.socket.is_none() {
        return Err(format!(
            "{} with --socket PATH",
            kiseki_api::NO_DEFAULT_SOCKET
        ));
    }
    if !o.sim && (o.realtime || o.pace != 1.0) {
        return Err("--pace and --realtime apply to --sim only".into());
    }
    Ok(o)
}

/// `$XDG_DATA_HOME/kiseki/<printer>` (else `~/.local/share/...`, else the
/// temporary directory).
fn default_data(printer: &str) -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|d| !d.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("kiseki").join(printer)
}

/// Load the printer config (with the simulator's eddy-probe calibration under
/// `--sim`): the config, or its diagnostics one per line.
fn load_config(
    path: &std::path::Path,
    board_dirs: &[PathBuf],
    include_dirs: &[PathBuf],
    sim: bool,
) -> Result<PrinterConfig, Vec<String>> {
    PrinterConfig::load(
        path,
        &LoadOptions {
            board_dirs: board_dirs.to_vec(),
            include_dirs: include_dirs.to_vec(),
        },
    )
    .map(|mut cfg| {
        if !sim {
            return cfg;
        }
        // The simulator's eddy probe is not the machine's: its calibration
        // comes from the simulator's model, and a calibration run
        // here never writes the real machine's file.
        if let Some(p) = cfg.eddy_probe.as_mut() {
            let name = p
                .calibration_file
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("printer.eddy-probe.kdl")
                .to_string();
            p.calibration_file = std::env::temp_dir().join(format!("kiseki-sim-{name}"));
        }
        kiseki_machine::sim::with_model_calibration(cfg)
    })
    .map_err(|e| e.to_string().lines().map(String::from).collect::<Vec<_>>())
}

fn run(o: Opts) -> Result<(), String> {
    let printer = o
        .config
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("printer")
        .to_string();
    let (boards, includes) = (o.board_dirs.clone(), o.include_dirs.clone());
    // A config that does not load leaves the daemon up in `config-error`
    // with the diagnostics in the state. The same loader serves
    // `config.reload` and SIGHUP.
    let load = {
        let (path, sim) = (o.config.clone(), o.sim);
        move || load_config(&path, &boards, &includes, sim)
    };
    let config = load();
    if let Err(e) = &config {
        eprintln!("config: {}", e.join("\n"));
    }
    if let Ok(c) = &config {
        for w in &c.warnings {
            eprintln!("{}", w.to_string().replace(": error: ", ": warning: "));
        }
    }
    let data = o.data.clone().unwrap_or_else(|| default_data(&printer));
    let gcode_dir = data.join("gcode");
    std::fs::create_dir_all(&gcode_dir).map_err(|e| format!("{}: {e}", gcode_dir.display()))?;

    // The creator of a virtual world is one of its participants: this
    // thread, which from here on waits only through the clock.
    let clock = if o.realtime || !o.sim {
        kiseki_time::Clock::real()
    } else {
        kiseki_time::World::new(o.seed)
    };
    let virtual_time = clock.is_virtual();
    let so = SimOptions {
        clock: virtual_time.then(|| clock.clone()),
        seed: o.seed,
        can_bus: true,
        delay: if virtual_time {
            vec![SIM_LINK_DELAY]
        } else {
            Vec::new()
        },
        jitter: if virtual_time {
            vec![SIM_LINK_JITTER]
        } else {
            Vec::new()
        },
        ..SimOptions::default()
    };
    let mut mopts = kiseki_machine::MachineOptions::default();
    let source = if o.sim {
        kiseki_printer::sim_source(so).0
    } else {
        // As kiseki-cli against devices: the link threads ask for
        // real-time priority unless the config or `--no-rt` says not to.
        let rt = config.as_ref().is_ok_and(|c| c.machine.realtime_priority);
        if rt && !o.no_rt {
            mopts.hub = kiseki_host::relay::HubConfig::realtime();
        }
        kiseki_printer::real_source(kiseki_machine::OpenOptions::default())
    };
    // Bound before bring-up: a taken address fails before anything runs.
    let telemetry = match &o.telemetry {
        Some(l) => {
            if l.is_exposed() {
                eprintln!(
                    "warning: telemetry on {l} is reachable from the network and has no authentication"
                );
            }
            let b = Tap::bind(TapOptions {
                listen: vec![l.clone()],
                source: format!("kiseki-printer {}", env!("CARGO_PKG_VERSION")),
                interval: kiseki_machine::telemetry::INTERVAL,
            })
            .map_err(|e| format!("--telemetry {l}: {e}"))?;
            eprintln!("telemetry: listening on {l}");
            Some(b)
        }
        None => None,
    };
    let mut dopts = DaemonOptions::new(printer.clone(), config, source, gcode_dir.clone());
    dopts.config_file = o.config.display().to_string();
    dopts.telemetry = telemetry;
    dopts.machine = mopts;
    dopts.reload = Some(Box::new(move || {
        let r = load();
        if let Err(e) = &r {
            eprintln!("config reload: {}", e.join("\n"));
        }
        r
    }));
    // The emergency-stop latch outlives the process.
    dopts.latch_file = Some(latch_file(&data, o.sim));
    // The last job outlives the process too (reported, never resumed).
    dopts.journal_file = Some(journal_file(&data, o.sim));
    // A failed thread anywhere in the process (the daemon's own through
    // their guards, any other through the panic hook): the main loop
    // below halts the machine and exits non-zero, so a supervisor restarts
    // the daemon (which comes up latched) and the links close (the
    // boards' host-loss timeout is the last backstop).
    let failed: Arc<kiseki_printer::FailedThread> = Arc::default();
    {
        let f = failed.clone();
        dopts.on_fatal = Some(Arc::new(move |t: &str| f.record(t)));
        let f = failed.clone();
        let default_hook = std::panic::take_hook();
        // Runs on the panicking thread before it unwinds (it may hold any
        // lock): it records the thread without taking a lock and starts
        // the exit timer, nothing else. A guarded thread's halt runs as it
        // unwinds; the main loop waits for it before exiting.
        std::panic::set_hook(Box::new(move |info| {
            default_hook(info);
            let t = std::thread::current();
            f.record(t.name().unwrap_or("unnamed"));
            start_exit_timer();
        }));
    }

    let stop = Arc::new(AtomicBool::new(false));
    // The signal handlers (signal-hook's) only write to a pipe; this
    // thread reads it. Registered before the daemon starts so a signal
    // never takes the default action (SIGUSR1's is to terminate).
    let mut signals = signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGUSR1,
        signal_hook::consts::SIGHUP,
    ])
    .map_err(|e| format!("signals: {e}"))?;
    let estop_slot: Arc<std::sync::OnceLock<kiseki_printer::DaemonHandle>> = Arc::default();
    let early_estop = Arc::new(AtomicBool::new(false));
    {
        let (stop, slot, early) = (stop.clone(), estop_slot.clone(), early_estop.clone());
        // A real-time thread outside any virtual world: it only hands the
        // stop to the daemon's intake, which never blocks.
        #[allow(clippy::disallowed_methods)] // a plain OS thread blocking on the signal pipe
        std::thread::Builder::new()
            .name("signals".into())
            .spawn(move || {
                for sig in signals.forever() {
                    if sig == signal_hook::consts::SIGHUP {
                        // Queued as an API `config.reload`; before the
                        // daemon exists the config is being loaded anyway.
                        eprintln!("signal: SIGHUP, config reload");
                        if let Some(h) = slot.get() {
                            h.reload_from_signal();
                        }
                    } else if sig == signal_hook::consts::SIGUSR1 {
                        eprintln!("signal: SIGUSR1, emergency stop");
                        // Before the daemon exists the stop waits in
                        // `early` and is applied right after the spawn.
                        early.store(true, Ordering::SeqCst);
                        if let Some(h) = slot.get()
                            && early.swap(false, Ordering::SeqCst)
                        {
                            h.estop_from_signal();
                        }
                    } else if stop.swap(true, Ordering::SeqCst) {
                        // The second signal: at once (the socket is
                        // removed by the next start, which replaces a
                        // stale one).
                        std::process::exit(130);
                    } else {
                        eprintln!("\nsignal: shutting down (again to exit at once)");
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }

    let pace_stop = Arc::new(AtomicBool::new(false));
    let pacer = if !o.sim {
        eprintln!("devices: real, from the config");
        None
    } else if virtual_time {
        eprintln!("sim: virtual time, paced at {}x real time", o.pace);
        clock
            .pace(o.pace, Duration::from_millis(10), pace_stop.clone())
            .transpose()
            .map_err(|e| e.to_string())?
    } else {
        eprintln!("sim: real time");
        None
    };
    let daemon = Daemon::spawn(&clock, dopts).map_err(|e| e.to_string())?;
    let _ = estop_slot.set(daemon.handle());
    if early_estop.swap(false, Ordering::SeqCst) {
        daemon.handle().estop_from_signal();
    }
    let static_dir = o
        .static_dir
        .clone()
        .or_else(kiseki_httpd::default_static_dir);
    let srv = server::start(
        &daemon.handle(),
        ServerOptions {
            unix: o.socket.clone(),
            tcp: o.listen.clone(),
            allow_origins: o.allow_origins.clone(),
            static_dir: static_dir.clone(),
        },
    )
    .map_err(|e| format!("listen: {e}"));
    let srv = match srv {
        Ok(s) => s,
        Err(e) => {
            daemon.shutdown();
            return Err(e);
        }
    };
    eprintln!(
        "printer `{printer}`; G-code files in {}",
        gcode_dir.display()
    );
    if let Some(p) = srv.unix_path() {
        eprintln!("api: unix socket {} (mode 0600)", p.display());
    }
    if let Some(a) = srv.tcp_addr() {
        if server::is_exposed(&a) {
            eprintln!(
                "warning: the API on {a} is reachable from the network and has no authentication"
            );
            eprintln!(
                "note: a browser page may connect when it was opened at the address it reaches this daemon on (http://<address>:{}); a host name or a forwarded port needs --allow-origin http://NAME:PORT",
                a.port()
            );
        }
        match &static_dir {
            Some(d) => eprintln!(
                "api: ws://{a}/api/ws; web app http://{a}/#/control (files from {})",
                d.display()
            ),
            None => eprintln!("api: ws://{a}/api/ws; web app not built (web/README.md)"),
        }
    }
    while !stop.load(Ordering::SeqCst) {
        clock.sleep(Duration::from_millis(100));
        if let Some(t) = failed.get() {
            fail_exit(&daemon.handle(), t);
        }
    }
    let handle = daemon.handle();
    daemon.shutdown();
    // A thread that failed during the shutdown: its guard halted the
    // machine; the exit code says so (the exit timer bounds a shutdown
    // that hangs on it).
    if let Some(t) = failed.get() {
        fail_exit(&handle, t);
    }
    srv.shutdown();
    pace_stop.store(true, Ordering::SeqCst);
    if let Some(p) = pacer {
        let _ = p.join();
    }
    Ok(())
}

/// Exit code after a failed thread.
const EXIT_THREAD_FAILED: i32 = 70;
/// How long the halt after a failed thread may take before the process
/// exits regardless (real time).
const FATAL_HALT_LIMIT: Duration = Duration::from_secs(3);

/// Exit with [`EXIT_THREAD_FAILED`] [`FATAL_HALT_LIMIT`] from now, whatever
/// the halt does (once per process; started by the panic hook).
fn start_exit_timer() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        #[allow(clippy::disallowed_methods)] // a plain OS timer outside every clock
        let _ = std::thread::Builder::new()
            .name("fatal-exit".into())
            .spawn(|| {
                std::thread::sleep(FATAL_HALT_LIMIT);
                std::process::exit(EXIT_THREAD_FAILED);
            });
    });
}

/// A thread failed: halt the machine and exit non-zero, within
/// [`FATAL_HALT_LIMIT`] whatever the halt does. When a guard's halt has
/// already begun, `fatal` returns only once it has finished.
fn fail_exit(h: &kiseki_printer::DaemonHandle, thread: &str) -> ! {
    eprintln!("kiseki-printer: thread `{thread}` failed; halting the machine and exiting");
    start_exit_timer();
    h.fatal("kiseki-printer process");
    std::process::exit(EXIT_THREAD_FAILED);
}

/// The latch file in the data directory: the simulator keeps its own, so
/// that a simulated estop or recover never touches the real printer's.
fn latch_file(data: &std::path::Path, sim: bool) -> PathBuf {
    data.join(if sim {
        "estop-latched-sim"
    } else {
        "estop-latched"
    })
}

/// The job journal in the data directory (the simulator's own, as the
/// latch).
fn journal_file(data: &std::path::Path, sim: bool) -> PathBuf {
    data.join(if sim { "job-sim.json" } else { "job.json" })
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args).and_then(run) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kiseki-printer: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_simulator_has_its_own_latch_file() {
        let d = std::path::Path::new("/data");
        assert_ne!(latch_file(d, true), latch_file(d, false));
        assert_eq!(latch_file(d, false), d.join("estop-latched"));
        assert_ne!(journal_file(d, true), journal_file(d, false));
        assert_eq!(journal_file(d, false), d.join("job.json"));
    }

    /// Under `--sim` an eddy calibration never writes next to the real
    /// config: the file is `$TMPDIR/kiseki-sim-<name>` (the CLI's rule);
    /// without `--sim` it is the config's own.
    #[test]
    fn the_simulator_writes_its_eddy_calibration_to_the_temp_dir() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = root.join("configs/printers/ender3-skr-mini.kdl");
        let file = |sim| {
            load_config(&cfg, &[], &[], sim)
                .ok()
                .and_then(|c| c.eddy_probe)
                .map(|p| p.calibration_file)
                .unwrap_or_default()
        };
        let (real, sim) = (file(false), file(true));
        assert!(real.starts_with(root.join("configs/printers")), "{real:?}");
        assert_eq!(
            sim.parent(),
            Some(std::env::temp_dir().as_path()),
            "{sim:?}"
        );
        assert!(
            sim.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("kiseki-sim-")),
            "{sim:?}"
        );
    }

    /// A `--board-dir` that is not a directory fails the load (start and
    /// reload share this function): the daemon stays in `config-error`.
    #[test]
    fn a_missing_board_dir_is_a_config_error_even_when_the_board_is_found() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = root.join("configs/printers/ender3-skr-mini.kdl");
        assert!(load_config(&cfg, &[], &[], true).is_ok());
        let e = load_config(&cfg, &[PathBuf::from("/nonexistent-board-dir")], &[], true)
            .err()
            .unwrap_or_default();
        assert!(
            e.join("\n").contains("--board-dir /nonexistent-board-dir"),
            "{e:?}"
        );
        let e = load_config(&cfg, &[], &[PathBuf::from("/nonexistent-inc")], true)
            .err()
            .unwrap_or_default();
        assert!(e.join("\n").contains("--include-dir"), "{e:?}");
    }
}
