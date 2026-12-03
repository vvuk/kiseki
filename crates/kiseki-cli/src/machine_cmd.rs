// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli --config FILE ...`: drive a whole printer from its config.
//!
//! ```text
//! kiseki-cli --config FILE [--board-dir DIR]... [--include-dir DIR]... config            load, check and summarise the config
//! kiseki-cli --config FILE [--board-dir DIR]... [--include-dir DIR]... [--no-rt] [--allow-firmware-mismatch] [--sim [--pty] [--realtime] [--seed N]
//!            [--sim-start X,Y,Z] [--sim-scale S] [--sim-bed-tilt C,BX,BY]
//!            [--sim-bed-surface BOWL,TWIST,BUMPS]]
//!            machine [COMMANDS]                            bring up, then run COMMANDS
//!            [--unknown harmless|error|warn|ignore=M104,...] [--stop-at-corners] [--merge-tolerance U]
//!            gcode FILE|-                                  bring up, enable, run a G-code file
//!            print FILE                                    run FILE as a print job
//!            [--telemetry[=PATH|ADDR:PORT]] [--pace N]
//! ```
//!
//! `--telemetry` starts the telemetry tap (`docs/monitor.md`) for
//! `kiseki-monitor`. Bare, it listens on the default Unix socket
//! (`$XDG_RUNTIME_DIR/kiseki-telemetry.sock`) and never takes the next
//! argument as its value; `--telemetry=PATH` is a Unix socket at PATH,
//! `--telemetry=ADDR:PORT` a TCP listener (use `127.0.0.1:PORT` unless the
//! monitor runs on another machine; there is no authentication). An
//! existing file at PATH is never deleted unless it is a Unix socket
//! nothing listens on. `--pace N` holds a virtual-time simulation to N times real
//! time (1: watchable live; default: as fast as the CPU allows).
//!
//! `print` runs the file as a job (`kiseki_gcode::job`): a live progress
//! line on a terminal (plain lines every 10 s of machine time otherwise:
//! executed lines and bytes, layer, Z, elapsed and estimated remaining
//! time, heaters, queued motion); on a terminal the keys `p` pause, `r`
//! resume, `c` cancel. Ctrl-C cancels the job cleanly (motion stopped,
//! heaters and fans off, motors kept enabled); a second Ctrl-C halts at
//! once (machine fault path). Exit code 0 done, 1 failed, 2 cancelled
//! (130 when Ctrl-C cancelled). On real devices the motors stay enabled
//! at exit (the devices' host-loss timeout releases them). `gcode` stays
//! as it was (no job control, motion statistics at the end).
//!
//! `gcode` streams the moves continuously through the print-time queue and
//! then prints the motion statistics (moves, stops, junction speeds,
//! segments, bytes and CAN frames per device and their rates).
//! `--unknown` sets the policy for commands the G-code layer does not know
//! (default `harmless`: progress, display and object-label commands are
//! skipped with a note, anything else stops the job; `error`; `warn` skips
//! everything with a warning and is UNSAFE on a real printer, it would skip
//! heating commands too; `ignore=...` adds names to the harmless list).
//! `--merge-tolerance U` lets a motor's segment absorb following pieces
//! within U microsteps (default: each device's `merge-tolerance`, 0.25 on
//! CAN, 0.1 otherwise). `--stop-at-corners` turns lookahead off (every move ends
//! at rest; for comparison).
//!
//! COMMANDS are separated by `;` (or read line by line from stdin when
//! none are given): `status`, `endstops` (level and triggered state of
//! every endstop: check the polarity with the switch open and pressed
//! before the first homing), `home [x] [y] [z]`, `move X.. Y.. Z.. [F..]`
//! (absolute, F in mm/min), `enable`, `disable`, `position`, `recover`,
//! `shutdown`, `sleep <s>`, or any G-code line of the supported subset
//! (`G1 X10 F3000`, `G28`, `M114`, ...), and for an eddy probe `eddy-probe`
//! (status and a reading), `eddy-probe-calibrate start|accept|abort|reset-jog` and
//! `zjog <mm>` (docs/eddy-probe.md, "User procedure"); with `z-tilt` in the
//! config `z-tilt` (level the Z motors, live progress; same as G-code
//! `Z_TILT_ADJUST`) and `probe-at <x> <y>` (one switch-probe measurement
//! with the nozzle at X/Y); with `bed-mesh` `mesh calibrate` (measure and
//! apply, live progress; G-code `BED_MESH_CALIBRATE` / `G29`), `mesh clear`
//! (`BED_MESH_CLEAR`) and `mesh show` (the grid and its statistics). The machine is enabled before the
//! first command that needs it. `--sim` simulates every device (in memory,
//! or behind ptys with `--pty`); devices with `sim=#true` in the config
//! need it. SIGINT/SIGTERM halt every device, heaters off, motors kept
//! enabled until the devices' host-loss timeout releases them (decision
//! 2026-11-27); a normal end of COMMANDS releases every motor at once.
//!
//! Time with `--sim`: `gcode FILE` and `machine` with COMMANDS run in
//! virtual time (as fast as the CPU allows; the run reports machine time,
//! wall time and the speed-up). Virtual links get a USB-like 100 us delay
//! and up to 50 us jitter each way, seeded by `--seed`, so the printed
//! clock uncertainty is representative. The interactive `machine` prompt, `--pty`
//! and `--realtime` run in real time (`--sim-scale` slows or speeds the
//! simulated clocks there).

use kiseki_config::{Axis, LoadOptions, PrinterConfig, Transport};
use kiseki_gcode::{Interpreter, format_mesh_readout, format_position};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::io::Write;

type Res = Result<(), Box<dyn std::error::Error>>;

/// Default one-way link delay of `--sim` in virtual time.
const SIM_LINK_DELAY: std::time::Duration = std::time::Duration::from_micros(100);
/// Default largest extra random delay per datagram of `--sim` in virtual time.
const SIM_LINK_JITTER: std::time::Duration = std::time::Duration::from_micros(50);

#[derive(Debug)]
struct Opts {
    config: String,
    board_dirs: Vec<std::path::PathBuf>,
    include_dirs: Vec<std::path::PathBuf>,
    sim: bool,
    pty: bool,
    sim_start: Option<[f64; 3]>,
    sim_scale: f64,
    sim_bed_tilt: [f64; 3],
    sim_bed_surface: [f64; 3],
    realtime: bool,
    seed: u64,
    no_rt: bool,
    allow_firmware_mismatch: bool,
    unknown: kiseki_gcode::UnknownPolicy,
    stop_at_corners: bool,
    merge_tolerance: Option<f64>,
    force_can_reset: bool,
    telemetry: Option<kiseki_machine::telemetry::Listen>,
    pace: Option<f64>,
    rest: Vec<String>,
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        config: String::new(),
        board_dirs: Vec::new(),
        include_dirs: Vec::new(),
        sim: false,
        pty: false,
        sim_start: None,
        sim_scale: 1.0,
        sim_bed_tilt: [0.0; 3],
        sim_bed_surface: [0.0; 3],
        realtime: false,
        seed: 1,
        no_rt: false,
        allow_firmware_mismatch: false,
        unknown: kiseki_gcode::UnknownPolicy::Harmless,
        stop_at_corners: false,
        merge_tolerance: None,
        force_can_reset: false,
        telemetry: None,
        pace: None,
        rest: Vec::new(),
    };
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        use kiseki_machine::telemetry::Listen;
        if a == "--telemetry" {
            // Bare: the default socket. A value only as `--telemetry=V`,
            // so the flag never swallows the next argument (a file name).
            o.telemetry = Some(Listen::default_unix());
            continue;
        }
        if let Some(v) = a.strip_prefix("--telemetry=") {
            o.telemetry = Some(Listen::parse(v));
            continue;
        }
        let mut val = |k: &str| it.next().cloned().ok_or(format!("{k} needs a value"));
        match a.as_str() {
            "--config" => o.config = val("--config")?,
            "--board-dir" => o.board_dirs.push(val("--board-dir")?.into()),
            "--include-dir" => o.include_dirs.push(val("--include-dir")?.into()),
            "--sim" => o.sim = true,
            "--pty" => o.pty = true,
            "--realtime" => o.realtime = true,
            "--force-can-reset" => o.force_can_reset = true,
            "--seed" => {
                o.seed = val("--seed")?
                    .parse()
                    .map_err(|_| "--seed: an integer".to_string())?;
            }
            "--no-rt" => o.no_rt = true,
            "--allow-firmware-mismatch" => o.allow_firmware_mismatch = true,
            "--unknown" => o.unknown = kiseki_gcode::UnknownPolicy::parse(&val("--unknown")?)?,
            "--stop-at-corners" => o.stop_at_corners = true,
            "--merge-tolerance" => {
                o.merge_tolerance = Some(
                    val("--merge-tolerance")?
                        .parse()
                        .ok()
                        .filter(|v: &f64| (0.0..=1.0).contains(v))
                        .ok_or("--merge-tolerance: microsteps, 0 to 1".to_string())?,
                );
            }
            "--sim-start" => {
                let v = val("--sim-start")?;
                let p: Vec<f64> = v
                    .split(',')
                    .map(|s| s.trim().parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("--sim-start X,Y,Z: bad `{v}`"))?;
                let [x, y, z] = p[..] else {
                    return Err("--sim-start needs X,Y,Z".into());
                };
                o.sim_start = Some([x, y, z]);
            }
            "--sim-bed-tilt" => {
                // C,BX,BY: the simulated bed is C + BX x + BY y further
                // from the nozzle than flat (a `z-tilt` config only).
                let v = val("--sim-bed-tilt")?;
                let p: Vec<f64> = v
                    .split(',')
                    .map(|s| s.trim().parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("--sim-bed-tilt C,BX,BY: bad `{v}`"))?;
                let [c, bx, by] = p[..] else {
                    return Err("--sim-bed-tilt needs C,BX,BY".into());
                };
                o.sim_bed_tilt = [c, bx, by];
            }
            "--sim-bed-surface" => {
                // BOWL,TWIST,BUMPS (mm): a non-planar simulated bed over
                // the X/Y travel (`kiseki_machine::sim::BedSurface`).
                let v = val("--sim-bed-surface")?;
                let p: Vec<f64> = v
                    .split(',')
                    .map(|s| s.trim().parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("--sim-bed-surface BOWL,TWIST,BUMPS: bad `{v}`"))?;
                let [a, b, c] = p[..] else {
                    return Err("--sim-bed-surface needs BOWL,TWIST,BUMPS".into());
                };
                o.sim_bed_surface = [a, b, c];
            }
            "--pace" => {
                o.pace = Some(
                    val("--pace")?
                        .parse()
                        .ok()
                        .filter(|v: &f64| *v > 0.0 && v.is_finite())
                        .ok_or("--pace: a positive number (1 = real time)".to_string())?,
                );
            }
            "--sim-scale" => {
                o.sim_scale = val("--sim-scale")?
                    .parse()
                    .map_err(|_| "--sim-scale: a number".to_string())?;
            }
            _ => o.rest.push(a.clone()),
        }
    }
    if o.config.is_empty() {
        return Err("--config FILE".into());
    }
    if o.rest.first().map(String::as_str) == Some("print") && o.rest.len() < 2 {
        return Err("print needs FILE (the G-code file to print)".into());
    }
    Ok(o)
}

/// Entry point for argument lists containing `--config`.
pub fn main(args: &[String]) -> Res {
    let o = parse(args)?;
    let cfg = PrinterConfig::load(
        &o.config,
        &LoadOptions {
            board_dirs: o.board_dirs.clone(),
            include_dirs: o.include_dirs.clone(),
        },
    )?;
    for w in &cfg.warnings {
        eprintln!("{}", w.to_string().replace(": error: ", ": warning: "));
    }
    match o.rest.first().map(String::as_str) {
        Some("config") | None => {
            print!("{}", cfg.summary());
            return Ok(());
        }
        Some("machine" | "gcode" | "print") => {}
        Some(other) => {
            return Err(
                format!("unknown command `{other}` (config, machine, gcode, print)").into(),
            );
        }
    }
    let all_sim = cfg
        .devices
        .iter()
        .all(|d| d.link.transport == Transport::Sim);
    let any_sim = cfg
        .devices
        .iter()
        .any(|d| d.link.transport == Transport::Sim);
    if any_sim && !o.sim && !all_sim {
        return Err("some devices have `sim=#true`: run with --sim".into());
    }
    // Virtual time for scripted runs on the in-memory simulator; real time
    // for the interactive prompt, ptys and on request.
    let interactive = o.rest[0] == "machine" && o.rest.len() == 1;
    let virtual_time = (o.sim || all_sim) && !o.pty && !o.realtime && !interactive;
    let mut cfg = cfg;
    if (o.sim || all_sim)
        && let Some(p) = cfg.eddy_probe.as_mut()
    {
        // The simulator's eddy probe is not the machine's: use a calibration
        // from the simulator's own model, and keep any calibration run on
        // the simulator away from the real machine's file.
        let real = p.calibration_file.clone();
        p.calibration_file = std::env::temp_dir().join(format!(
            "kiseki-sim-{}",
            real.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("printer.eddy-probe.kdl")
        ));
        eprintln!(
            "sim: eddy probe `{}` uses a calibration from the simulator's model (not {}); a calibration run here writes {}",
            p.name,
            real.display(),
            p.calibration_file.display()
        );
    }
    let cfg = if o.sim || all_sim {
        kiseki_machine::sim::with_model_calibration(cfg)
    } else {
        cfg
    };
    // Held until this function returns (the end of the session).
    let _session_claims: Vec<kiseki_machine::Ownership>;
    let (sim, links) = if o.sim || all_sim {
        _session_claims = Vec::new();
        let so = SimOptions {
            clock: virtual_time.then(|| kiseki_time::World::new(o.seed)),
            seed: o.seed,
            pty: o.pty,
            // CAN devices share one simulated bus and are found by
            // discovery and device id, as on hardware.
            can_bus: !o.pty,
            start: o.sim_start,
            time_scale: o.sim_scale,
            bed_tilt: o.sim_bed_tilt,
            bed_surface: {
                let (x, y) = (cfg.axis(Axis::X), cfg.axis(Axis::Y));
                let [bowl, twist, bumps] = o.sim_bed_surface;
                kiseki_machine::sim::BedSurface {
                    centre: ((x.min + x.max) / 2.0, (y.min + y.max) / 2.0),
                    radius: (x.max - x.min) / 2.0,
                    bowl,
                    twist,
                    bumps,
                    bump_count: 6,
                    bump_width: (x.max - x.min) / 8.0,
                    bump_seed: o.seed,
                }
            },
            // Virtual links are otherwise ideal (zero delay and jitter),
            // which prints a clock uncertainty of 0.0 us; a USB-like
            // delay and jitter make the printed numbers representative.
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
        eprintln!(
            "sim: {} time",
            if virtual_time { "virtual" } else { "real" }
        );
        let (s, l) = SimPrinter::spawn(&cfg, &so)?;
        for i in 0..cfg.devices.len() {
            match s.pty_path(i) {
                Some(p) => eprintln!("sim: device `{}` on {p}", cfg.devices[i].name),
                None => eprintln!("sim: device `{}` in memory", cfg.devices[i].name),
            }
        }
        (Some(s), l)
    } else {
        // Device ownership (ksk-67fo): every device's locks before any is
        // touched; the identity locks (and the nodes without a USB
        // identity) are kept for the whole session, like the daemon's, so
        // a board that resets or re-enumerates during the session stays
        // ours under every name. A USB node's lock goes with its port.
        let claimed = kiseki_machine::claim_devices(&cfg)?;
        let (l, notes) = kiseki_machine::open_links_with(
            &cfg,
            &kiseki_machine::OpenOptions {
                force_can_reset: o.force_can_reset,
                ..Default::default()
            },
        )?;
        _session_claims = claimed.into_iter().filter(|c| c.persistent()).collect();
        for n in notes {
            eprintln!("note: {n}");
        }
        (None, l)
    };
    // `--pace`: hold the virtual world to N times real time.
    let pace_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pacer = match (o.pace, sim.as_ref()) {
        (Some(n), Some(s)) if s.clock().is_virtual() => {
            eprintln!("sim: paced at {n}x real time");
            s.clock()
                .pace(n, std::time::Duration::from_millis(10), pace_stop.clone())
                .transpose()?
        }
        (Some(_), _) => {
            eprintln!("note: --pace applies to a virtual-time simulation only; ignored");
            None
        }
        _ => None,
    };
    // SIGINT / SIGTERM (user decision 2026-11-27): inside a print job the
    // first one cancels the job cleanly; otherwise halt every device,
    // heaters off, motors kept enabled, exit 130. Installed before
    // bring-up: a signal during bring-up lets it finish (or fail, which
    // releases what it touched), then halts. A second signal exits at
    // once. Every exit restores the terminal.
    // SIGKILL cannot be caught: on USB the port close stops motion at once
    // and the devices' host-loss timeout releases the drivers; on CAN, pty
    // or the simulator queued segments run to their end first.
    let signalled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let slot: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<Machine>>>> =
        std::sync::Arc::default();
    let job_slot: std::sync::Arc<std::sync::Mutex<Option<kiseki_gcode::job::JobHandle>>> =
        std::sync::Arc::default();
    let job_cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let (signalled, slot) = (signalled.clone(), slot.clone());
        let (job_slot, job_cancelled) = (job_slot.clone(), job_cancelled.clone());
        ctrlc::set_handler(move || {
            // Inside a print job the first signal cancels it cleanly (the
            // handle only sets a flag).
            if !job_cancelled.swap(true, std::sync::atomic::Ordering::SeqCst)
                && let Some(h) = job_slot.lock().ok().and_then(|g| g.clone())
            {
                eprintln!("\nsignal: cancelling the job (again to halt at once)");
                h.cancel();
                return;
            }
            if signalled.swap(true, std::sync::atomic::Ordering::SeqCst) || virtual_time {
                // A virtual-time printer has nothing physical to stop (and
                // this thread is not part of its world).
                exit(130);
            }
            let m = slot.lock().ok().and_then(|g| g.clone());
            let Some(m) = m else {
                eprintln!("signal: bring-up in progress; shutting down once it ends");
                return;
            };
            // User decision 2026-11-27: halt motion, heaters off, motors
            // kept enabled (the devices' host-loss timeout releases them).
            eprintln!("signal: halting every device, heaters off, motors kept enabled");
            m.halt("signal");
            eprintln!("machine {}", m.state());
            exit(130);
        })?;
    }
    // Relay threads ask for real-time priority on real devices (config
    // `machine { realtime-priority #false }` or `--no-rt` turns it off);
    // never for the simulator.
    let simulated = sim.is_some();
    let mut mopts = MachineOptions::default();
    if cfg.machine.realtime_priority && !o.no_rt && !simulated {
        mopts.hub = kiseki_host::relay::HubConfig::realtime();
    }
    mopts.allow_firmware_mismatch = o.allow_firmware_mismatch;
    mopts.queue.stop_at_corners = o.stop_at_corners;
    mopts.queue.merge_tolerance = o.merge_tolerance;
    // The cold-extrusion guard is the library's: the extruder's heater
    // (simulated too) must be hot; only a config without an extruder
    // heater on the simulator, or `allow-cold-extrusion #true`, bypasses.
    // Bound before bring-up: a bad or taken address fails before any device
    // is touched. Sockets are removed on every exit path.
    let bound = match &o.telemetry {
        Some(l) => {
            if l.is_exposed() {
                eprintln!(
                    "warning: telemetry on {l} is reachable from the network and has no authentication"
                );
            }
            let b = kiseki_machine::telemetry::Tap::bind(kiseki_machine::telemetry::TapOptions {
                listen: vec![l.clone()],
                source: format!("kiseki-cli {}", env!("CARGO_PKG_VERSION")),
                interval: kiseki_machine::telemetry::INTERVAL,
            })
            .map_err(|e| format!("--telemetry {l}: {e}"))?;
            if let Ok(mut g) = TAP_SOCKETS.lock() {
                *g = b.socket_paths().to_vec();
            }
            eprintln!("telemetry: listening on {l}");
            Some(b)
        }
        None => None,
    };
    let m = std::sync::Arc::new(Machine::start(cfg, links, mopts)?);
    if mopts.hub.rt_priority.is_some() {
        let refused: Vec<String> = m
            .rt_status()
            .into_iter()
            .filter_map(|(n, r)| r.err().map(|e| format!("{n}: {e}")))
            .collect();
        if let Some(first) = refused.first() {
            eprintln!(
                "note: real-time priority refused for {} relay thread(s) ({first}); running normally (grant it: docs/development.md)",
                refused.len()
            );
        }
    }
    for f in m.cleared_faults() {
        eprintln!("warning: {f}");
    }
    for w in m.warnings() {
        // The firmware-mismatch warning carries its own `WARNING:` lead.
        if w.starts_with("WARNING:") {
            eprintln!("{w}");
        } else {
            eprintln!("warning: {w}");
        }
    }
    for w in m.thermal_notices() {
        eprintln!("{w}");
    }
    if let Ok(mut g) = slot.lock() {
        *g = Some(m.clone());
    }
    if signalled.load(std::sync::atomic::Ordering::SeqCst) {
        // As any signal (decision 2026-11-27): halt, heaters off, motors
        // as they are (normally not enabled yet at this point).
        m.halt("signal");
        eprintln!("machine {}", m.state());
        exit(130);
    }
    eprintln!("machine {}", m.state());
    let tap = match bound {
        Some(b) => Some(b.start(&m).map_err(|e| format!("--telemetry: {e}"))?),
        None => None,
    };
    let mut exit_code = 0;
    let r = match o.rest[0].as_str() {
        "gcode" => {
            let bus = sim.as_ref().and_then(|s| s.can_bus());
            let (f0, t0, p0) = (
                bus.map(|b| b.frames()),
                m.clock().now(),
                m.motion_stats().planned_s,
            );
            let r = run_gcode(&m, o.rest.get(1).map(String::as_str), &o.unknown);
            if let (Some(b), Some(f0)) = (bus, f0) {
                // Every frame on the simulated bus, both directions (segments,
                // acks, credit, clock samples). The bus does not model bit
                // timing: the load at 1 Mbit/s is computed (125 bits per
                // 8-byte frame incl. stuffing).
                let n = b.frames() - f0;
                let secs = m.clock().elapsed(t0).as_secs_f64().max(1e-9);
                let motion = (m.motion_stats().planned_s - p0).max(1e-9);
                println!(
                    "  simulated CAN bus: {n} frames, {:.0}/s over the run, {:.0}/s over the planned motion ({:.1} % of classic CAN at 1 Mbit/s)",
                    n as f64 / secs,
                    n as f64 / motion,
                    n as f64 / motion * 125.0 / 1e6 * 100.0
                );
            }
            r
        }
        "print" => {
            let code = run_print(
                &m,
                o.rest.get(1).map(String::as_str),
                &o.unknown,
                &job_slot,
                tap.as_ref(),
            );
            if let Ok(mut g) = job_slot.lock() {
                *g = None;
            }
            let code = code.map(|c| {
                if c == 2 && job_cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                    130
                } else {
                    c
                }
            });
            match code {
                Ok(0) => Ok(()),
                Ok(c) => {
                    exit_code = c;
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        _ => run_commands(&m, &o.rest[1..], sim.as_ref()),
    };
    // The tap's last snapshot shows the end state of the job (before the
    // shutdown below).
    if let Some(t) = tap {
        t.stop();
    }
    // A print on real devices keeps the motors enabled (heaters are off).
    let keep = o.rest[0] == "print" && sim.is_none();
    if !keep
        && m.state() != State::Shutdown
        && let Err(e) = m.shutdown()
    {
        eprintln!("shutdown: {e}");
    }
    if signalled.load(std::sync::atomic::Ordering::SeqCst) {
        // The handler shuts down and exits too; either way the code is 130.
        exit(130);
    }
    if let Ok(mut g) = slot.lock() {
        *g = None;
    }
    pace_stop.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(p) = pacer {
        let _ = p.join();
    }
    drop(m);
    if let Some(s) = sim {
        s.stop();
    }
    if signalled.load(std::sync::atomic::Ordering::SeqCst) {
        exit(130);
    }
    if r.is_ok() && exit_code != 0 {
        exit(exit_code);
    }
    r
}

/// The terminal settings to restore (`stty -g`) while [`Cbreak`] holds it.
static SAVED_TTY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Restore the terminal (echo, cooked mode) if cbreak mode is on: on every
/// exit path (drop, signal exits, panics).
fn restore_tty() {
    let saved = SAVED_TTY.lock().ok().and_then(|mut g| g.take());
    if let (Some(s), Ok(t)) = (saved, std::fs::File::open("/dev/tty")) {
        let _ = std::process::Command::new("stty").arg(s).stdin(t).status();
    }
}

/// Unix socket files the telemetry tap made, removed on every exit path
/// that skips destructors (signals).
static TAP_SOCKETS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// `std::process::exit` after restoring the terminal and removing the
/// tap's socket files (exit runs no destructors).
fn exit(code: i32) -> ! {
    restore_tty();
    if let Ok(mut g) = TAP_SOCKETS.lock() {
        for p in g.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
    std::process::exit(code)
}

/// Terminal in cbreak mode (keys without Enter, no echo; Ctrl-C still
/// signals) while alive; also restored on signal exits and panics.
struct Cbreak;

impl Cbreak {
    fn new() -> Self {
        let tty = || std::fs::File::open("/dev/tty").ok();
        let saved = tty().and_then(|t| {
            std::process::Command::new("stty")
                .arg("-g")
                .stdin(t)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        });
        if let Ok(mut g) = SAVED_TTY.lock() {
            *g = saved;
        }
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_tty();
            prev(info);
        }));
        if let Some(t) = tty() {
            let _ = std::process::Command::new("stty")
                .args(["-icanon", "-echo", "min", "1"])
                .stdin(t)
                .status();
        }
        Self
    }
}

impl Drop for Cbreak {
    fn drop(&mut self) {
        restore_tty();
    }
}

/// `print FILE`: the job runner with progress and keyboard control.
/// Returns the job's exit code.
fn run_print(
    m: &Machine,
    file: Option<&str>,
    unknown: &kiseki_gcode::UnknownPolicy,
    slot: &std::sync::Mutex<Option<kiseki_gcode::job::JobHandle>>,
    tap: Option<&kiseki_machine::telemetry::Tap>,
) -> Result<i32, Box<dyn std::error::Error>> {
    use kiseki_gcode::job::{Job, JobOptions, JobState};
    use std::io::{IsTerminal, Read};
    let file = file.ok_or("print needs FILE")?;
    ensure_enabled(m)?;
    let tty = std::io::stdout().is_terminal();
    let keys = tty && std::io::stdin().is_terminal();
    let job = Job::open(
        file,
        JobOptions {
            unknown: unknown.clone(),
            status_interval: std::time::Duration::from_millis(if tty { 500 } else { 1000 }),
        },
    )
    .map_err(|e| format!("{file}: {e}"))?;
    let h = job.handle();
    if let Ok(mut g) = slot.lock() {
        *g = Some(h.clone());
    }
    if let Some(t) = tap {
        let h = h.clone();
        t.set_job(Some(Box::new(move || Some(job_telemetry(&h.status())))));
    }
    let _cbreak = keys.then(Cbreak::new);
    if keys {
        eprintln!("keys: p pause, r resume, c cancel; Ctrl-C cancel (twice: halt)");
        let h = h.clone();
        // Reads the terminal only; it touches the job through its flags
        // (never blocks a world). Detached: it ends with the process.
        #[allow(clippy::disallowed_methods)]
        let _ = std::thread::Builder::new()
            .name("keys".into())
            .spawn(move || {
                let mut b = [0u8; 1];
                let mut stdin = std::io::stdin();
                while stdin.read(&mut b).is_ok_and(|n| n == 1) {
                    match b[0] {
                        b'p' | b'P' => h.pause(),
                        b'r' | b'R' => h.resume(),
                        b'c' | b'C' => h.cancel(),
                        _ => {}
                    }
                }
            });
    }
    let (mut last_state, mut last_plain) = (JobState::Idle, None::<std::time::Duration>);
    let report = job.run(m, |s| {
        let changed = s.state != last_state;
        last_state = s.state.clone();
        if tty {
            print!("\r{}\x1b[K", s.line());
            if changed {
                println!();
            }
            let _ = std::io::stdout().flush();
        } else if changed
            || last_plain.is_none_or(|t| s.elapsed >= t + std::time::Duration::from_secs(10))
        {
            last_plain = Some(s.elapsed);
            println!("{}", s.line());
        }
    });
    if tty {
        println!();
    }
    for l in &report.output {
        println!("{l}");
    }
    let s = &report.status;
    println!(
        "job {}: {} lines of {}, {} elapsed ({} paused); machine {}",
        s.state,
        s.done.lines,
        s.total_lines.map_or("?".into(), |t| t.to_string()),
        kiseki_gcode::job::hms(s.elapsed),
        kiseki_gcode::job::hms(s.paused),
        m.state()
    );
    print_queue_lines(m, &m.motion_stats());
    Ok(report.exit_code())
}

/// The job part of a telemetry snapshot.
fn job_telemetry(s: &kiseki_gcode::job::JobStatus) -> kiseki_machine::telemetry::JobSnap {
    kiseki_machine::telemetry::JobSnap {
        name: s.name.clone(),
        state: s.state.to_string(),
        line: s.done.lines as u64,
        total_lines: s.total_lines.map(|t| t as u64),
        layer: s.done.layer,
        progress: s.fraction(),
        z_mm: s.z,
        elapsed_s: s.elapsed.as_secs_f64(),
        paused_s: s.paused.as_secs_f64(),
        remaining_s: s.remaining.map(|r| r.as_secs_f64()),
        waiting: s.waiting.clone(),
    }
}

/// Per device: the least queued motion and the time below the guarantee.
fn print_queue_lines(m: &Machine, st: &kiseki_machine::MotionStats) {
    for (i, b) in st.min_buffered.iter().enumerate() {
        println!(
            "  device {}: least queued motion {:.1} ms, {:.3} s below the {:.0} ms guarantee",
            m.config().devices[i].name,
            b * 1e3,
            st.below_guarantee.get(i).copied().unwrap_or(0.0),
            m.queue_options().min_queue_time.as_secs_f64() * 1e3
        );
    }
}

fn ensure_enabled(m: &Machine) -> Res {
    if m.state() == State::Configured {
        m.enable()?;
    }
    Ok(())
}

fn run_gcode(m: &Machine, file: Option<&str>, unknown: &kiseki_gcode::UnknownPolicy) -> Res {
    let file = file.ok_or("gcode FILE (or - for stdin)")?;
    ensure_enabled(m)?;
    let mut it = Interpreter {
        unknown: unknown.clone(),
        ..Interpreter::default()
    };
    let before = m.motion_stats();
    let stats = if file == "-" {
        it.run_timed(m, std::io::stdin().lock(), |s| println!("{s}"))
    } else {
        let f = std::fs::File::open(file).map_err(|e| format!("{file}: {e}"))?;
        it.run_timed(m, std::io::BufReader::new(f), |s| println!("{s}"))
    };
    println!(
        "{stats}; {} ({}); {}",
        format_position(m),
        m.state(),
        if m.clock().is_virtual() {
            "virtual time"
        } else {
            "real time"
        }
    );
    let st = m.motion_stats();
    let secs = stats.simulated.as_secs_f64().max(1e-9);
    println!(
        "motion: {} moves ({} queued), {} dwells, {} runs, {} full stops inside runs; {:.1} mm planned over {:.3} s; junction speed mean {:.1} mm/s, max {:.1} mm/s; {} unknown commands skipped",
        st.moves - before.moves,
        it.moves,
        st.dwells - before.dwells,
        st.runs - before.runs,
        st.stops - before.stops,
        st.distance - before.distance,
        st.planned_s - before.planned_s,
        st.mean_junction(),
        st.max_junction,
        it.skipped
    );
    print_queue_lines(m, &st);
    for (i, d) in st.per_device.iter().enumerate() {
        let b = before.per_device.get(i).copied().unwrap_or((0, 0, 0));
        let (n, by, fr) = (d.0 - b.0, d.1 - b.1, d.2 - b.2);
        println!(
            "  device {}: {n} segments ({:.0}/s), {by} B ({:.0} B/s), {fr} classic CAN frames ({:.0}/s, plus one ack frame per segment back)",
            m.config().devices[i].name,
            n as f64 / secs,
            by as f64 / secs,
            fr as f64 / secs
        );
    }
    for h in m.temperatures() {
        let now = h.temp.map_or("--".into(), |t| format!("{t:.1} °C"));
        let held = h.hold.map_or("never settled".into(), |x| {
            format!(
                "held {:.1} °C within {:+.1}/{:+.1} °C over {} readings",
                x.target, x.min, x.max, x.samples
            )
        });
        println!(
            "  heater {}: {held}; now {now}, target {:.1} °C",
            h.name, h.target
        );
    }
    match stats.error {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

fn run_commands(m: &Machine, args: &[String], sim: Option<&SimPrinter>) -> Res {
    let mut it = Interpreter::default();
    if args.is_empty() {
        let stdin = std::io::stdin();
        let mut line = String::new();
        eprintln!("{SESSION_BANNER}");
        let mut quit_asked = false;
        loop {
            eprint!("> ");
            let _ = std::io::stderr().flush();
            line.clear();
            match read_session_line(&mut stdin.lock(), &mut line) {
                Ok(0) => {
                    eprintln!("end of input: {RELEASE_WARNING}");
                    return Ok(());
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("cannot read input ({e}): {RELEASE_WARNING}");
                    return Ok(());
                }
            }
            match quit_gate(&mut quit_asked, line.trim()) {
                QuitGate::Ask => {
                    eprintln!(
                        "{RELEASE_WARNING} Support the carriage, then type `quit` again (anything else cancels)."
                    );
                    continue;
                }
                QuitGate::Quit => return Ok(()),
                QuitGate::Run => {}
            }
            if is_release(line.trim()) {
                eprintln!("{RELEASE_WARNING}");
            }
            match one(m, &mut it, line.trim(), sim) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(e) => println!("error: {e}"),
            }
        }
    }
    let joined = args.join(" ");
    for c in joined.split(';') {
        if one(m, &mut it, c.trim(), sim)? {
            break;
        }
    }
    Ok(())
}

/// Read one line of the interactive session as bytes, lossily decoded:
/// a stray non-UTF-8 byte (a pasted Latin-1 "µ") is a bad command, not
/// the end of the session. `Ok(0)` is end of input, `Err` a real I/O
/// error (a hung-up terminal); the caller treats both as a release.
fn read_session_line(r: &mut impl std::io::BufRead, line: &mut String) -> std::io::Result<usize> {
    let mut buf = Vec::new();
    let n = r.read_until(b'\n', &mut buf)?;
    line.push_str(&String::from_utf8_lossy(&buf));
    Ok(n)
}

/// Printed when the interactive session starts (review finding: a belted
/// Z that drops on release needs the whole Z sequence in one session).
const SESSION_BANNER: &str = "Interactive machine session: one command per line. Motors stay energised between commands. They are released by `quit` (asks first), end of input (Ctrl-D, an ended pipe, a closed terminal, a dropped SSH session: no confirmation), `disable`, `shutdown`, 5 s after this program dies, and after `faulted-release-timeout` once faulted: an axis that drops when released (a belted Z) falls then. Support it first, and run the session locally or inside tmux/screen, not over a connection that can drop.";
/// Printed before anything that releases the motors.
const RELEASE_WARNING: &str =
    "WARNING: every motor is released now: an axis that drops when released (a belted Z) falls.";

/// What a line does to the interactive session's quit confirmation.
#[derive(Debug, PartialEq)]
enum QuitGate {
    /// First `quit`: warn and ask again.
    Ask,
    /// Confirmed: end the session (the motors release).
    Quit,
    /// Any other line: run it (and cancel a pending confirmation).
    Run,
}

fn quit_gate(asked: &mut bool, line: &str) -> QuitGate {
    let q = matches!(line.to_ascii_lowercase().as_str(), "quit" | "exit");
    match (q, *asked) {
        (true, true) => QuitGate::Quit,
        (true, false) => {
            *asked = true;
            QuitGate::Ask
        }
        (false, _) => {
            *asked = false;
            QuitGate::Run
        }
    }
}

/// Does this command release the motors?
fn is_release(line: &str) -> bool {
    // Drop a comment and a checksum, then an `N<digits>` line number.
    let body = line.split([';', '*']).next().unwrap_or("");
    let mut words = body.split_whitespace();
    let mut h = words.next().unwrap_or("").to_ascii_lowercase();
    if h.len() > 1 && h.starts_with('n') && h[1..].bytes().all(|b| b.is_ascii_digit()) {
        h = words.next().unwrap_or("").to_ascii_lowercase();
    }
    // `M084` is `M84`.
    if let Some(num) = h.strip_prefix('m')
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        h = format!("m{}", num.trim_start_matches('0'));
    }
    matches!(h.as_str(), "disable" | "shutdown" | "m84" | "m18")
}

/// Run one command; `Ok(true)` to stop.
fn one(
    m: &Machine,
    it: &mut Interpreter,
    c: &str,
    sim: Option<&SimPrinter>,
) -> Result<bool, Box<dyn std::error::Error>> {
    let mut w = c.split_whitespace();
    let Some(head) = w.next() else {
        return Ok(false);
    };
    match head.to_ascii_lowercase().as_str() {
        "status" => {
            let s = m.status();
            println!("state: {}", s.state);
            println!("homed: {}", homed(s.homed));
            if let Some(left) = s.release_in {
                println!(
                    "drivers released in {:.0} s unless recovered (faulted-release-timeout)",
                    left.as_secs_f64()
                );
            }
            if s.fault_released {
                println!("drivers released: Faulted longer than faulted-release-timeout");
            }
            if !s.unreleased.is_empty() {
                println!(
                    "drivers not yet confirmed released (retried every second): {}",
                    s.unreleased.join(", ")
                );
            }
            let f = |v: Option<f64>| v.map_or("?".to_string(), |v| format!("{v:.4}"));
            println!(
                "position: X{} Y{} Z{}",
                f(s.position[0]),
                f(s.position[1]),
                f(s.position[2])
            );
            for d in &s.devices {
                println!(
                    "device {} ({}): clock {:+.1} ppm, uncertainty {:.1} us, {} samples{}",
                    d.name,
                    d.board,
                    d.ppm,
                    d.uncertainty.as_secs_f64() * 1e6,
                    d.samples,
                    d.link_failed
                        .as_ref()
                        .map_or(String::new(), |e| format!(", LINK FAILED: {e}"))
                );
            }
            println!("background clock samples: {}", s.clock_samples);
            if let Some(sim) = sim {
                let p = sim.toolhead();
                println!("simulated toolhead: X{:.4} Y{:.4} Z{:.4}", p[0], p[1], p[2]);
            }
        }
        "home" => {
            ensure_enabled(m)?;
            let axes: Vec<Axis> = w
                .map(|a| Axis::parse(a).ok_or(format!("home: unknown axis `{a}`")))
                .collect::<Result<_, _>>()?;
            for r in m.home(&axes)? {
                for n in &r.notes {
                    println!("{n}");
                }
                let Some(s) = r.approaches.last() else {
                    continue;
                };
                if let Some(pm) = &r.eddy_probe {
                    println!(
                        "homed {} with the eddy probe: {pm}; correction {:+.4} mm, overshoot {:.4} mm{}{}",
                        r.axis,
                        r.correction,
                        s.overshoot,
                        if s.backed_off { ", lifted first" } else { "" },
                        s.stop_latency.map_or(String::new(), |l| format!(
                            ", stop latency {:.2} ms",
                            l * 1e3
                        ))
                    );
                    continue;
                }
                println!(
                    "homed {}: reference shift {:+.4} mm, uncertainty {:.4} um, overshoot {:.4} mm{}",
                    r.axis,
                    r.correction,
                    s.uncertainty * 1e3,
                    s.overshoot,
                    s.stop_latency.map_or(String::new(), |l| format!(
                        ", stop latency {:.2} ms",
                        l * 1e3
                    ))
                );
            }
            println!("{}", format_position(m));
        }
        "z-tilt" => {
            ensure_enabled(m)?;
            let r = m.z_tilt_adjust(&mut |ev| println!("{}", kiseki_gcode::format_ztilt_event(ev)));
            let r = r?;
            println!("{}", kiseki_gcode::format_ztilt_report(&r));
            println!("{}", format_position(m));
        }
        "mesh" => match w.next().unwrap_or("show") {
            "neopixel" => {
                // neopixel <name> <r> <g> <b> [<w>] [@<n>|@<a>-<b>] (LEDs from 1)
                const USAGE: &str = "neopixel <name> <r> <g> <b> [<w>] [@<led>|@<first>-<last>] (colours 0..1, LEDs from 1)";
                let Some(name) = w.next() else {
                    return Err(USAGE.into());
                };
                let rest: Vec<&str> = w.collect();
                let (cols, which) = match rest.split_last() {
                    Some((l, c)) if l.starts_with('@') => (c, Some(&l[1..])),
                    _ => (&rest[..], None),
                };
                let v: Vec<f64> = cols.iter().filter_map(|c| c.parse().ok()).collect();
                if v.len() != cols.len() || !(3..=4).contains(&v.len()) {
                    return Err(USAGE.into());
                }
                let rgbw = [v[0], v[1], v[2], v.get(3).copied().unwrap_or(0.0)];
                let num = |s: &str| s.parse::<u16>().ok().filter(|n| *n >= 1).map(|n| n - 1);
                let range = match which {
                    None => kiseki_machine::PixelRange::All,
                    Some(s) => {
                        let (a, b) = s.split_once('-').unwrap_or((s, s));
                        match (num(a), num(b)) {
                            (Some(a), Some(b)) => kiseki_machine::PixelRange::Span(a, b),
                            _ => return Err(USAGE.into()),
                        }
                    }
                };
                m.set_neopixel(name, range, rgbw)?;
            }
            "calibrate" => {
                ensure_enabled(m)?;
                let r = m.bed_mesh_calibrate(&mut |ev| {
                    println!("{}", kiseki_gcode::format_mesh_event(ev))
                })?;
                print!("{}", r.dump());
                println!("bed-mesh: applied");
            }
            "clear" => {
                let before = m.mesh_readout();
                let had = m.bed_mesh_clear()?;
                println!("{}", kiseki_gcode::format_mesh_clear(had, before));
            }
            "show" => match m.bed_mesh() {
                Some((mesh, active)) => {
                    print!("{}", mesh.dump());
                    if let Some(r) = m.mesh_readout() {
                        println!("{}", format_mesh_readout(&r));
                    }
                    println!(
                        "{}",
                        if active {
                            "in force"
                        } else {
                            "held, NOT in force (an axis is not homed; homing Z discards it)"
                        }
                    );
                }
                None => println!("no bed mesh"),
            },
            o => {
                return Err(
                    format!("mesh {o}: use `mesh calibrate`, `mesh clear` or `mesh show`").into(),
                );
            }
        },
        "probe-at" => {
            ensure_enabled(m)?;
            let mut num = |what: &str| -> Result<f64, String> {
                w.next()
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| v.is_finite())
                    .ok_or(format!("probe-at <x> <y>: {what} missing or not a number"))
            };
            let (x, y) = (num("x")?, num("y")?);
            let p = m.probe_point(x, y)?;
            println!(
                "probe at X{:.3} Y{:.3} (nozzle X{x} Y{y}): z={:.4} mm, samples {}, spread {:.4} mm",
                p.probe.0,
                p.probe.1,
                p.z,
                p.samples
                    .iter()
                    .map(|v| format!("{v:.4}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                p.spread
            );
        }
        "move" => {
            ensure_enabled(m)?;
            let rest: Vec<&str> = w.collect();
            let was = it.absolute;
            it.absolute = true;
            let r = it.run_line(m, &format!("G1 {}", rest.join(" ")), 1);
            it.absolute = was;
            r?;
            println!("{}", format_position(m));
        }
        "position" => {
            let p = m.position();
            println!("{}", format_position(m));
            if let Some(r) = m.mesh_readout() {
                println!("  {}", format_mesh_readout(&r));
            }
            for mp in &p.motors {
                println!(
                    "  stepper {}: {}:{} at {} usteps ({:.4} mm)",
                    mp.stepper, mp.device, mp.index, mp.usteps, mp.mm
                );
            }
        }
        "enable" => m.enable()?,
        "disable" => m.disable()?,
        "recover" => println!("machine {}", m.recover()?),
        "shutdown" => {
            m.shutdown()?;
            println!("machine {}", m.state());
            return Ok(true);
        }
        "quit" | "exit" => return Ok(true),
        "sleep" => {
            let secs: f64 = w
                .next()
                .and_then(|v| v.parse().ok())
                .filter(|v: &f64| v.is_finite() && (0.0..=3600.0).contains(v))
                .ok_or("sleep <seconds>, 0..=3600")?;
            m.clock().sleep(std::time::Duration::from_secs_f64(secs));
        }
        "endstops" => {
            for e in m.endstops()? {
                println!(
                    "endstop {} ({}:{}, MCU pull {}{}, board pull {}): {} -> {}",
                    e.axis,
                    e.device,
                    e.input,
                    e.pull.as_str(),
                    if e.pull_from_config {
                        ""
                    } else {
                        " (board default)"
                    },
                    e.external_pull.as_str(),
                    if e.level_high { "high" } else { "low" },
                    if e.triggered { "TRIGGERED" } else { "open" }
                );
                if e.floating {
                    println!(
                        "  WARNING: nothing pulls this input (no board resistor, MCU pull none): an open contact floats and this reading means nothing"
                    );
                }
            }
        }
        "temps" => {
            for h in m.temperatures() {
                println!(
                    "heater {}: {} -> target {:.1} °C, duty {:.0} %, {}{}",
                    h.name,
                    h.temp.map_or("no reading".into(), |t| format!("{t:.1} °C")),
                    h.target,
                    h.duty * 100.0,
                    h.control,
                    h.resolution
                        .map_or(String::new(), |r| format!(", {r:.2} °C/ADC code here"))
                );
            }
            for t in m.sensors() {
                println!(
                    "sensor {}: {}",
                    t.name,
                    match (t.temp, &t.fault) {
                        (Some(v), _) => format!("{v:.1} °C"),
                        (None, Some(f)) => format!("SENSOR FAULT: {f}"),
                        (None, None) => "no reading".into(),
                    }
                );
            }
            for f in m.fans() {
                println!(
                    "fan {}: {:.0} %{}",
                    f.name,
                    f.duty * 100.0,
                    if f.forced {
                        " (forced on by the device: heater link or cooling backstop)"
                    } else {
                        ""
                    }
                );
            }
            for w in m.take_thermal_warnings() {
                println!("WARNING: {w}");
            }
        }
        "heat" => {
            let (Some(h), Some(t)) = (w.next(), w.next().and_then(|v| v.parse::<f64>().ok()))
            else {
                return Err("heat <heater> <°C> (0 = off)".into());
            };
            m.set_temperature(h, t)?;
        }
        "wait" => {
            let h = w.next().ok_or("wait <heater>")?;
            let bed = m
                .config()
                .heaters
                .iter()
                .find(|x| x.name == h)
                .is_some_and(|x| x.bed);
            let s = m.wait_temperature(h, kiseki_machine::TempWait::for_heater(bed))?;
            println!("heater {h} at temperature after {s:.1} s");
        }
        "fan" => {
            let (Some(f), Some(d)) = (w.next(), w.next().and_then(|v| v.parse::<f64>().ok()))
            else {
                return Err("fan <name> <0..1>".into());
            };
            m.set_fan(f, d)?;
        }
        "led" => {
            let (Some(l), Some(b)) = (w.next(), w.next().and_then(|v| v.parse::<f64>().ok()))
            else {
                return Err("led <name> <0..1>".into());
            };
            m.set_led(l, b)?;
        }
        "calibrate" => {
            let (Some(h), Some(t)) = (w.next(), w.next().and_then(|v| v.parse::<f64>().ok()))
            else {
                return Err("calibrate <heater> <°C> [fan]".into());
            };
            let fan = w.next();
            println!("calibrating heater {h} towards {t} °C (several minutes; keep watching it)");
            let c = m.calibrate_heater(h, t, fan)?;
            println!(
                "done in {:.0} s ({} samples, rms {:.3} °C/s); put this in heater \"{h}\":\n    {}",
                c.seconds,
                c.samples,
                c.rms,
                c.config_text(fan)
            );
        }
        "eddy-probe" => {
            let st = m.eddy_probe_status()?;
            match &st.ready {
                Ok(id) => println!(
                    "eddy-probe {}: chip ids 0x{:04x} 0x{:04x}",
                    st.name, id.manufacturer, id.device
                ),
                Err(e) => println!("eddy-probe {}: NOT WORKING: {e}", st.name),
            }
            match &st.calibration {
                Ok(c) => println!(
                    "  calibration: {:.3}..{:.3} mm over {:.0}..{:.0} Hz, {} points, RMS {:.4} mm (largest {:.4} mm)",
                    c.h_lo,
                    c.h_hi,
                    c.f_lo,
                    c.f_hi,
                    c.points.len(),
                    c.rms,
                    c.max_residual
                ),
                Err(e) => println!("  calibration: {e}"),
            }
            if st.session {
                println!("  calibration session open");
            }
            let (d, u, b) = st.jog;
            if d > 0.0 || u > 0.0 {
                println!(
                    "  manual jog since Z was last homed: down {d:.2} of at most {b} mm, up {u:.2} (net up at most {b}, total up at most {} mm)",
                    2.0 * b
                );
            }
            match st.reading {
                Some(Ok(r)) if r.far > 0 => {
                    println!("  reading: far (amplitude-high): {r}");
                    println!(
                        "  Before homing Z, hold the nozzle a few mm above the bed and check that a numeric height appears here."
                    );
                }
                Some(Ok(r)) => println!("  reading: {r}"),
                Some(Err(e)) => println!("  reading failed: {e}"),
                None => {}
            }
            match st.eddy_polls {
                Some(Ok(s)) if s.polls > 0 => println!(
                    "  eddy probe polls with data since the last `eddy-probe`: {}, each {}..{} us (typical {} us), longest interval between polls {} us",
                    s.polls, s.poll_min_us, s.poll_max_us, s.poll_typical_us, s.interval_max_us
                ),
                Some(Ok(_)) => println!(
                    "  eddy probe polls with data: none measured (simulator, or no conversion)"
                ),
                Some(Err(e)) => println!("  eddy probe poll timing: {e}"),
                None => {}
            }
        }
        "eddy-probe-calibrate" => {
            ensure_enabled(m)?;
            match w.next() {
                Some("start") => {
                    let r = m.eddy_probe_calibrate_start()?;
                    println!("eddy-probe calibration: at the calibration X/Y; Z is NOT homed now.");
                    println!("  reading: {r}");
                    println!(
                        "  Put a sheet of paper under the nozzle. Lower it with `zjog -<mm>` (at most 5 mm per jog: large steps only while the gap is clearly larger), then smaller steps (`zjog -0.1`, `zjog -0.02`) until the paper just drags; finish with a small upward step if you went too far."
                    );
                    println!(
                        "  WARNING: zjog moves blind (Z is unhomed): every step goes down by what you type. Too far presses the nozzle into the bed. Then `eddy-probe-calibrate accept` (or `abort`)."
                    );
                }
                Some("accept") => {
                    println!(
                        "eddy-probe calibration: this position is Z = 0; up to the top, then sampling every height on the way down to Z = 0"
                    );
                    let r = m.eddy_probe_calibrate_accept()?;
                    println!(
                        "eddy-probe calibration: {} points {:.3}..{:.3} mm, {:.0}..{:.0} Hz, fit RMS {:.4} mm (largest {:.4} mm); written to {}",
                        r.map.points.len(),
                        r.map.h_lo,
                        r.map.h_hi,
                        r.map.f_lo,
                        r.map.f_hi,
                        r.map.rms,
                        r.map.max_residual,
                        r.file.display()
                    );
                    for wn in &r.warnings {
                        println!("  WARNING: {wn}");
                    }
                    println!("  Z is not homed: home it with the eddy probe now (`home z`).");
                }
                Some("abort") => {
                    m.eddy_probe_calibrate_abort();
                    println!(
                        "eddy-probe calibration aborted; Z is not homed (the jog budget is kept)"
                    );
                }
                Some("reset-jog") => {
                    let (d, u) = m.eddy_probe_jog_reset()?;
                    println!(
                        "WARNING: manual jog budget reset (it had gone down {d:.2} mm, up {u:.2} mm). zjog moves blind: only do this with the nozzle visibly clear of the bed and of the top of the Z axis."
                    );
                }
                _ => return Err("eddy-probe-calibrate start|accept|abort|reset-jog".into()),
            }
        }
        "zjog" => {
            let d: f64 = w.next().and_then(|v| v.parse().ok()).ok_or(
                "zjog <mm> (negative = down, at most 5 mm per jog; only during eddy-probe-calibrate)",
            )?;
            let r = m.eddy_probe_jog(d)?;
            println!("zjog {d:+}: {r}");
        }
        h if h.starts_with('g') || h.starts_with('m') || h.starts_with('n') => {
            if c.trim_start().to_ascii_uppercase().starts_with('G') {
                ensure_enabled(m)?;
            }
            if let Some(s) = it.run_line(m, c, 1)? {
                println!("{s}");
            }
        }
        other => {
            return Err(format!(
                "unknown command `{other}` (status, endstops, home, move, position, enable, disable, recover, shutdown, sleep, temps, heat, wait, fan, calibrate, eddy-probe, eddy-probe-calibrate, zjog, quit, or G-code)"
            )
            .into());
        }
    }
    Ok(false)
}

fn homed(h: [bool; 3]) -> String {
    let s: String = Axis::ALL
        .iter()
        .filter(|a| h[a.index()])
        .map(|a| a.name().to_uppercase())
        .collect();
    if s.is_empty() { "none".into() } else { s }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    fn parse(a: &[&str]) -> Result<super::Opts, String> {
        let v: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        super::parse(&v)
    }

    #[test]
    fn interactive_quit_asks_first() {
        use super::{QuitGate, is_release, quit_gate};
        let mut a = false;
        assert_eq!(quit_gate(&mut a, "status"), QuitGate::Run);
        assert_eq!(quit_gate(&mut a, "quit"), QuitGate::Ask);
        // Anything else cancels the confirmation.
        assert_eq!(quit_gate(&mut a, "zjog 1"), QuitGate::Run);
        assert_eq!(quit_gate(&mut a, "QUIT"), QuitGate::Ask);
        assert_eq!(quit_gate(&mut a, "exit"), QuitGate::Quit);
        assert!(is_release("disable") && is_release("M84") && is_release("shutdown"));
        assert!(!is_release("enable") && !is_release("home z"));
        // Line numbers, comments, leading zeros and checksums (review 8).
        assert!(is_release("N10 M84") && is_release("M84;comment"));
        assert!(is_release("M084") && is_release("M84*71") && is_release("n7 m18 x"));
        assert!(!is_release("M840") && !is_release("N10 M104 S0"));
    }

    #[test]
    fn session_line_reads_survive_bad_utf8_and_report_io_errors() {
        use super::read_session_line;
        // A Latin-1 "µ" is a bad command, not the end of the session.
        let mut r: &[u8] = b"zjog 0.1 \xb5m\nquit\n";
        let mut l = String::new();
        assert!(read_session_line(&mut r, &mut l).unwrap() > 0);
        assert!(l.starts_with("zjog 0.1 ") && l.ends_with('\n'));
        l.clear();
        assert!(read_session_line(&mut r, &mut l).unwrap() > 0 && l == "quit\n");
        l.clear();
        assert_eq!(read_session_line(&mut r, &mut l).unwrap(), 0); // EOF
        // A real I/O error (a hung-up terminal) comes back as Err.
        struct Broken;
        impl std::io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("EIO"))
            }
        }
        let mut b = std::io::BufReader::new(Broken);
        assert!(read_session_line(&mut b, &mut l).is_err());
    }

    #[test]
    fn bare_telemetry_never_takes_the_next_argument() {
        use kiseki_machine::telemetry::Listen;
        let o = parse(&["--config", "c.kdl", "print", "--telemetry", "job.gcode"]).unwrap();
        assert_eq!(o.telemetry, Some(Listen::default_unix()));
        assert_eq!(o.rest, ["print", "job.gcode"]);
        let o = parse(&["--config", "c.kdl", "--telemetry", "print", "job.gcode"]).unwrap();
        assert_eq!(o.telemetry, Some(Listen::default_unix()));
        assert_eq!(o.rest, ["print", "job.gcode"]);
        let o = parse(&["--config", "c", "--telemetry=/run/x.sock", "print", "f"]).unwrap();
        assert_eq!(o.telemetry, Some(Listen::Unix("/run/x.sock".into())));
        let o = parse(&["--config", "c", "--telemetry=127.0.0.1:7654", "print", "f"]).unwrap();
        assert!(matches!(o.telemetry, Some(Listen::Tcp(_))));
        let o = parse(&["--config", "c", "print", "f"]).unwrap();
        assert_eq!(o.telemetry, None);
    }

    #[test]
    fn print_without_a_file_is_an_error() {
        let e = parse(&["--config", "c", "--telemetry", "print"]).unwrap_err();
        assert!(e.contains("print needs FILE"), "{e}");
        assert!(parse(&["--config", "c", "print"]).is_err());
    }

    /// The signal path (`m.halt("signal")` from the handler thread) during
    /// the CLI's `enable` command: the settle wait ends on the halt's abort
    /// and the command fails at once, the machine Faulted with the
    /// signal's reason. Intended: before, a Ctrl-C during the settle was
    /// dropped by the next operation (the halt then waited for it); now
    /// a stop never sits out the settle time, here as in the daemon.
    #[test]
    fn a_signal_during_enable_ends_it() {
        use kiseki_machine::sim::{SimOptions, SimPrinter};
        use kiseki_machine::{Machine, MachineOptions, State};
        use std::time::Duration;
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let cfg = kiseki_machine::sim::with_model_calibration(
            kiseki_config::PrinterConfig::load(
                format!("{root}/configs/printers/ender3-skr-mini.kdl"),
                &kiseki_config::LoadOptions::default(),
            )
            .unwrap(),
        );
        let clk = kiseki_time::World::new(1);
        let so = SimOptions {
            clock: Some(clk.clone()),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        };
        let (_sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        let m = std::sync::Arc::new(Machine::start(cfg, links, MachineOptions::default()).unwrap());
        let m2 = m.clone();
        let j = clk
            .spawn("cli", move || {
                super::run_commands(&m2, &["enable; home".to_string()], None).is_err()
            })
            .unwrap();
        clk.sleep(Duration::from_millis(50));
        let t = clk.now();
        m.halt("signal");
        assert!(
            clk.elapsed(t) <= Duration::from_millis(25),
            "{:?}",
            clk.elapsed(t)
        );
        assert!(j.join().unwrap(), "the enable command did not fail");
        assert_eq!(m.state(), State::Faulted("signal".into()));
        assert_eq!(m.homed(), [false; 3]);
    }

    /// The CoreXY example on `--sim` (virtual time): the toolhead is found
    /// on the simulated CAN bus by its device id, then the machine homes.
    #[test]
    fn corexy_sim_smoke_with_can_discovery() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let args: Vec<String> = [
            "--config",
            &format!("{root}/configs/sim/corexy-4z-ebb36.kdl"),
            "--sim",
            "machine",
            "home; status",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        super::main(&args).unwrap();
    }

    /// A bad `--board-dir` is an error even though the board is found
    /// elsewhere; a shadowed board is a load warning (shown for every command).
    #[test]
    fn a_bad_board_dir_is_an_error() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let args: Vec<String> = [
            "--config",
            &format!("{root}/configs/printers/ender3-skr-mini.kdl"),
            "--board-dir",
            "/nonexistent-board-dir",
            "--sim",
            "config",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let e = super::main(&args).unwrap_err().to_string();
        assert!(e.contains("--board-dir /nonexistent-board-dir"), "{e}");
    }
}
