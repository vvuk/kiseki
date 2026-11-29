// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli bench stream`: measure the device's motion tick with motors
//! streaming, on a bench image (firmware feature `bench-stream`: driver
//! enables held inactive, no driver bus, no heaters or fans), over the
//! real link.
//!
//! ```text
//! kiseki-cli --serial PATH bench stream [--profile a|b|c|d|all] [--seconds N]
//!     [--config FILE] [--gcode FILE] [--motor M]
//! kiseki-cli --sim-bench bench stream ...     (simulated bench device, virtual time)
//! ```
//!
//! Profiles (each streams for `--seconds`, default 20):
//!
//! * `a`: one motor (`--motor`, default 0) at a slow constant 1000
//!   steps/s;
//! * `b`: every motor the config drives on device 0, replaying the
//!   segments the print-time queue sends for `--gcode` (default
//!   `printers/test-print.gcode`) with `--config` (default
//!   `printers/ender3-skr-mini.kdl`), recorded on a simulated printer in
//!   virtual time with this device's step limit;
//! * `c`: up to four motors at the step-rate limit (the device's
//!   `max_steps_per_tick` every tick), direction reversed every 20 ms;
//! * `d`: one motor (`--motor`, default the config's extruder index if
//!   the device has it, else 0) replaying the extruder's segments of the
//!   same recording (extrusion with retractions).
//!
//! The command refuses to run unless `kiseki/system/info` reports
//! `bench: true`. Statistics come from `kiseki/system/timing` (reset
//! before each profile, read after it); the host adds what it saw of the
//! queues (low-water mark of the device queue as the host counts it, the
//! longest gap between two Credits per motor) and any fault.

use kiseki_host::clock::ClockModel;
use kiseki_host::motion::{Mirror, decel_to_rest, segment_from_poly};
use kiseki_host::{Client, Event};
use kiseki_link::BlockingLink;
use kiseki_proto::*;
use std::collections::VecDeque;
use std::time::Duration;

type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// One position unit per microstep in the evaluator's fixed point.
const ONE: f64 = (1u64 << 55) as f64;

/// Options of `bench stream`.
#[derive(Debug, Clone)]
pub struct Opts {
    /// Profiles to run, in order.
    pub profiles: Vec<char>,
    /// Streaming time per profile.
    pub seconds: f64,
    /// Printer config for the recorded profiles.
    pub config: String,
    /// G-code for the recorded profiles.
    pub gcode: String,
    /// Boards directory for the config.
    pub boards: String,
    /// Motor for profiles a and d.
    pub motor: Option<u8>,
}

impl Opts {
    /// Parse `bench stream ...` (`args[0]` is `stream`).
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let usage = "usage: bench stream [--profile a|b|c|d|all] [--seconds N] [--config FILE] [--gcode FILE] [--boards DIR] [--motor M]";
        if args.first().map(String::as_str) != Some("stream") {
            return Err(usage.into());
        }
        let mut o = Opts {
            profiles: vec!['a', 'b', 'c', 'd'],
            seconds: 20.0,
            config: "printers/ender3-skr-mini.kdl".into(),
            gcode: "printers/test-print.gcode".into(),
            boards: "boards".into(),
            motor: None,
        };
        let mut it = args.iter().skip(1);
        while let Some(a) = it.next() {
            let mut val = || {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{a} needs a value"))
            };
            match a.as_str() {
                "--profile" => {
                    let v = val()?;
                    o.profiles = if v == "all" {
                        vec!['a', 'b', 'c', 'd']
                    } else {
                        v.split(',')
                            .map(|p| match p {
                                "a" | "b" | "c" | "d" => Ok(p.chars().next().unwrap_or('a')),
                                _ => Err(format!("unknown profile `{p}` ({usage})")),
                            })
                            .collect::<Result<_, _>>()?
                    };
                }
                "--seconds" => {
                    o.seconds = val()?
                        .parse()
                        .ok()
                        .filter(|s: &f64| s.is_finite() && *s > 0.0 && *s <= 3600.0)
                        .ok_or("--seconds: 0 < N <= 3600")?;
                }
                "--config" => o.config = val()?,
                "--gcode" => o.gcode = val()?,
                "--boards" => o.boards = val()?,
                "--motor" => o.motor = Some(val()?.parse().map_err(|_| "--motor: a number")?),
                _ => return Err(format!("unknown option `{a}` ({usage})")),
            }
        }
        Ok(o)
    }
}

/// One profile: segments per motor, streamed from a common start tick.
#[derive(Debug, Clone)]
pub struct Profile {
    /// Name for the report.
    pub name: String,
    /// (motor, segments; the last ends at rest).
    pub motors: Vec<(u8, Vec<WireSegment>)>,
}

/// Motion ticks per second.
fn hz(caps: &Capabilities) -> f64 {
    f64::from(caps.tick_rate_hz) / f64::from(caps.motion_tick_ticks.max(1))
}

/// Motors the device drives (not inert), in index order.
fn usable(caps: &Capabilities) -> Vec<u8> {
    (0..caps.motors)
        .filter(|m| *m >= 8 || caps.unavailable_motors & (1 << m) == 0)
        .collect()
}

/// Constant `v` microsteps per tick for `ticks`, in `chunk`-tick
/// segments (sign flipped every segment when `reverse`), then to rest.
fn constant(v: f64, ticks: u64, chunk: u32, reverse: bool) -> Vec<WireSegment> {
    let mut out = Vec::new();
    let mut left = ticks;
    let mut sign = 1.0;
    while left > 0 {
        let n = left.min(u64::from(chunk)) as u32;
        out.push(segment_from_poly(sign * v, 0.0, 0.0, n));
        left -= u64::from(n);
        if reverse {
            sign = -sign;
        }
    }
    // Back to rest from the last velocity (one segment, within the limit).
    let last = if reverse && out.len() % 2 == 0 { -v } else { v };
    out.push(decel_to_rest(last, chunk.max(100)));
    out
}

/// Profile a: one motor at 1000 steps/s.
pub fn profile_a(caps: &Capabilities, motor: u8, seconds: f64) -> Profile {
    let h = hz(caps);
    let v = 1000.0 / h;
    Profile {
        name: format!("a: motor {motor}, constant 1000 steps/s"),
        motors: vec![(motor, constant(v, (seconds * h) as u64, 20_000, false))],
    }
}

/// Profile c: up to four motors at the step limit, reversing every 20 ms.
pub fn profile_c(caps: &Capabilities, seconds: f64) -> Profile {
    let h = hz(caps);
    let v = f64::from(caps.max_steps_per_tick);
    let ticks = (seconds * h) as u64;
    let chunk = (0.02 * h).round().max(2.0) as u32;
    let motors: Vec<u8> = usable(caps).into_iter().take(4).collect();
    Profile {
        name: format!(
            "c: motors {motors:?} at the limit ({} steps/tick = {:.0} steps/s), reversing every {chunk} ticks",
            caps.max_steps_per_tick,
            v * h
        ),
        motors: motors
            .iter()
            .map(|m| (*m, constant(v, ticks, chunk, true)))
            .collect(),
    }
}

/// Segments a simulated printer's devices were sent while running a
/// print: per motor of device 0, every stream's segments in order.
#[derive(Debug, Clone, Default)]
pub struct Recording {
    /// Motor index -> segments.
    pub motors: Vec<(u8, Vec<WireSegment>)>,
    /// The config's extruder motor on device 0, if any.
    pub extruder: Option<u8>,
}

/// Run the first lines of `gcode` on a simulated `config` printer in
/// virtual time and record the segments device 0 is sent, until the
/// busiest motor has `seconds` of them or the file is done.
pub fn record(o: &Opts, caps: &Capabilities) -> Res<Recording> {
    use kiseki_config::{LoadOptions, PrinterConfig};
    use kiseki_machine::sim::{SimOptions, SimPrinter};
    use kiseki_machine::{Machine, MachineOptions};
    let cfg = kiseki_machine::sim::with_model_calibration(PrinterConfig::load(
        &o.config,
        &LoadOptions {
            board_dirs: vec![o.boards.clone().into()],
        },
    )?);
    let text = std::fs::read_to_string(&o.gcode).map_err(|e| format!("{}: {e}", o.gcode))?;
    let lines: Vec<&str> = text.lines().collect();
    let extruder = cfg
        .extruder
        .as_ref()
        .and_then(|e| cfg.steppers.get(e.stepper))
        .filter(|s| s.motor.device == 0)
        .map(|s| s.motor.index);
    let want = (o.seconds * hz(caps)) as u64;
    let mut n = 3000usize.min(lines.len());
    loop {
        let so = SimOptions {
            clock: Some(kiseki_time::World::new(1)),
            record_segments: true,
            max_steps_per_tick: Some(caps.max_steps_per_tick),
            ..SimOptions::default()
        };
        let (sim, links) = SimPrinter::spawn(&cfg, &so)?;
        let m = Machine::start(cfg.clone(), links, MachineOptions::default())
            .map_err(|e| e.to_string())?;
        m.enable().map_err(|e| e.to_string())?;
        let input = lines[..n].join("\n");
        let stats =
            kiseki_gcode::Interpreter::default().run_timed(&m, std::io::Cursor::new(input), |_| {});
        let _ = m.shutdown();
        drop(m);
        let log = sim.device(0).outputs().segment_log;
        sim.stop();
        if let Some(e) = stats.error {
            return Err(format!("recording {}: {e}", o.gcode).into());
        }
        let from = print_start(&log);
        let mut motors: Vec<(u8, Vec<WireSegment>)> = Vec::new();
        for &(motor, _, seg) in &log[from..] {
            match motors.iter_mut().find(|(m, _)| *m == motor) {
                Some((_, v)) => v.push(seg),
                None => motors.push((motor, vec![seg])),
            }
        }
        motors.sort_by_key(|(m, _)| *m);
        let busiest = motors
            .iter()
            .map(|(_, v)| v.iter().map(|s| u64::from(s.duration)).sum::<u64>())
            .max()
            .unwrap_or(0);
        if busiest >= want || n == lines.len() {
            return Ok(Recording { motors, extruder });
        }
        n = (n * 2).min(lines.len());
    }
}

/// Index in `log` of the longest queue run that starts every motor of
/// the log at once (the print-time queue starts all its streams
/// together; homing moves start only the axes they home): the print
/// proper. 0 if there is none.
fn print_start(log: &[(u8, bool, WireSegment)]) -> usize {
    let mut all: Vec<u8> = log.iter().map(|e| e.0).collect();
    all.sort_unstable();
    all.dedup();
    let k = all.len();
    let starts: Vec<usize> = (0..log.len()).filter(|&i| log[i].1).collect();
    let mut best = (0usize, 0usize);
    for (n, &i) in starts.iter().enumerate() {
        let w = log.get(i..i + k).unwrap_or(&[]);
        let mut ms: Vec<u8> = w.iter().filter(|e| e.1).map(|e| e.0).collect();
        ms.sort_unstable();
        if ms != all {
            continue;
        }
        // The run lasts until the next start after this group.
        let end = starts
            .get(n + k..)
            .and_then(|s| s.first())
            .copied()
            .unwrap_or(log.len());
        if end - i > best.1 {
            best = (i, end - i);
        }
    }
    best.0
}

/// The first `ticks` of `segs` (repeated if shorter), then to rest.
/// `None` when `segs` moves for no tick at all.
fn cut(segs: &[WireSegment], ticks: u64) -> Option<Vec<WireSegment>> {
    let total: u64 = segs.iter().map(|s| u64::from(s.duration)).sum();
    if total == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut have = 0u64;
    'outer: loop {
        for s in segs {
            if have >= ticks {
                break 'outer;
            }
            out.push(*s);
            have += u64::from(s.duration);
        }
    }
    // The velocity at the cut, from the last tick's delta.
    let mut mirror = Mirror::new(0);
    for s in &out {
        mirror.push(s).ok()?;
    }
    let end = mirror.total_ticks();
    let v = match (
        mirror.position_at(end),
        mirror.position_at(end.saturating_sub(1)),
    ) {
        (Some(a), Some(b)) => (a - b) as f64 / ONE,
        _ => 0.0,
    };
    if v.abs() > 1e-6 {
        out.push(decel_to_rest(v, 200));
    } else {
        out.push(WireSegment {
            duration: 10,
            d1: 0,
            d2: 0,
            d3: 0,
        });
    }
    Some(out)
}

/// Profile b: every recorded motor present on this device.
pub fn profile_b(rec: &Recording, caps: &Capabilities, seconds: f64) -> Profile {
    let ticks = (seconds * hz(caps)) as u64;
    let have = usable(caps);
    let motors: Vec<(u8, Vec<WireSegment>)> = rec
        .motors
        .iter()
        .filter(|(m, _)| have.contains(m))
        .filter_map(|(m, s)| cut(s, ticks).map(|s| (*m, s)))
        .collect();
    Profile {
        name: format!(
            "b: print mix, motors {:?} (recorded print segments)",
            motors.iter().map(|m| m.0).collect::<Vec<_>>()
        ),
        motors,
    }
}

/// Profile d: the recorded extruder motor's segments on `motor`.
pub fn profile_d(rec: &Recording, caps: &Capabilities, seconds: f64, motor: u8) -> Res<Profile> {
    let e = rec
        .extruder
        .ok_or("profile d: the config has no extruder")?;
    let segs = rec
        .motors
        .iter()
        .find(|(m, _)| *m == e)
        .map(|(_, s)| s.as_slice())
        .ok_or("profile d: the recording has no extruder segments")?;
    let s = cut(segs, (seconds * hz(caps)) as u64).ok_or("profile d: extruder never moved")?;
    Ok(Profile {
        name: format!("d: extruder only on motor {motor} (recorded extrusion and retractions)"),
        motors: vec![(motor, s)],
    })
}

/// What the host saw of one profile's streams.
#[derive(Debug, Clone, Default)]
pub struct HostView {
    /// Segments sent.
    pub sent: usize,
    /// Per motor: lowest number of segments queued on the device while
    /// more were left to send (host count: sent - completed).
    /// `None`: everything was queued before the stream started.
    pub low_water: Vec<(u8, Option<usize>)>,
    /// Per motor: longest time between two Credits (ms).
    pub credit_gap_ms: Vec<(u8, f64)>,
    /// A fault the device reported during the profile.
    pub fault: Option<Fault>,
    /// Final positions matched the host mirror (bit-exact).
    pub exact: bool,
}

struct Run {
    motor: u8,
    segs: Vec<WireSegment>,
    next: usize,
    last: u8,
    done: usize,
    low: usize,
    last_credit: Option<std::time::Instant>,
    gap: Duration,
    end: i128,
}

/// Stream `p` (all motors from one start tick, credit as granted).
pub fn stream<L: BlockingLink>(c: &mut Client<L>, caps: &Capabilities, p: &Profile) -> Res<HostView>
where
    L::Error: std::fmt::Debug,
{
    let clk = c.clock().clone();
    let mut m = ClockModel::new(caps.tick_rate_hz, &clk);
    for _ in 0..20 {
        let t0 = clk.now();
        let s = c.request::<GetClock>(&())?;
        m.add(t0, s.tick, clk.now());
    }
    let depth = usize::from(caps.queue_depth);
    let start = m.tick_in(Duration::from_millis(300));
    let mut runs = Vec::new();
    for (motor, segs) in &p.motors {
        c.enable_motor(*motor, true)?;
        let pos = c
            .request::<Position>(&GetPosition { motor: *motor })?
            .map_err(|e| format!("motor {motor}: {e:?}"))?
            .position;
        let mut mirror = Mirror::new(pos);
        for s in segs {
            mirror.push(s)?;
        }
        let first = *segs.first().ok_or("empty profile")?;
        let ack = c
            .request::<StartStream>(&StreamStart {
                motor: *motor,
                seq: 0,
                start,
                end: segs.len() == 1,
                segment: first,
            })?
            .map_err(|e| format!("motor {motor}: start refused: {e:?}"))?;
        runs.push(Run {
            motor: *motor,
            segs: segs.clone(),
            next: 1,
            last: ack.completed,
            done: 0,
            low: usize::MAX,
            last_credit: None,
            gap: Duration::ZERO,
            end: mirror.end_position(),
        });
    }
    let total_ticks = p
        .motors
        .iter()
        .map(|(_, s)| s.iter().map(|x| u64::from(x.duration)).sum::<u64>())
        .max()
        .unwrap_or(0);
    let begin = clk.now() + Duration::from_millis(300);
    let deadline = begin + Duration::from_secs_f64(total_ticks as f64 / hz(caps) + 3.0);
    let mut inflight: VecDeque<(u8, usize)> = VecDeque::new();
    let mut last_alive = clk.now();
    let mut view = HostView {
        sent: runs.len(),
        ..HostView::default()
    };
    let observe = |r: &mut Run, completed: u8| {
        let d = completed.wrapping_sub(r.last) as i8;
        if d > 0 {
            r.done += d as usize;
            r.last = completed;
        }
    };
    loop {
        for (i, r) in runs.iter_mut().enumerate() {
            while r.next < r.segs.len() && r.next - r.done < depth {
                let body = EnqueueSegment {
                    motor: r.motor,
                    seq: r.next as u8,
                    segment: r.segs[r.next],
                };
                let seq = if r.next + 1 == r.segs.len() {
                    c.send_request::<EnqueueEnd>(&body)?
                } else {
                    c.send_request::<Enqueue>(&body)?
                };
                inflight.push_back((seq, i));
                r.next += 1;
                view.sent += 1;
            }
        }
        if clk.elapsed(last_alive) >= kiseki_host::HOST_ALIVE_INTERVAL {
            c.send_request::<GetClock>(&())?;
            last_alive = clk.now();
        }
        c.pump(Duration::from_micros(500))?;
        let now = clk.now();
        for ev in c.drain_events() {
            match ev {
                Event::Fault(f) => view.fault = view.fault.or(Some(f)),
                Event::Credit(cr) => {
                    if let Some(r) = runs.iter_mut().find(|r| r.motor == cr.motor) {
                        observe(r, cr.completed);
                        if let Some(t) = r.last_credit {
                            r.gap = r.gap.max(now.saturating_duration_since(t));
                        }
                        r.last_credit = Some(now);
                    }
                }
                Event::Response { key, seq, body, .. }
                    if key_matches(&key, Enqueue::RESP_ID)
                        || key_matches(&key, EnqueueEnd::RESP_ID) =>
                {
                    let VarSeq::Seq1(s) = seq else { continue };
                    let Some(pos) = inflight.iter().position(|x| x.0 == s) else {
                        continue;
                    };
                    let Some((_, i)) = inflight.remove(pos) else {
                        continue;
                    };
                    let res: EnqueueResult =
                        decode(&body).map_err(|_| "bad enqueue reply".to_string())?;
                    match res {
                        Ok(a) => observe(&mut runs[i], a.completed),
                        Err(e) => {
                            if view.fault.is_none() {
                                return Err(format!(
                                    "motor {}: segment refused: {e:?}",
                                    runs[i].motor
                                )
                                .into());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if now >= begin {
            for r in runs.iter_mut() {
                if r.next < r.segs.len() {
                    r.low = r.low.min(r.next.saturating_sub(r.done));
                }
            }
        }
        if view.fault.is_some() {
            break;
        }
        if runs.iter().all(|r| r.done >= r.segs.len()) {
            break;
        }
        if now >= deadline {
            // The last Credit may be lost: ask the device.
            let mut moving = false;
            for r in &runs {
                let p = c
                    .request::<Position>(&GetPosition { motor: r.motor })?
                    .map_err(|e| format!("{e:?}"))?;
                moving |= p.moving;
            }
            if moving || runs.iter().any(|r| r.next < r.segs.len()) {
                return Err("bench stream: the device did not finish in time".into());
            }
            break;
        }
    }
    // Faults that arrived with the last replies.
    c.pump(Duration::from_millis(20))?;
    for ev in c.drain_events() {
        if let Event::Fault(f) = ev {
            view.fault = view.fault.or(Some(f));
        }
    }
    view.exact = view.fault.is_none();
    for r in &runs {
        let p = c
            .request::<Position>(&GetPosition { motor: r.motor })?
            .map_err(|e| format!("{e:?}"))?;
        if view.fault.is_none() && (p.moving || p.position != r.end) {
            view.exact = false;
        }
        view.low_water
            .push((r.motor, (r.low != usize::MAX).then_some(r.low)));
        view.credit_gap_ms
            .push((r.motor, r.gap.as_secs_f64() * 1e3));
        c.enable_motor(r.motor, false)?;
    }
    Ok(view)
}

/// Names of the chores and sites in [`TickTiming`] order.
const CHORES: [&str; TIMING_CHORES] = [
    "thermal",
    "credits",
    "host-watch",
    "sensors",
    "probe-flush",
    "board",
];
const SITES: [&str; TIMING_SITES] = [
    "unmarked",
    "usb-handle",
    "can-handle",
    "driver-bus",
    "socket-bus",
    "probe",
    "supervisor",
    "log",
    "link-work",
    "other",
];

/// The report table of one profile.
pub fn report(
    p: &Profile,
    caps: &Capabilities,
    t: &TickTiming,
    overruns0: u32,
    v: &HostView,
) -> String {
    use std::fmt::Write;
    let us = |ticks: u32| f64::from(ticks) * 1e6 / f64::from(caps.tick_rate_hz.max(1));
    let mut s = String::new();
    let _ = writeln!(s, "profile {}", p.name);
    let _ = writeln!(
        s,
        "  {} motion ticks measured, {} segments sent; device ticks (us), period {} ({:.1} us)",
        t.ticks,
        v.sent,
        t.period,
        us(t.period)
    );
    let _ = writeln!(s, "  {:<22} {:>14} {:>14}", "", "max", "typical");
    let mut row = |name: &str, max: u32, typ: u32| {
        let _ = writeln!(
            s,
            "  {name:<22} {:>6} ({:>5.1}) {:>6} ({:>5.1})",
            max,
            us(max),
            typ,
            us(typ)
        );
    };
    row("tick (whole body)", t.tick_max, t.tick_typical);
    row("fast path", t.fast_max, t.fast_typical);
    for (i, n) in CHORES.iter().enumerate() {
        row(&format!("chore {n}"), t.chore_max[i], t.chore_typical[i]);
    }
    let _ = writeln!(
        s,
        "  entry lateness max {} ({:.1} us), site {}",
        t.late_max,
        us(t.late_max),
        SITES.get(usize::from(t.late_site)).unwrap_or(&"?")
    );
    let holds: Vec<String> = SITES
        .iter()
        .zip(t.holds)
        .filter(|(_, h)| *h > 0)
        .map(|(n, h)| format!("{n} {h}"))
        .collect();
    let _ = writeln!(s, "  lock holds max: {}", holds.join(", "));
    let _ = writeln!(
        s,
        "  overrunning ticks while moving: {} (since boot {}), guard tripped: {}",
        t.overruns.saturating_sub(overruns0),
        t.overruns,
        t.tripped
    );
    let lw: Vec<String> = v
        .low_water
        .iter()
        .map(|(m, n)| match n {
            Some(n) => format!("m{m} {n}/{}", caps.queue_depth),
            None => format!("m{m} all queued before the start"),
        })
        .collect();
    let _ = writeln!(s, "  queue low-water (host count): {}", lw.join(", "));
    let cg: Vec<String> = v
        .credit_gap_ms
        .iter()
        .map(|(m, g)| format!("m{m} {g:.1}"))
        .collect();
    let _ = writeln!(s, "  longest credit gap (ms): {}", cg.join(", "));
    let _ = writeln!(
        s,
        "  fault: {}; final positions {}",
        v.fault.map_or("none".to_string(), |f| format!("{f:?}")),
        if v.exact {
            "bit-exact"
        } else {
            "NOT checked or mismatched"
        }
    );
    s
}

/// Read both pages of `kiseki/system/timing`; `reset` starts a new
/// window after the reading.
pub fn timing<L: BlockingLink>(c: &mut Client<L>, reset: bool) -> Res<TickTiming>
where
    L::Error: std::fmt::Debug,
{
    let mut t = TickTiming::default();
    for page in 0..2 {
        let p = c
            .request::<TimingEp>(&TimingReq {
                page,
                reset: reset && page == 1,
            })?
            .map_err(|e| format!("timing: {e:?}"))?;
        t.apply(&p);
    }
    Ok(t)
}

/// Refuse unless the device is a bench image.
pub fn require_bench<L: BlockingLink>(c: &mut Client<L>) -> Res
where
    L::Error: std::fmt::Debug,
{
    match c.request::<SystemInfoEp>(&()) {
        Ok(i) if i.bench => Ok(()),
        Ok(_) => Err(
            "refused: not a bench image (kiseki/system/info bench = false); \
             build the firmware with `--features bench-stream` (fw/README.md)"
                .into(),
        ),
        Err(e) => Err(format!(
            "refused: system info unavailable ({e}); a bench image reports bench = true"
        )
        .into()),
    }
}

/// `bench stream`: every chosen profile, a table each. Returns the
/// reports (also printed).
pub fn main<L: BlockingLink>(c: &mut Client<L>, caps: &Capabilities, o: &Opts) -> Res<Vec<String>>
where
    L::Error: std::fmt::Debug,
{
    require_bench(c)?;
    let needs_rec = o.profiles.iter().any(|p| matches!(p, 'b' | 'd'));
    let rec = if needs_rec {
        eprintln!("recording {} on a simulated {} ...", o.gcode, o.config);
        Some(record(o, caps)?)
    } else {
        None
    };
    let mut out = Vec::new();
    for &p in &o.profiles {
        let prof = match (p, &rec) {
            ('a', _) => profile_a(caps, o.motor.unwrap_or(0), o.seconds),
            ('c', _) => profile_c(caps, o.seconds),
            ('b', Some(r)) => profile_b(r, caps, o.seconds),
            ('d', Some(r)) => {
                let motor = o.motor.unwrap_or_else(|| {
                    r.extruder.filter(|e| usable(caps).contains(e)).unwrap_or(0)
                });
                profile_d(r, caps, o.seconds, motor)?
            }
            _ => continue,
        };
        if prof.motors.is_empty() {
            return Err(format!("profile {}: no motor of this device in it", prof.name).into());
        }
        let t0 = timing(c, true)?;
        let view = stream(c, caps, &prof)?;
        let t = timing(c, false)?;
        let r = report(&prof, caps, &t, t0.overruns, &view);
        println!("{r}");
        out.push(r);
        if let Some(f) = view.fault {
            eprintln!("profile {p} ended by a fault: {f:?}; clearing it");
            let _ = c.clear_fault();
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use kiseki_link::canlink::CanLink;
    use kiseki_link::vlink::{VirtualCan, can_pair};
    use kiseki_sim::{SimConfig, SimHandle, SimThermalSpec, spawn_virtual};

    fn setup(bench: bool) -> (Client<CanLink<VirtualCan>>, SimHandle) {
        let clock = kiseki_time::World::new(3);
        let (h, d) = can_pair(&clock, 5);
        let sim = spawn_virtual(
            CanLink::with_clock(d, 0x101, 0x100, clock.clone()),
            SimConfig {
                bench,
                resources: kiseki_sim::SimResources {
                    motors: (0..4).map(|m| Some((0, m))).collect(),
                    ..kiseki_sim::SimResources::default()
                },
                // A fan the bench image must hide.
                thermal: SimThermalSpec {
                    fans: vec![vec![]],
                    ..SimThermalSpec::default()
                },
                ..SimConfig::default()
            },
        );
        (
            Client::new(CanLink::with_clock(h, 0x100, 0x101, clock)),
            sim,
        )
    }

    fn opts(p: &str) -> Opts {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut o = Opts::parse(&[
            "stream".into(),
            "--profile".into(),
            p.into(),
            "--seconds".into(),
            "0.5".into(),
        ])
        .unwrap();
        o.config = format!("{root}/printers/ender3-skr-mini.kdl");
        o.gcode = format!("{root}/printers/test-print.gcode");
        o.boards = format!("{root}/boards");
        o
    }

    #[test]
    fn normal_image_is_refused() {
        let (mut c, sim) = setup(false);
        let caps = c.identify().unwrap().caps;
        let e = main(&mut c, &caps, &opts("a")).unwrap_err().to_string();
        assert!(e.contains("not a bench image"), "{e}");
        drop(c);
        sim.stop().unwrap();
    }

    #[test]
    fn bench_image_enables_nothing_and_has_no_heaters() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        assert!(c.request::<SystemInfoEp>(&()).unwrap().bench);
        // Enables are accepted (the stream gate) but never reach a pin.
        for m in 0..caps.motors {
            c.enable_motor(m, true).unwrap();
        }
        assert!(sim.outputs().ever_enabled.iter().all(|e| !*e));
        // No driver bus, no heaters, no fans.
        assert_eq!(c.driver_info(0).ok().flatten(), None);
        let ti = c.request::<ThermalInfoEp>(&()).unwrap();
        assert_eq!((ti.heaters, ti.fans), (0, 0));
        drop(c);
        sim.stop().unwrap();
    }

    #[test]
    fn profiles_a_and_c_stream_on_the_simulated_bench() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let r = main(&mut c, &caps, &opts("a,c")).unwrap();
        assert_eq!(r.len(), 2);
        for t in &r {
            assert!(t.contains("fault: none; final positions bit-exact"), "{t}");
        }
        assert!(sim.outputs().ever_enabled.iter().all(|e| !*e));
        assert!(sim.outputs().steps.iter().any(|s| *s != 0));
        drop(c);
        sim.stop().unwrap();
    }

    #[test]
    fn recorded_profiles_b_and_d_stream_on_the_simulated_bench() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let r = main(&mut c, &caps, &opts("b,d")).unwrap();
        assert_eq!(r.len(), 2);
        for t in &r {
            assert!(t.contains("fault: none; final positions bit-exact"), "{t}");
        }
        drop(c);
        sim.stop().unwrap();
    }
}
