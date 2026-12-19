// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-device tick-bench`: measure the device's motion tick with motors
//! streaming, on a bench image (firmware feature `bench-stream`: driver
//! enables held inactive, no driver bus, no heaters or PWM outputs), over the
//! real link.
//!
//! ```text
//! ks-device --serial PATH tick-bench [--profile a|b|c|d|s|all] [--seconds N]
//!     [--config FILE] [--gcode FILE] [--motor M] [--steps N] [--from N]
//!     [--series NAME]... [--repeat K]
//! ks-device --sim tick-bench ...          (simulated bench device, virtual time)
//! ```
//!
//! Profiles (each streams for `--seconds`, default 20):
//!
//! * `a`: one motor (`--motor`, default 0) at a slow constant 1000
//!   steps/s;
//! * `b`: every motor the config drives on device 0, replaying the
//!   segments the print-time queue sends for `--gcode` with `--config`
//!   (both required, no default; so are they for `d` and `all`; `a`, `c`
//!   and `s` need neither), recorded on a simulated printer in
//!   virtual time with this device's step limit and motion tick rate (so
//!   the replay is the recorded motion in steps per second on any tick
//!   rate);
//! * `c`: up to four motors at the step-rate limit (the device's
//!   `max_steps_per_tick` every tick, or `--steps N` below it), direction
//!   reversed every 20 ms;
//! * `s`: sweep ([`sweep`]): five series at 1 (or `--from N`), 2, ...
//!   steps per tick up to the device's limit, `--seconds` each: steady
//!   stepping (every tick exactly N steps, no reversal, a segment start
//!   every second) on 1, 2, 3 and 4 motors, then profile c (4 motors
//!   reversing together every 20 ms). A verdict per run ([`verdict`]: no
//!   fault, bit-exact, no lost tick, guard not tripped, typical tick within
//!   7/8 of the period; the longest tick and the count of ticks over the
//!   period are reported, not judged); a failed count is run once more, a
//!   second failure ends its series once two step counts have been run (a
//!   slope needs two). The last lines are a table with every run's numbers
//!   (the refit of the UNVALIDATED burst cost model, hardware test #73) and,
//!   per series, the highest CLEAN pass (every run at that count and below
//!   passed first time) and, separately, the counts that passed only on
//!   retry (they failed first: intermittent, never reported as a clean
//!   pass). With a bench image built with `--set steps-per-tick-limit=25` it
//!   measures the real limit. `--series NAME` (repeatable:
//!   `steady1`, `steady2`, `steady3`, `steady4`, `rev4`; default all) runs
//!   only the named series, and `--from N` applies to each of them. A
//!   run fails (K-702) when, during it, a precise-dma image's late,
//!   not-placed, dropped, desync or gate-trip counters, or a burst
//!   image's catch-up counter, go up (the table's `late-steps` column;
//!   `entry-late` is the tick entry lateness). A `Shutdown` fault (the
//!   overrun guard's `TickOverrun`, a step ring overflow) cannot be
//!   cleared over the link: the sweep stops there and prints the series
//!   not run and the exact command that continues with them after a
//!   reset; any other failure is cleared and the sweep goes on;
//! * `d`: one motor (`--motor`, default the config's extruder index if
//!   the device has it, else 0) replaying the extruder's segments of the
//!   same recording (extrusion with retractions).
//!
//! `--repeat K` (1..=100, default 1) runs the chosen profiles (a sweep
//! included) K times in a row, each with a fresh common start tick, so its
//! phase against the device's motion tick differs from run to run
//! (hardware tests #188, #189: profile c and the `rev4` series repeated).
//!
//! Two independent guards before anything streams: `kiseki/system/info`
//! must report `bench: true`, and for every motor of the device
//! `kiseki/driver/info` must answer `NoBus` (no driver bus, so nothing
//! configured) and `kiseki/motor/position` must report it neither
//! enabled nor moving ([`require_idle_unconfigured`]). A normal image has
//! a driver bus on the SKR's motors and is refused by the second guard
//! even if the first were bypassed.
//!
//! Statistics come from `kiseki/system/timing`, sampled during the
//! streaming window only (opened after every stream is established,
//! closed before the motors come to rest; each sample starts a new
//! device window): max columns are the largest maximum of any sample,
//! typical columns the min / median / max over the samples of the
//! device's running mean. The host adds what it saw of the queues
//! (low-water mark of the device queue as the host counts it, the
//! longest gap between two Credits per motor) and any fault.
//!
//! On every exit (a profile's end, an error, Ctrl-C) the command sends
//! `kiseki/system/halt` and disables every motor of the device, best
//! effort, so the device is left stopped.

use kiseki_host::clock::ClockModel;
use kiseki_host::inflight::InFlight;
use kiseki_host::motion::{Mirror, decel_to_rest, segment_from_poly};
use kiseki_host::{Client, Event};
use kiseki_link::BlockingLink;
use kiseki_proto::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set by the Ctrl-C handler (`main`): the stream loop stops at once.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// One position unit per microstep in the evaluator's fixed point.
const ONE: f64 = (1u64 << 55) as f64;

/// Options of `tick-bench`.
#[derive(Debug, Clone)]
pub struct Opts {
    /// Profiles to run, in order.
    pub profiles: Vec<char>,
    /// Streaming time per profile.
    pub seconds: f64,
    /// Printer config for the recorded profiles (`--config`; empty when
    /// not given, which [`Opts::parse`] refuses if a recorded profile runs).
    pub config: String,
    /// G-code for the recorded profiles (`--gcode`; empty as `config`).
    pub gcode: String,
    /// `--board-dir` directories for the config.
    pub board_dirs: Vec<std::path::PathBuf>,
    /// `--include-dir` directories for the config.
    pub include_dirs: Vec<std::path::PathBuf>,
    /// Motor for profiles a and d.
    pub motor: Option<u8>,
    /// Send a whole addressable LED frame (the device's `max_bytes`) this
    /// often while streaming (`--leds MS`; hardware test #183).
    pub leds: Option<Duration>,
    /// Profile c at this many steps per tick instead of the device's
    /// limit (`--steps N`, 1..=limit).
    pub steps: Option<u8>,
    /// First step count of the sweep (`--from N`, default 1), in every
    /// series run.
    pub from: u8,
    /// Sweep series to run (`--series NAME`, repeatable; [`Series::name`]);
    /// empty: all.
    pub series: Vec<String>,
    /// Run the chosen profiles this many times (`--repeat K`, 1..=100).
    pub repeat: u32,
}

impl Opts {
    /// Parse the options of `tick-bench` (`args` are the words after it).
    #[cfg(test)]
    pub fn parse(args: &[String]) -> Result<Self, String> {
        use clap::Parser;
        #[derive(Parser)]
        #[command(name = "tick-bench", no_binary_name = true)]
        struct P {
            #[command(flatten)]
            a: crate::cli::BenchArgs,
        }
        let p = P::try_parse_from(args).map_err(|e| e.to_string())?;
        Self::from_args_with(&p.a, &|f| {
            kiseki_config::lookup::find_config(f, &|_| None, &|_| false).map(|c| c.path)
        })
    }

    /// The options of `tick-bench` from its parsed command line, with the
    /// defaults and the cross-option checks.
    pub fn from_args(a: &crate::cli::BenchArgs) -> Result<Self, String> {
        Self::from_args_with(a, &|flag| {
            let c = kiseki_config::lookup::find_config_in_process(flag)?;
            if let Some(note) = c.note() {
                kiseki_term::errln!("{note}");
            }
            Ok(c.path)
        })
    }

    /// [`from_args`](Self::from_args) with the config lookup passed in: it
    /// runs only when a recorded profile needs a config.
    pub fn from_args_with(
        a: &crate::cli::BenchArgs,
        find: &dyn Fn(Option<&std::path::Path>) -> Result<std::path::PathBuf, String>,
    ) -> Result<Self, String> {
        let mut series = Vec::new();
        for v in &a.series {
            if !series.contains(v) {
                series.push(v.clone());
            }
        }
        let o = Opts {
            profiles: a
                .profile
                .clone()
                .map_or_else(|| vec!['a', 'b', 'c', 'd'], |p| p.0),
            seconds: a.seconds.unwrap_or(20.0),
            config: a.config.clone().unwrap_or_default(),
            gcode: a.gcode.clone().unwrap_or_default(),
            board_dirs: a.board_dir.clone(),
            include_dirs: a.include_dir.clone(),
            motor: a.motor,
            leds: a.leds.map(Duration::from_millis),
            steps: a.steps,
            from: a.from.unwrap_or(1),
            series,
            repeat: a.repeat.unwrap_or(1),
        };
        // The recorded profiles (b, d, so also `all`) replay a print: no
        // default file; refused before anything is sent to the device.
        let mut o = o;
        if o.profiles.iter().any(|p| matches!(p, 'b' | 'd')) {
            if o.gcode.is_empty() {
                return Err(
                    "the recorded profiles (b, d, all) need --gcode (profiles a, c and s need neither)"
                        .into(),
                );
            }
            let flag = (!o.config.is_empty()).then(|| std::path::Path::new(&o.config));
            let path = find(flag)?;
            o.config = path.display().to_string();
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

/// Profile c: up to four motors at `steps` per tick (`None`: the step
/// limit), reversing every 20 ms.
pub fn profile_c(caps: &Capabilities, seconds: f64, steps: Option<u8>) -> Profile {
    let n = steps.unwrap_or(caps.max_steps_per_tick);
    constant_profile(caps, seconds, 4, n, true)
}

/// Up to `motors` motors at exactly `n` steps per tick: reversing together
/// every 20 ms (`reverse`, profile c), or steady (one direction, a segment
/// every second, as profile a).
pub fn constant_profile(
    caps: &Capabilities,
    seconds: f64,
    motors: usize,
    n: u8,
    reverse: bool,
) -> Profile {
    let h = hz(caps);
    let v = f64::from(n);
    let ticks = (seconds * h) as u64;
    let chunk = if reverse {
        (0.02 * h).round().max(2.0) as u32
    } else {
        h.round().max(2.0) as u32
    };
    let motors: Vec<u8> = usable(caps).into_iter().take(motors).collect();
    let name = if reverse {
        format!(
            "c: motors {motors:?} at {n} steps/tick = {:.0} steps/s (device limit {}), reversing every {chunk} ticks",
            v * h,
            caps.max_steps_per_tick
        )
    } else {
        format!(
            "steady: motors {motors:?} at {n} steps/tick = {:.0} steps/s (device limit {}), one direction",
            v * h,
            caps.max_steps_per_tick
        )
    };
    Profile {
        name,
        motors: motors
            .iter()
            .map(|m| (*m, constant(v, ticks, chunk, reverse)))
            .collect(),
    }
}

/// The simulator's clock (`kiseki_sim::SimConfig::tick_rate_hz`).
const SIM_TICK_HZ: f64 = 10_000_000.0;

/// Device ticks per motion tick on the simulator's clock for the
/// device's motion tick rate: the recording runs at the rate it is
/// replayed at, so a segment of `n` motion ticks is the same motion (in
/// steps per second) on the bench device as in the recording, whatever
/// its rate (10 kHz G0 burst, 20 kHz H723, 5 kHz G0 timed; before this, the recording
/// always ran at 20 kHz and a slower device replayed it slower).
fn sim_motion_tick_ticks(caps: &Capabilities) -> u32 {
    (SIM_TICK_HZ / hz(caps))
        .round()
        .clamp(1.0, f64::from(u32::MAX)) as u32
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
        &LoadOptions::for_program(o.board_dirs.clone(), o.include_dirs.clone()),
    )?);
    let text = std::fs::read_to_string(&o.gcode).map_err(|e| format!("{}: {e}", o.gcode))?;
    let lines: Vec<&str> = text.lines().collect();
    let extruder = cfg
        .extruder()
        .and_then(|e| e.steppers.first())
        .and_then(|&i| cfg.steppers.get(i))
        .filter(|s| s.motor.device == 0)
        .map(|s| s.motor.index);
    let want = (o.seconds * hz(caps)) as u64;
    let mut n = 3000usize.min(lines.len());
    loop {
        let so = SimOptions {
            clock: Some(kiseki_time::World::new(1)),
            record_segments: true,
            max_steps_per_tick: Some(caps.max_steps_per_tick),
            motion_tick_ticks: Some(sim_motion_tick_ticks(caps)),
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
    /// Enqueue requests whose reply never came (passed over by a later
    /// reply; [`InFlight::lost`]).
    pub lost_replies: u64,
    /// Final positions matched the host mirror (bit-exact).
    pub exact: bool,
    /// `kiseki/system/timing` samples taken in the streaming window (each
    /// covers the time since the previous one).
    pub samples: Vec<TickTiming>,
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

/// Stream `p` (all motors from one start tick, credit as granted),
/// sampling `kiseki/system/timing` in the streaming window. `stop`:
/// polled every loop; true ends the stream with an error (Ctrl-C).
pub fn stream<L: BlockingLink>(
    c: &mut Client<L>,
    caps: &Capabilities,
    p: &Profile,
    stop: &dyn Fn() -> bool,
    leds: Option<Duration>,
) -> Res<HostView>
where
    L::Error: std::fmt::Debug,
{
    let clk = c.clock().clone();
    // Continuous LED frames (#183): the device's whole buffer, changing
    // every frame.
    let led_bytes = match leds {
        Some(_) => {
            let i = c.led_info()?;
            if i.chains == 0 {
                return Err("tick-bench --leds: the device drives no LED chain".into());
            }
            usize::from(i.max_bytes)
        }
        None => 0,
    };
    let (mut led_last, mut led_n) = (clk.now(), 0u8);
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
    let secs = total_ticks as f64 / hz(caps);
    let deadline = begin + Duration::from_secs_f64(secs + 3.0);
    // The statistics window: from shortly after every stream runs to
    // shortly before the last segments (the stop ramp) begin. The
    // shortest segments' end is ignored: the margin is a quarter of the
    // run at most 0.5 s on each side.
    let margin = (secs / 4.0).min(0.5);
    let win_open = begin + Duration::from_secs_f64(margin);
    let win_close = begin + Duration::from_secs_f64((secs - margin).max(margin));
    let period = Duration::from_secs_f64(((secs - 2.0 * margin) / 4.0).clamp(0.01, 1.0));
    let mut next_sample: Option<std::time::Instant> = None;
    let mut win_done = false;
    // Matched in order (`kiseki_host::inflight`): a reply lost on the way
    // never hands a later reply to the wrong motor.
    let mut inflight: InFlight<usize> = InFlight::new();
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
            while r.next < r.segs.len() && r.next - r.done < depth && inflight.has_room() {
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
                inflight.push(seq, i);
                r.next += 1;
                view.sent += 1;
            }
        }
        if clk.elapsed(last_alive) >= kiseki_host::HOST_ALIVE_INTERVAL {
            c.send_alive()?;
            last_alive = clk.now();
        }
        if let Some(every) = leds
            && clk.elapsed(led_last) >= every
        {
            led_n = led_n.wrapping_add(1);
            let f: Vec<u8> = (0..led_bytes).map(|k| (k as u8) ^ led_n).collect();
            c.led_frame(0, &f)?;
            led_last = clk.now();
        }
        if stop() {
            return Err("tick-bench: interrupted".into());
        }
        c.pump(Duration::from_micros(500))?;
        let now = clk.now();
        if !win_done && now >= win_open {
            match next_sample {
                // Open: start a fresh device window.
                None => {
                    timing(c, true)?;
                    next_sample = Some(now + period);
                }
                Some(t) if now >= t || now >= win_close => {
                    view.samples.push(timing(c, true)?);
                    next_sample = Some(now + period);
                    win_done = now >= win_close;
                }
                Some(_) => {}
            }
        }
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
                    if key == Enqueue::RESP_ID || key == EnqueueEnd::RESP_ID =>
                {
                    let VarSeq::Seq1(s) = seq else { continue };
                    let Some(i) = inflight.answer(s) else {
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
                // An error reply to an enqueue (`DeserFailed`, ...): the
                // segment was not queued, and the next one would be refused
                // as a SequenceGap. Stop (the caller halts the device).
                Event::Response { key, seq, body, .. } if key == ERROR_KEY => {
                    let VarSeq::Seq1(s) = seq else { continue };
                    let Some(i) = inflight.answer(s) else {
                        continue;
                    };
                    let e: Result<WireError, _> = decode(&body);
                    return Err(format!(
                        "motor {}: segment refused with a wire error: {e:?}",
                        runs[i].motor
                    )
                    .into());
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
                return Err("tick-bench: the device did not finish in time".into());
            }
            break;
        }
    }
    // Faults and replies that arrived last.
    c.pump(Duration::from_millis(20))?;
    for ev in c.drain_events() {
        match ev {
            Event::Fault(f) => view.fault = view.fault.or(Some(f)),
            Event::Response {
                key,
                seq: VarSeq::Seq1(s),
                ..
            } if key == Enqueue::RESP_ID || key == EnqueueEnd::RESP_ID => {
                let _ = inflight.answer(s);
            }
            _ => {}
        }
    }
    view.lost_replies = inflight.lost() + inflight.len() as u64;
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

/// Minimum, median and maximum of `v` (zeros when empty).
fn spread(mut v: Vec<u32>) -> (u32, u32, u32) {
    v.sort_unstable();
    match (v.first(), v.get(v.len() / 2), v.last()) {
        (Some(a), Some(m), Some(b)) => (*a, *m, *b),
        _ => (0, 0, 0),
    }
}

/// Second guard, independent of `SystemInfo::bench`: every motor of the
/// device has no driver bus (`kiseki/driver/info` answers `NoBus`, so no
/// driver can be configured) and is neither enabled nor moving
/// (`kiseki/motor/position`). Refuses otherwise.
pub fn require_idle_unconfigured<L: BlockingLink>(c: &mut Client<L>, caps: &Capabilities) -> Res
where
    L::Error: std::fmt::Debug,
{
    for m in usable(caps) {
        match c.driver_info(m) {
            Ok(None) => {}
            Ok(Some(i)) => {
                return Err(format!(
                    "refused: motor {m} has a driver bus ({:?} at address {}, configured: {}); \
                     a bench image has none",
                    i.kind, i.address, i.configured
                )
                .into());
            }
            Err(e) => return Err(format!("refused: motor {m}: driver info: {e}").into()),
        }
        let p = c
            .request::<Position>(&GetPosition { motor: m })?
            .map_err(|e| format!("refused: motor {m}: position: {e:?}"))?;
        if p.enabled || p.moving {
            return Err(format!(
                "refused: motor {m} is {} before the tick-bench",
                if p.moving { "moving" } else { "enabled" }
            )
            .into());
        }
    }
    Ok(())
}

/// Leave the device stopped: halt, then disable every motor (best effort;
/// errors are only printed).
pub fn leave_stopped<L: BlockingLink>(c: &mut Client<L>, caps: &Capabilities)
where
    L::Error: std::fmt::Debug,
{
    if let Err(e) = c.halt() {
        kiseki_term::errln!("bench: halt failed: {e}");
    }
    for m in usable(caps) {
        if let Err(e) = c.enable_motor(m, false) {
            kiseki_term::errln!("bench: disabling motor {m} failed: {e}");
        }
    }
}

/// Names of the chores and sites in [`TickTiming`] order.
const CHORES: [&str; TIMING_CHORES] = [
    "thermal",
    "credits",
    "host-watch",
    "sensors",
    "eddy-probe-flush",
    "board",
];
const SITES: [&str; TIMING_SITES] = [
    "unmarked",
    "usb-handle",
    "can-handle",
    "driver-bus",
    "socket-bus",
    "eddy-probe",
    "supervisor",
    "log",
    "link-work",
    "other",
];

/// The report table of one profile. `t0`/`t1`: readings before and
/// after the profile (overrun counters only); the costs come from the
/// window samples in `v`.
pub fn report(
    p: &Profile,
    caps: &Capabilities,
    t0: &TickTiming,
    t1: &TickTiming,
    v: &HostView,
) -> String {
    use std::fmt::Write;
    let us = |ticks: u32| f64::from(ticks) * 1e6 / f64::from(caps.tick_rate_hz.max(1));
    let sm = &v.samples;
    let max = |f: &dyn Fn(&TickTiming) -> u32| sm.iter().map(f).max().unwrap_or(0);
    let typ = |f: &dyn Fn(&TickTiming) -> u32| spread(sm.iter().map(f).collect());
    let ticks: u64 = sm.iter().map(|t| u64::from(t.ticks)).sum();
    let mut s = String::new();
    let _ = writeln!(s, "profile {}", p.name);
    let _ = writeln!(
        s,
        "  streaming window: {} samples, {ticks} motion ticks; {} segments sent; device ticks (us), period {} ({:.1} us)",
        sm.len(),
        v.sent,
        caps.motion_tick_ticks,
        us(caps.motion_tick_ticks)
    );
    let _ = writeln!(
        s,
        "  {:<22} {:>14}   typical (running mean) min / median / max",
        "", "max"
    );
    let mut row = |name: &str, mx: u32, (a, m, b): (u32, u32, u32)| {
        let _ = writeln!(
            s,
            "  {name:<22} {:>6} ({:>5.1})   {a} / {m} / {b} ({:.1} / {:.1} / {:.1})",
            mx,
            us(mx),
            us(a),
            us(m),
            us(b)
        );
    };
    row(
        "tick (whole body)",
        max(&|t| t.tick_max),
        typ(&|t| t.tick_typical),
    );
    row("fast path", max(&|t| t.fast_max), typ(&|t| t.fast_typical));
    row(
        "  segment-start ticks",
        max(&|t| t.start_fast_max),
        typ(&|t| t.start_fast_typical),
    );
    row(
        "  other moving ticks",
        max(&|t| t.plain_fast_max),
        typ(&|t| t.plain_fast_typical),
    );
    for (i, n) in CHORES.iter().enumerate() {
        row(
            &format!("chore {n}"),
            max(&|t| t.chore_max[i]),
            typ(&|t| t.chore_typical[i]),
        );
    }
    let _ = writeln!(
        s,
        "  ticks with a segment start: {}",
        sm.iter().map(|t| u64::from(t.start_ticks)).sum::<u64>()
    );
    let late = sm.iter().max_by_key(|t| t.late_max);
    let _ = writeln!(
        s,
        "  entry lateness max {} ({:.1} us) after the previous tick body ended, site {}",
        late.map_or(0, |t| t.late_max),
        us(late.map_or(0, |t| t.late_max)),
        late.and_then(|t| SITES.get(usize::from(t.late_site)))
            .unwrap_or(&"-")
    );
    let own = sm.iter().map(|t| t.late_own).max().unwrap_or(0);
    let _ = writeln!(
        s,
        "  entry lateness from the tick's own overrun (previous body still running) max {} ({:.1} us)",
        own,
        us(own)
    );
    let _ = writeln!(
        s,
        "  motion ticks lost (merged) since boot: {}; received frames dropped since boot: {}",
        t1.lost, t1.rx_dropped
    );
    let _ = writeln!(
        s,
        "  motor ticks still behind after the catch-up cap (steps late, positions exact) since boot: {}",
        t1.catch_up
    );
    let _ = writeln!(
        s,
        "  since boot: frames that failed to parse {}, partial frames lost on a session reset {}, replies and reports not queued (tx dropped) {}",
        t1.rx_bad, t1.rx_reset, t1.tx_dropped
    );
    let _ = writeln!(s, "  enqueue replies lost (host count): {}", v.lost_replies);
    let _ = writeln!(
        s,
        "  segment requests: lock hold max {}, work before the lock max {}",
        max(&|t| t.seg_hold),
        max(&|t| t.seg_work)
    );
    let holds: Vec<String> = SITES
        .iter()
        .enumerate()
        .map(|(i, n)| (n, max(&|t| t.holds[i])))
        .filter(|(_, h)| *h > 0)
        .map(|(n, h)| format!("{n} {h}"))
        .collect();
    let _ = writeln!(s, "  lock holds max: {}", holds.join(", "));
    if sm.iter().any(|t| t.precise_interrupt) {
        let sum = |f: &dyn Fn(&TickTiming) -> u32| sm.iter().map(|t| u64::from(f(t))).sum::<u64>();
        let mut hist = [0u64; STEP_LATE_BINS];
        for t in sm {
            for (h, x) in hist.iter_mut().zip(t.step_late_hist) {
                *h += u64::from(x);
            }
        }
        let lm = max(&|t| t.step_late_max);
        let rm = max(&|t| t.step_run_max);
        let (busy, entries, pulses, steps) = (
            sum(&|t| t.step_busy),
            sum(&|t| t.step_entries),
            sum(&|t| t.step_pulses),
            sum(&|t| t.step_steps),
        );
        let per = |a: u64, b: u64| if b == 0 { 0.0 } else { a as f64 / b as f64 };
        let period = u64::from(sm.first().map_or(0, |t| t.period));
        let _ = writeln!(
            s,
            "  timed steps: {steps} steps in {pulses} STEP writes, {entries} handler entries; run max {rm} ({:.1} us); {} DIR writes, {} runs capped",
            us(rm),
            sum(&|t| t.step_dirs),
            sum(&|t| t.step_capped),
        );
        let _ = writeln!(
            s,
            "  event interrupt cost: {busy} device ticks: mean {:.1} per entry (run max {rm}), {:.1} per write, {:.1} per step; {:.1} % of the window",
            per(busy, entries),
            per(busy, pulses),
            per(busy, steps),
            100.0 * per(busy, ticks * period),
        );
        let _ = writeln!(
            s,
            "  step lateness (pin write minus planned time) max {} ({:.2} us); steps <=0.25 / <=0.5 / <=1 / <=2 / <=4 / <=8 / >8 us: {}; late (>1 us) {}",
            lm,
            us(lm),
            hist.iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(" / "),
            sum(&|t| t.step_late_steps),
        );
        let qm = sm.iter().fold([0u8; 4], |a, t| {
            core::array::from_fn(|i| a[i].max(t.step_queue_max[i]))
        });
        let _ = writeln!(
            s,
            "  queues: high-water per motor {qm:?}; entries held (full queue) {}, merged {}; steps lost {}",
            sum(&|t| t.step_held),
            sum(&|t| t.step_merged),
            sum(&|t| t.step_lost)
        );
        let with: Vec<&TickTiming> = sm.iter().filter(|t| t.step_fill_ticks > 0).collect();
        let fmin = with.iter().map(|t| t.step_fill[0]).min().unwrap_or(0);
        let fmax = with.iter().map(|t| t.step_fill[2]).max().unwrap_or(0);
        let (_, fmed, _) = spread(with.iter().map(|t| t.step_fill[1]).collect());
        let _ = writeln!(
            s,
            "  fill (entries pushed per tick with steps, evaluation and event interrupt excluded): min {fmin} / median {fmed} / max {fmax} ({:.1} / {:.1} / {:.1} us) over {} ticks",
            us(fmin),
            us(fmed),
            us(fmax),
            sum(&|t| t.step_fill_ticks)
        );
    }
    if t1.dma.on {
        // Since-boot counters: the profile's share is last minus first.
        let (a, b) = (&t0.dma, &t1.dma);
        let d = |f: fn(&kiseki_proto::DmaTiming) -> u32| f(b).wrapping_sub(f(a));
        let fmax = max(&|t| t.dma.fill[0]);
        if crate::halt_test::is_precise_pio(t1) {
            let _ = writeln!(
                s,
                "  precise-pio: {} steps written; moved {} / late {} / DIR changes {}; lost (not written) {}, dropped by halts {}; most FIFO words {} of 8; samples waiting for FIFO room at most {} of 4 (since boot)",
                d(|x| x.steps),
                d(|x| x.moved),
                d(|x| x.late),
                d(|x| x.dir_changes),
                d(|x| x.lost),
                d(|x| x.dropped),
                b.ahead_max,
                t1.step_queue_max[0],
            );
            let _ = writeln!(
                s,
                "  precise-pio machines: halts {}, slips (a moving motor's machine ran dry, re-anchored) {}, stall and overflow flags (TXSTALL + TXOVER) {}, halts with an unknown count since boot {}; own work per tick with samples max {fmax} ({:.1} us), typical {}",
                d(|x| x.gate_trips),
                d(|x| x.rearms),
                d(|x| x.desyncs),
                t1.step_held,
                us(fmax),
                b.fill[1],
            );
        } else {
            let _ = writeln!(
                s,
                "  precise-dma: {} steps; moved {} / late {} / DIR changes {}; not placed {}, dropped {}; furthest ahead {} slots",
                d(|x| x.steps),
                d(|x| x.moved),
                d(|x| x.late),
                d(|x| x.dir_changes),
                d(|x| x.lost),
                d(|x| x.dropped),
                b.ahead_max,
            );
            let _ = writeln!(
                s,
                "  precise-dma playback: gate trips {} (re-armed idle {}), rings out of step {}; fill per tick with samples max {fmax} ({:.1} us), typical {}",
                d(|x| x.gate_trips),
                d(|x| x.rearms),
                d(|x| x.desyncs),
                us(fmax),
                b.fill[1],
            );
        }
    }
    let _ = writeln!(
        s,
        "  overrunning ticks while moving (whole profile): {} (since boot {}), guard tripped: {}{}",
        t1.overruns.saturating_sub(t0.overruns),
        t1.overruns,
        t1.tripped,
        if sm.iter().any(|t| t.stale) {
            " (some tick statistics stale: the interrupt did not answer)"
        } else {
            ""
        }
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

/// Read both pages of `kiseki/system/timing` (one device snapshot: the
/// firmware folds on page 0); `reset` starts a new window after the
/// reading.
pub fn timing<L: BlockingLink>(c: &mut Client<L>, reset: bool) -> Res<TickTiming>
where
    L::Error: std::fmt::Debug,
{
    let mut t = TickTiming::default();
    for page in 0..TIMING_PAGES {
        let p = c
            .request::<TimingEp>(&TimingReq {
                page,
                reset: reset && page + 1 == TIMING_PAGES,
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

/// `tick-bench`: every chosen profile, a table each. Returns the
/// reports (also printed).
pub fn main<L: BlockingLink>(c: &mut Client<L>, caps: &Capabilities, o: &Opts) -> Res<Vec<String>>
where
    L::Error: std::fmt::Debug,
{
    require_bench(c)?;
    require_idle_unconfigured(c, caps)?;
    // Ctrl-C stops the stream; the device is then halted below. A second
    // Ctrl-C exits at once (the device's host-loss timeout stops it).
    // Only one handler per process: a later `main` keeps the first. Not
    // in unit tests (other tests in the process install their own; the
    // interrupt path is tested through `run_profiles`' `stop`).
    INTERRUPTED.store(false, Ordering::SeqCst);
    #[cfg(not(test))]
    let _ = ctrlc::set_handler(|| {
        if INTERRUPTED.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
        kiseki_term::errln!("\nbench: interrupted, halting the device");
    });
    let r = run_profiles(c, caps, o, &|| INTERRUPTED.load(Ordering::SeqCst));
    leave_stopped(c, caps);
    r
}

/// The profiles of `main` (guards done; the caller leaves the device
/// stopped whatever this returns).
pub fn run_profiles<L: BlockingLink>(
    c: &mut Client<L>,
    caps: &Capabilities,
    o: &Opts,
    stop: &dyn Fn() -> bool,
) -> Res<Vec<String>>
where
    L::Error: std::fmt::Debug,
{
    let needs_rec = o.profiles.iter().any(|p| matches!(p, 'b' | 'd'));
    let rec = if needs_rec {
        kiseki_term::errln!("recording {} on a simulated {} ...", o.gcode, o.config);
        Some(record(o, caps)?)
    } else {
        None
    };
    let mut out = Vec::new();
    for round in 1..=o.repeat {
        if o.repeat > 1 {
            kiseki_term::outln!("repeat {round} of {}", o.repeat);
        }
        if round > 1 && stop() {
            break;
        }
        let (lines, locked) = run_round(c, caps, o, stop, rec.as_ref())?;
        out.extend(lines);
        if locked {
            break;
        }
    }
    Ok(out)
}

/// A fault the link cannot clear: a `Shutdown` that is not `HostLost`
/// (`ClearFault` clears `HostLost`; `TickOverrun`, `StepRingOverflow` and
/// the other lock-outs latch until the device is reset).
fn is_lock_out(f: &Fault) -> bool {
    f.severity == kiseki_proto::Severity::Shutdown && f.code != kiseki_proto::FaultCode::HostLost
        || kiseki_machine::lock_out_cause(f).is_some()
}

/// One pass over the chosen profiles (`--repeat` runs several). The flag is
/// set when a lock-out fault ended the pass: the reports so far are kept,
/// the last line says to reset the device.
fn run_round<L: BlockingLink>(
    c: &mut Client<L>,
    caps: &Capabilities,
    o: &Opts,
    stop: &dyn Fn() -> bool,
    rec: Option<&Recording>,
) -> Res<(Vec<String>, bool)>
where
    L::Error: std::fmt::Debug,
{
    let mut out = Vec::new();
    for &p in &o.profiles {
        let prof = match (p, rec) {
            ('a', _) => profile_a(caps, o.motor.unwrap_or(0), o.seconds),
            ('c', _) => {
                if let Some(n) = o.steps
                    && n > caps.max_steps_per_tick
                {
                    return Err(format!(
                        "--steps {n}: above the device's limit {} (a bench image built with `steps-per-tick-limit` raises it)",
                        caps.max_steps_per_tick
                    )
                    .into());
                }
                profile_c(caps, o.seconds, o.steps)
            }
            ('s', _) => {
                let (lines, locked) = sweep(c, caps, o, stop)?;
                out.extend(lines);
                if locked {
                    return Ok((out, true));
                }
                continue;
            }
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
        require_idle_unconfigured(c, caps)?;
        let t0 = timing(c, true)?;
        let view = stream(c, caps, &prof, stop, o.leds)?;
        let t1 = timing(c, false)?;
        let r = report(&prof, caps, &t0, &t1, &view);
        kiseki_term::outln!("{r}");
        out.push(r);
        if let Some(f) = view.fault {
            if is_lock_out(&f) {
                let l = format!(
                    "profile {p} ended by a Shutdown fault ({f:?}): locked out, the link cannot clear it; reset the device (profiles not run are skipped)"
                );
                kiseki_term::outln!("{l}");
                out.push(l);
                return Ok((out, true));
            }
            kiseki_term::errln!("profile {p} ended by a fault: {f:?}; clearing it");
            let _ = c.clear_fault();
        }
    }
    Ok((out, false))
}

/// Pass or fail of one sweep run, by what the firmware itself treats as a
/// failure: no fault (`Late` is three overrunning ticks in a row), final
/// positions bit-exact, no motion tick lost, the overrun guard not
/// tripped, and the typical tick (highest running mean) within the guard's
/// budget, 7/8 of the period. Single ticks over the period (segment
/// starts, the thermal chore, USB) are not a failure: [`SweepRow`] reports
/// their count and the longest tick as data. Also a failure, from the
/// counters' change over the run: on a precise-dma image steps placed late,
/// not placed, dropped, rings out of step and gate trips; on a
/// precise-interrupt image steps lost (late steps are reported, not
/// judged); on any image the burst catch-up counter (steps late). `moved` stays data (clamps move
/// steps at every reversal). `Err` names what failed.
pub fn verdict(period: u32, t0: &TickTiming, t1: &TickTiming, v: &HostView) -> Result<u32, String> {
    let typ = v.samples.iter().map(|t| t.tick_typical).max().unwrap_or(0);
    let budget = period - (period >> 3);
    let mut bad = Vec::new();
    if let Some(f) = v.fault {
        bad.push(format!(
            "fault {:?}/{:?} detail {}",
            f.source, f.code, f.detail
        ));
    }
    if !v.exact {
        bad.push("final positions not bit-exact".into());
    }
    if t1.lost != t0.lost {
        bad.push(format!(
            "{} motion ticks lost",
            t1.lost.wrapping_sub(t0.lost)
        ));
    }
    if t1.tripped {
        bad.push("overrun guard tripped".into());
    }
    if t1.dma.on {
        let (a, b) = (&t0.dma, &t1.dma);
        // precise-pio fills the same counters with its own meanings
        // (`fw/kiseki-fw-rp/src/pio_step.rs`, `Steps::counters`).
        let pio = crate::halt_test::is_precise_pio(t1);
        for (n, what) in [
            (
                b.late.wrapping_sub(a.late),
                "steps placed after their window (positions exact)",
            ),
            (
                b.lost.wrapping_sub(a.lost),
                if pio {
                    "steps not written"
                } else {
                    "steps not placed"
                },
            ),
            (
                b.dropped.wrapping_sub(a.dropped),
                if pio {
                    "steps dropped by halts"
                } else {
                    "steps dropped"
                },
            ),
            (
                b.desyncs.wrapping_sub(a.desyncs),
                if pio {
                    "stall or overflow flags (TXSTALL, TXOVER)"
                } else {
                    "ring desyncs"
                },
            ),
            (
                b.gate_trips.wrapping_sub(a.gate_trips),
                if pio {
                    "halts with motion in flight"
                } else {
                    "gate trips with motion in flight"
                },
            ),
        ] {
            if n > 0 {
                bad.push(format!("{n} {what}"));
            }
        }
    }
    // Timed step output (precise-interrupt): `step_lost` counts the run's
    // window (the device resets it at `t0`), so no delta. `step_late_steps`
    // is report-only: no threshold is agreed.
    if t1.precise_interrupt && t1.step_lost > 0 {
        bad.push(format!("{} steps lost (not emitted)", t1.step_lost));
    }
    let behind = t1.catch_up.wrapping_sub(t0.catch_up);
    if behind > 0 {
        bad.push(format!(
            "{behind} motor ticks still behind after the catch-up cap (steps late)"
        ));
    }
    if v.samples.is_empty() {
        bad.push("no statistics sampled".into());
    } else if typ > budget {
        bad.push(format!("typical tick {typ} above the budget {budget}"));
    }
    if bad.is_empty() {
        Ok(typ)
    } else {
        Err(bad.join(", "))
    }
}

/// One series of the sweep: `motors` at N steps per tick, steady or
/// reversing (profile c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Series {
    /// Motors stepping.
    pub motors: usize,
    /// Reversing together every 20 ms (profile c) instead of steady.
    pub reverse: bool,
}

impl Series {
    fn kind(&self) -> &'static str {
        if self.reverse { "reversing" } else { "steady" }
    }

    /// The name `--series` takes: `steady<motors>` or `rev<motors>`.
    pub fn name(&self) -> String {
        if self.reverse {
            format!("rev{}", self.motors)
        } else {
            format!("steady{}", self.motors)
        }
    }
}

/// Every name `--series` accepts (the reversing series runs on all usable
/// motors up to four: `rev4`, or `rev1`..`rev3` on a device with fewer).
pub const SERIES_NAMES: [&str; 8] = [
    "steady1", "steady2", "steady3", "steady4", "rev1", "rev2", "rev3", "rev4",
];

/// The series of `all` that `names` selects (all when `names` is empty),
/// in the sweep's order; a name this device has no series for is an error.
pub fn select_series(all: &[Series], names: &[String]) -> Result<Vec<Series>, String> {
    if let Some(n) = names.iter().find(|n| !all.iter().any(|s| s.name() == **n)) {
        let have: Vec<String> = all.iter().map(Series::name).collect();
        return Err(format!(
            "--series {n}: not a series of this device (it has {})",
            have.join(", ")
        ));
    }
    Ok(all
        .iter()
        .filter(|s| names.is_empty() || names.contains(&s.name()))
        .copied()
        .collect())
}

/// The command that continues the sweep with `rest` after a reset: the
/// same seconds, `--from` and `--leds`, one `--series` per series. Only the
/// options the sweep profile uses are carried (`--steps`, `--motor`,
/// `--config`, `--board-dir` and `--include-dir` are not used by `--profile s`).
pub fn resume_command(o: &Opts, rest: &[Series]) -> String {
    let mut cmd = format!(
        "ks-device --serial <PATH> tick-bench --profile s --seconds {}",
        o.seconds
    );
    if o.from != 1 {
        cmd.push_str(&format!(" --from {}", o.from));
    }
    if let Some(l) = o.leds {
        cmd.push_str(&format!(" --leds {}", l.as_millis()));
    }
    for s in rest {
        cmd.push_str(&format!(" --series {}", s.name()));
    }
    cmd
}

/// The sweep's series on a device with `usable` motors: steady on 1, 2, 3
/// and 4 (each at most `usable`, no repeats; 3 is the Ender's X, Y and E),
/// then reversing on 4 (or all).
pub fn series(usable: usize) -> Vec<Series> {
    let mut out: Vec<Series> = Vec::new();
    for m in [1, 2, 3, 4] {
        let m = m.min(usable);
        if m > 0 && !out.iter().any(|s| s.motors == m) {
            out.push(Series {
                motors: m,
                reverse: false,
            });
        }
    }
    if usable > 0 {
        out.push(Series {
            motors: usable.min(4),
            reverse: true,
        });
    }
    out
}

/// One sweep run's numbers (device ticks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SweepRow {
    /// The series.
    pub series: Series,
    /// Steps per tick per motor.
    pub steps: u8,
    /// Verdict ([`verdict`]).
    pub pass: Result<(), String>,
    /// This is the repeat of a count that failed just before.
    pub retry: bool,
    /// Typical tick (running mean): highest and median over the samples.
    pub typ_max: u32,
    /// See `typ_max`.
    pub typ_med: u32,
    /// Fast path typical: highest over the samples.
    pub fast_typ: u32,
    /// Longest tick.
    pub tick_max: u32,
    /// Ticks over the period while moving in this run.
    pub over: u32,
    /// Longest tick entry lateness (after the previous tick body ended).
    pub entry_late: u32,
    /// Steps late in this run: precise-dma steps placed after their window;
    /// precise-interrupt steps written more than 1 us late (report only, no
    /// verdict); otherwise the burst catch-up count (motor ticks behind).
    pub late_steps: u32,
}

impl SweepRow {
    fn of(
        series: Series,
        steps: u8,
        retry: bool,
        period: u32,
        t0: &TickTiming,
        t1: &TickTiming,
        v: &HostView,
    ) -> Self {
        let (_, med, mx) = spread(v.samples.iter().map(|t| t.tick_typical).collect());
        Self {
            series,
            steps,
            pass: verdict(period, t0, t1, v).map(|_| ()),
            retry,
            typ_max: mx,
            typ_med: med,
            fast_typ: v.samples.iter().map(|t| t.fast_typical).max().unwrap_or(0),
            tick_max: v.samples.iter().map(|t| t.tick_max).max().unwrap_or(0),
            over: t1.overruns.wrapping_sub(t0.overruns),
            entry_late: v.samples.iter().map(|t| t.late_max).max().unwrap_or(0),
            late_steps: if t1.dma.on {
                t1.dma.late.wrapping_sub(t0.dma.late)
            } else if t1.precise_interrupt {
                t1.step_late_steps
            } else {
                t1.catch_up.wrapping_sub(t0.catch_up)
            },
        }
    }

    /// The table line.
    pub fn line(&self) -> String {
        format!(
            "{:<9} {:>6} {:>5} {:<10} {:>7} {:>7} {:>8} {:>8} {:>6} {:>10} {:>10}",
            self.series.kind(),
            self.series.motors,
            self.steps,
            match (&self.pass, self.retry) {
                (Ok(()), false) => "PASS",
                (Ok(()), true) => "PASS-RETRY",
                (Err(_), false) => "FAIL",
                (Err(_), true) => "FAIL-RETRY",
            },
            self.typ_max,
            self.typ_med,
            self.fast_typ,
            self.tick_max,
            self.over,
            self.entry_late,
            self.late_steps
        )
    }
}

/// Header of the sweep table.
pub const SWEEP_HEADER: &str = "sweep table (device ticks; typ = running mean, highest and median over the samples; fast = fast path typical, highest; max = longest tick; over = ticks over the period while moving; entry-late = longest tick entry lateness; late-steps = steps late in the run: precise-dma steps placed after their window (FAIL), precise-interrupt steps written over 1 us late (report only: no agreed threshold; lost steps FAIL), else burst catch-up count (FAIL))\nkind      motors steps result     typ-max typ-med fast-typ tick-max   over entry-late late-steps";

/// What follows a run of the sweep within its series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Run the same count again (it failed for the first time).
    Repeat,
    /// The next higher count.
    Step,
    /// The series ends.
    End,
}

/// The sweep's rule after a run: a pass goes up one; a first failure is
/// repeated; a second failure ends the series, except while fewer than two
/// distinct step counts have been run (`distinct`, this one included): the
/// refit needs a slope, so the next count runs too (a failed run still
/// reports its tick figures).
pub fn next_step(failed: bool, failures_at_n: u32, distinct: u32) -> Next {
    if !failed {
        Next::Step
    } else if failures_at_n < 2 {
        Next::Repeat
    } else if distinct < 2 {
        Next::Step
    } else {
        Next::End
    }
}

/// A series' outcome from its rows: the highest CLEAN pass (a count whose
/// every run passed, with no failure at that count or any lower one run in
/// the series), and the counts that passed only on retry (they failed
/// first: intermittent, not a clean pass).
pub fn series_result(rows: &[SweepRow], s: &Series) -> (Option<u8>, Vec<u8>) {
    let mine = || rows.iter().filter(|r| r.series == *s);
    let first_bad = mine().filter(|r| r.pass.is_err()).map(|r| r.steps).min();
    let clean = mine()
        .filter(|r| r.pass.is_ok() && !r.retry && first_bad.is_none_or(|b| r.steps < b))
        .map(|r| r.steps)
        .max();
    let mut retried: Vec<u8> = mine()
        .filter(|r| r.pass.is_ok() && r.retry)
        .map(|r| r.steps)
        .collect();
    retried.dedup();
    (clean, retried)
}

/// Profile `s`: every [`series`] at `--from`, `--from + 1`, ... steps per
/// tick up to the device's limit; a report and a verdict line per run.
/// [`next_step`] decides after each run (a failed count is run once more;
/// a second failure ends the series once two step counts have run; its
/// fault is cleared and the sweep goes on); a tripped guard ends the
/// sweep (`TickOverrun` is a `Shutdown` the link cannot clear: the device
/// needs a reset), naming the series not run and the command that
/// continues with them ([`resume_command`]). Then the table and, per
/// series run, the highest clean pass and the counts that passed only on
/// retry ([`series_result`]).
fn sweep<L: BlockingLink>(
    c: &mut Client<L>,
    caps: &Capabilities,
    o: &Opts,
    stop: &dyn Fn() -> bool,
) -> Res<(Vec<String>, bool)>
where
    L::Error: std::fmt::Debug,
{
    let mut out = Vec::new();
    let h = hz(caps);
    let all = series(usable(caps).len());
    if all.is_empty() {
        return Err("profile s: no motor of this device".into());
    }
    let all = select_series(&all, &o.series)?;
    if o.from > caps.max_steps_per_tick {
        let l = format!(
            "sweep: nothing to sweep (--from {} above the device's limit {})",
            o.from, caps.max_steps_per_tick
        );
        kiseki_term::outln!("{l}");
        out.push(l);
        return Ok((out, false));
    }
    let mut rows: Vec<SweepRow> = Vec::new();
    let mut tripped: Option<(usize, u8)> = None;
    let mut locked_by: Option<Fault> = None;
    'series: for (si, s) in all.iter().enumerate() {
        let mut failures = 0u32;
        let mut distinct = 0u32;
        let mut n = o.from;
        while n <= caps.max_steps_per_tick {
            let prof = constant_profile(caps, o.seconds, s.motors, n, s.reverse);
            require_idle_unconfigured(c, caps)?;
            let t0 = timing(c, true)?;
            let view = stream(c, caps, &prof, stop, o.leds)?;
            let t1 = timing(c, false)?;
            let r = report(&prof, caps, &t0, &t1, &view);
            kiseki_term::outln!("{r}");
            out.push(r);
            if failures == 0 {
                distinct += 1;
            }
            let row = SweepRow::of(*s, n, failures > 0, caps.motion_tick_ticks, &t0, &t1, &view);
            let retry = if row.retry { ", retry" } else { "" };
            let line = match &row.pass {
                Ok(()) => format!(
                    "sweep {} {} motors {n} steps/tick ({:.0} steps/s per motor): PASS{retry} (typical tick {} of {}; longest {}, {} over the period)",
                    s.kind(),
                    s.motors,
                    f64::from(n) * h,
                    row.typ_max,
                    caps.motion_tick_ticks,
                    row.tick_max,
                    row.over
                ),
                Err(e) => format!(
                    "sweep {} {} motors {n} steps/tick: FAIL{retry} ({e})",
                    s.kind(),
                    s.motors
                ),
            };
            kiseki_term::outln!("{line}");
            out.push(line);
            let locked = view.fault.as_ref().is_some_and(is_lock_out);
            if let Some(f) = view.fault.filter(|_| !locked) {
                kiseki_term::errln!("sweep at {n} ended by a fault: {f:?}; clearing it");
                let _ = c.clear_fault();
            }
            let failed = row.pass.is_err();
            rows.push(row);
            // The guard's own flag, or its fault (a device that does not
            // report the flag, like the simulator, still raises it).
            if t1.tripped || locked {
                tripped = Some((si, n));
                locked_by = view.fault;
                break 'series;
            }
            if failed {
                failures += 1;
            }
            match next_step(failed, failures, distinct) {
                Next::Repeat => {}
                Next::Step => {
                    failures = 0;
                    n += 1;
                }
                Next::End => break,
            }
        }
    }
    for l in std::iter::once(SWEEP_HEADER.to_string()).chain(rows.iter().map(SweepRow::line)) {
        kiseki_term::outln!("{l}");
        out.push(l);
    }
    let ran = tripped.map_or(all.len(), |(si, _)| si + 1);
    if let Some((si, n)) = tripped {
        let s = all[si];
        let rest = &all[si + 1..];
        let mut l = vec![format!(
            "sweep: {} in {} {} motors at {n} steps/tick: the device needs a reset (the link cannot clear it); sweep ended",
            match locked_by {
                Some(f) if f.code != kiseki_proto::FaultCode::TickOverrun => format!(
                    "locked out by a Shutdown fault ({:?}/{:?} detail {})",
                    f.source, f.code, f.detail
                ),
                _ => "the overrun guard tripped (TickOverrun, Shutdown)".to_string(),
            },
            s.kind(),
            s.motors
        )];
        if rest.is_empty() {
            l.push("sweep: every selected series has run; reset the board".to_string());
        } else {
            let names: Vec<String> = rest.iter().map(Series::name).collect();
            l.push(format!("sweep: series not run: {}", names.join(", ")));
            l.push(format!(
                "sweep: reset the board (power, the reset button, or `probe-rs reset --chip <CHIP>`), then continue with: {}",
                resume_command(o, rest)
            ));
        }
        for l in l {
            kiseki_term::outln!("{l}");
            out.push(l);
        }
    }
    for s in &all[..ran] {
        let (clean, retried) = series_result(&rows, s);
        let mut l = match clean {
            Some(n) => format!(
                "sweep result: {} {} motors: highest clean pass {n} steps/tick ({:.0} steps/s per motor)",
                s.kind(),
                s.motors,
                f64::from(n) * h,
            ),
            None => format!(
                "sweep result: {} {} motors: no step count passed cleanly",
                s.kind(),
                s.motors
            ),
        };
        if !retried.is_empty() {
            let list: Vec<String> = retried.iter().map(u8::to_string).collect();
            l.push_str(&format!(
                "; passed on retry only (failed first, intermittent): {}",
                list.join(", ")
            ));
        }
        l.push_str(&format!("; device limit {}", caps.max_steps_per_tick));
        kiseki_term::outln!("{l}");
        out.push(l);
    }
    Ok((out, tripped.is_some()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use kiseki_link::canlink::CanLink;
    use kiseki_link::vlink::{VirtualCan, can_pair};
    use kiseki_sim::{SimConfig, SimHandle, SimThermalSpec, spawn_virtual};

    fn setup(bench: bool) -> (Client<CanLink<VirtualCan>>, SimHandle) {
        let (l, sim) = setup_link(bench);
        (Client::new(l), sim)
    }

    /// The host end of the simulated bench's link, unwrapped.
    fn setup_link(bench: bool) -> (CanLink<VirtualCan>, SimHandle) {
        let clock = kiseki_time::World::new(3);
        let (h, d) = can_pair(&clock, 5);
        let sim = spawn_virtual(
            CanLink::with_clock(d, 0x101, 0x100, clock.clone()),
            SimConfig {
                bench,
                resources: kiseki_sim::SimResources {
                    motors: kiseki_sim::SimResources::uart_motors(4),
                    ..kiseki_sim::SimResources::default()
                },
                // An addressable LED chain (`--leds`, `led`).
                neopixel: true,
                // A PWM output the bench image must hide.
                thermal: SimThermalSpec {
                    pwm_outputs: vec![vec![]],
                    ..SimThermalSpec::default()
                },
                ..SimConfig::default()
            },
        );
        (CanLink::with_clock(h, 0x100, 0x101, clock), sim)
    }

    /// A bench device on a datagram link (USB-like: large MTU) whose
    /// transmit path is `tx` (the firmware's bounded queue, drained at one
    /// datagram per motion tick).
    fn setup_tx(tx: kiseki_sim::SimTx) -> (Client<kiseki_link::vlink::VirtualLink>, SimHandle) {
        let clock = kiseki_time::World::new(7);
        let (h, d) = kiseki_link::vlink::link_pair(&clock, 512, 11);
        let sim = spawn_virtual(
            d,
            SimConfig {
                bench: true,
                tx: Some(tx),
                resources: kiseki_sim::SimResources {
                    motors: kiseki_sim::SimResources::uart_motors(4),
                    ..kiseki_sim::SimResources::default()
                },
                ..SimConfig::default()
            },
        );
        (Client::new(h), sim)
    }

    /// The transmit path of the images measured on 2026-11-29: a request
    /// handled on arrival, its reply dropped when the 8 slots are full,
    /// topics and replies alike.
    const OLD_TX: kiseki_sim::SimTx = kiseki_sim::SimTx {
        slots: 8,
        per_tick: 1,
        reply_reserve: 0,
        backpressure: false,
        can_bit_rate: 0,
    };

    fn opts(p: &str) -> Opts {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        Opts::parse(&[
            "--profile".into(),
            p.into(),
            "--seconds".into(),
            "0.5".into(),
            "--config".into(),
            format!("{root}/configs/printers/ender3-skr-mini-test-fixture.kdl"),
            "--gcode".into(),
            format!("{root}/data/test-data/test-print.gcode"),
        ])
        .unwrap()
    }

    #[test]
    fn recorded_profiles_need_config_and_gcode() {
        let p = |a: &[&str]| Opts::parse(&a.iter().map(|s| (*s).into()).collect::<Vec<String>>());
        for prof in [
            &["--profile", "b"][..],
            &["--profile", "d"],
            &["--profile", "all"],
            &[],
        ] {
            let e = p(prof).unwrap_err();
            assert!(e.contains("--gcode"), "{prof:?}: {e}");
        }
        // an explicit empty --config is refused, not the lookup
        let e = p(&["--profile", "b", "--gcode", "x.gcode", "--config", ""]).unwrap_err();
        assert!(e.contains("--config"), "{e}");
        // no config given or found: the lookup's error names the three places
        let e = p(&["--profile", "b", "--gcode", "x.gcode"]).unwrap_err();
        assert!(
            e.contains("--config") && e.contains("$KISEKI_CONFIG") && e.contains("XDG_CONFIG_HOME"),
            "{e}"
        );
        let e = p(&["--profile", "b", "--config", "x.kdl"]).unwrap_err();
        assert!(
            e.contains("--gcode") && !e.contains("$KISEKI_CONFIG"),
            "{e}"
        );
        for prof in ["a", "c", "s", "a,c"] {
            assert!(p(&["--profile", prof]).is_ok(), "{prof}");
        }
        assert!(p(&["--profile", "b", "--config", "x", "--gcode", "y"]).is_ok());
    }

    #[test]
    fn a_default_config_is_looked_up_for_the_recorded_profiles() {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        #[command(name = "tick-bench", no_binary_name = true)]
        struct P {
            #[command(flatten)]
            a: crate::cli::BenchArgs,
        }
        let a = P::try_parse_from(["--profile", "b", "--gcode", "g.gcode"])
            .unwrap()
            .a;
        let o = Opts::from_args_with(&a, &|f| {
            assert_eq!(f, None);
            Ok("/x/kiseki/printer.kdl".into())
        })
        .unwrap();
        assert_eq!(o.config, "/x/kiseki/printer.kdl");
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
    fn bench_image_enables_nothing_and_configures_no_heater_or_pwm_output() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        assert!(c.request::<SystemInfoEp>(&()).unwrap().bench);
        // Enables are accepted (the stream gate) but never reach a pin.
        for m in 0..caps.motors {
            c.enable_motor(m, true).unwrap();
        }
        assert!(sim.outputs().ever_enabled.iter().all(|e| !*e));
        // No driver bus. Heaters and PWM outputs exist (the thermal chore runs as
        // in the normal image) but nothing configures or commands them.
        assert_eq!(c.driver_info(0).ok().flatten(), None);
        let ti = c.request::<ThermalInfoEp>(&()).unwrap();
        assert_eq!(ti.pwm_outputs, 1);
        assert_eq!(
            c.request::<PwmConfigEp>(&PwmConfig {
                output: 0,
                max_duty: u16::MAX,
                link: None
            })
            .unwrap(),
            Err(ThermalError::Bench)
        );
        drop(c);
        sim.stop().unwrap();
    }

    #[test]
    fn second_guard_refuses_a_driver_bus_or_an_enabled_motor() {
        // A normal image (driver bus on every motor), the bench flag aside.
        let (mut c, sim) = setup(false);
        let caps = c.identify().unwrap().caps;
        let e = require_idle_unconfigured(&mut c, &caps)
            .unwrap_err()
            .to_string();
        assert!(e.contains("has a driver bus"), "{e}");
        drop(c);
        sim.stop().unwrap();
        // A bench image with a motor left enabled.
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        require_idle_unconfigured(&mut c, &caps).unwrap();
        c.enable_motor(2, true).unwrap();
        let e = require_idle_unconfigured(&mut c, &caps)
            .unwrap_err()
            .to_string();
        assert!(e.contains("motor 2 is enabled"), "{e}");
        drop(c);
        sim.stop().unwrap();
    }

    /// Every motor stopped and disabled, as the device reports it.
    fn assert_stopped<L: BlockingLink>(c: &mut Client<L>, caps: &Capabilities)
    where
        L::Error: std::fmt::Debug,
    {
        for m in usable(caps) {
            let p = c
                .request::<Position>(&GetPosition { motor: m })
                .unwrap()
                .unwrap();
            assert!(!p.moving && !p.enabled, "motor {m}: {p:?}");
        }
    }

    #[test]
    fn interrupt_mid_stream_leaves_the_device_halted() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let n = std::cell::Cell::new(0u32);
        // "Ctrl-C" after a few hundred loop turns, the motors streaming.
        let stop = || {
            n.set(n.get() + 1);
            n.get() > 300
        };
        let mut o = opts("c");
        o.seconds = 5.0;
        let e = run_profiles(&mut c, &caps, &o, &stop)
            .unwrap_err()
            .to_string();
        assert!(e.contains("interrupted"), "{e}");
        // Still streaming before the guard runs.
        let moving = (0..4).any(|m| {
            c.request::<Position>(&GetPosition { motor: m })
                .unwrap()
                .unwrap()
                .moving
        });
        assert!(moving);
        leave_stopped(&mut c, &caps);
        assert_stopped(&mut c, &caps);
        drop(c);
        sim.stop().unwrap();
    }

    #[test]
    fn error_mid_profile_leaves_the_device_halted() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        // A segment the device refuses (above the step limit) after a
        // good start: the stream errors out with motors enabled.
        let v = f64::from(caps.max_steps_per_tick);
        let mut segs = constant(v * 0.5, 20_000, 2_000, false);
        segs.insert(3, segment_from_poly(v * 50.0, 0.0, 0.0, 100));
        let p = Profile {
            name: "bad".into(),
            motors: vec![(0, segs)],
        };
        let r = stream(&mut c, &caps, &p, &|| false, None);
        assert!(
            r.is_err() || r.as_ref().is_ok_and(|v| v.fault.is_some()),
            "{r:?}"
        );
        leave_stopped(&mut c, &caps);
        assert_stopped(&mut c, &caps);
        drop(c);
        sim.stop().unwrap();
    }

    /// Link wrapper: cuts the body of the `cut_at`-th Enqueue request to
    /// one byte (the device answers `DeserFailed`) and counts the enqueues
    /// sent for the cut one's motor once its error reply has come back.
    struct Cutter<L> {
        inner: L,
        cut_at: usize,
        n: usize,
        cut: Option<u8>,
        replied: bool,
        after: std::rc::Rc<std::cell::Cell<usize>>,
    }

    impl<L: kiseki_link::Link> kiseki_link::Link for Cutter<L> {
        type Error = L::Error;
        fn mtu(&self) -> usize {
            self.inner.mtu()
        }
        fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error> {
            if let Ok((h, body)) = split(msg)
                && (h.key == Enqueue::REQ_ID || h.key == EnqueueEnd::REQ_ID)
                && let Ok(e) = decode::<EnqueueSegment>(body)
            {
                self.n += 1;
                if self.n == self.cut_at {
                    self.cut = Some(e.motor);
                    return self.inner.send(&msg[..msg.len() - body.len() + 1]);
                }
                if self.replied && self.cut == Some(e.motor) {
                    self.after.set(self.after.get() + 1);
                }
            }
            self.inner.send(msg)
        }
        fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
            let r = self.inner.try_recv(buf)?;
            self.note(buf, r);
            Ok(r)
        }
    }

    impl<L> Cutter<L> {
        fn note(&mut self, buf: &[u8], r: Option<usize>) {
            if let Some(n) = r
                && self.cut.is_some()
                && let Ok((h, _)) = split(&buf[..n])
                && h.key == ERROR_KEY
            {
                self.replied = true;
            }
        }
    }

    impl<L: BlockingLink> BlockingLink for Cutter<L> {
        fn clock(&self) -> kiseki_time::Clock {
            self.inner.clock()
        }
        fn recv_timeout(
            &mut self,
            buf: &mut [u8],
            timeout: Duration,
        ) -> Result<Option<usize>, Self::Error> {
            let r = self.inner.recv_timeout(buf, timeout)?;
            self.note(buf, r);
            Ok(r)
        }
    }

    #[test]
    fn wire_error_reply_mid_stream_ends_the_bench_and_halts() {
        let (l, sim) = setup_link(true);
        let after = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut c = Client::new(Cutter {
            inner: l,
            cut_at: 2,
            n: 0,
            cut: None,
            replied: false,
            after: after.clone(),
        });
        let caps = c.identify().unwrap().caps;
        let mut o = opts("a");
        o.seconds = 3.0;
        let e = main(&mut c, &caps, &o).unwrap_err().to_string();
        // The device's error, for the motor, not a later SequenceGap.
        assert!(e.contains("wire error") && e.contains("DeserFailed"), "{e}");
        assert!(e.starts_with("motor 0"), "{e}");
        assert_eq!(c.link().cut, Some(0));
        // Nothing for that motor once the reply was in; device halted.
        assert_eq!(after.get(), 0);
        assert_stopped(&mut c, &caps);
        drop(c);
        sim.stop().unwrap();
    }

    /// Link wrapper: sends the `flip_at`-th Enqueue as an EnqueueEnd (a
    /// stream end not at rest: the device refuses it, `EndNotAtRest`) and
    /// counts Enqueue requests sent once a refusal (an `Err` enqueue
    /// reply) has been received.
    struct Refusals<L> {
        inner: L,
        flip_at: usize,
        n: usize,
        refused: bool,
        after: std::rc::Rc<std::cell::Cell<usize>>,
    }

    impl<L: kiseki_link::Link> kiseki_link::Link for Refusals<L> {
        type Error = L::Error;
        fn mtu(&self) -> usize {
            self.inner.mtu()
        }
        fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error> {
            if let Ok((h, body)) = split(msg)
                && (h.key == Enqueue::REQ_ID || h.key == EnqueueEnd::REQ_ID)
            {
                if self.refused {
                    self.after.set(self.after.get() + 1);
                }
                self.n += 1;
                if self.n == self.flip_at
                    && let (VarSeq::Seq1(seq), Ok(e)) = (h.seq_no, decode::<EnqueueSegment>(body))
                {
                    let mut b = [0u8; 64];
                    let k = encode(&mut b, EnqueueEnd::REQ_ID, seq, &e).unwrap();
                    return self.inner.send(&b[..k]);
                }
            }
            self.inner.send(msg)
        }
        fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
            let r = self.inner.try_recv(buf)?;
            self.note(buf, r);
            Ok(r)
        }
    }

    impl<L> Refusals<L> {
        fn note(&mut self, buf: &[u8], r: Option<usize>) {
            if let Some(n) = r
                && let Ok((h, body)) = split(&buf[..n])
                && (h.key == Enqueue::RESP_ID || h.key == EnqueueEnd::RESP_ID)
                && let Ok(Err(_)) = decode::<EnqueueResult>(body)
            {
                self.refused = true;
            }
        }
    }

    impl<L: BlockingLink> BlockingLink for Refusals<L> {
        fn clock(&self) -> kiseki_time::Clock {
            self.inner.clock()
        }
        fn recv_timeout(
            &mut self,
            buf: &mut [u8],
            timeout: Duration,
        ) -> Result<Option<usize>, Self::Error> {
            let r = self.inner.recv_timeout(buf, timeout)?;
            self.note(buf, r);
            Ok(r)
        }
    }

    /// Review finding 4: a segment the device refuses mid-stream (beyond
    /// the first queue fill, on the firmware's transmit path) is reported
    /// with the device's error, and no enqueue is sent once the refusal
    /// is in.
    #[test]
    fn refused_segment_mid_stream_is_reported_and_nothing_more_is_sent() {
        let (c, sim) = setup_tx(kiseki_sim::SimTx::FIRMWARE);
        let after = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut c = Client::new(Refusals {
            inner: c.into_link(),
            flip_at: 150,
            n: 0,
            refused: false,
            after: after.clone(),
        });
        let caps = c.identify().unwrap().caps;
        let v = f64::from(caps.max_steps_per_tick);
        // 100-tick segments: the 150th enqueue is refused while the
        // stream runs (well past the first queue fill).
        let segs = constant(v * 0.25, 30_000, 100, false);
        let p = Profile {
            name: "refusal".into(),
            motors: vec![(0, segs)],
        };
        let e = stream(&mut c, &caps, &p, &|| false, None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("motor 0: segment refused: EndNotAtRest"), "{e}");
        assert_eq!(after.get(), 0);
        leave_stopped(&mut c, &caps);
        assert_stopped(&mut c, &caps);
        drop(c);
        sim.stop().unwrap();
    }

    #[test]
    fn statistics_are_sampled_inside_the_streaming_window() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let p = profile_a(&caps, 0, 2.0);
        let v = stream(&mut c, &caps, &p, &|| false, None).unwrap();
        // 2 s run: window 0.5 s .. 1.5 s, a sample every 0.25 s.
        assert!((3..=6).contains(&v.samples.len()), "{}", v.samples.len());
        leave_stopped(&mut c, &caps);
        drop(c);
        sim.stop().unwrap();
    }

    /// `--leds MS` (hardware test #183) against a simulated device that has
    /// a chain: whole frames go out while streaming, every one reads back
    /// right from the waveform, the motion is untouched; against one without
    /// a chain the option is refused.
    #[test]
    fn leds_option_streams_frames_beside_the_motion() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let mut o = opts("a");
        o.leds = Some(Duration::from_millis(5));
        let r = main(&mut c, &caps, &o).unwrap();
        assert!(
            r[0].contains("fault: none; final positions bit-exact"),
            "{}",
            r[0]
        );
        let leds = sim.outputs().leds;
        assert_eq!(leds.errors, 0, "waveform or timing errors");
        assert!(leds.frames.len() >= 10, "{} frames", leds.frames.len());
        // Whole buffer, changing every frame.
        assert!(leds.frames.iter().all(|f| f.2.len() == 256));
        assert_ne!(leds.frames[0].2, leds.frames[1].2);
        assert!(c.led_info().unwrap().frames >= 10);
        drop(c);
        sim.stop().unwrap();

        let (mut c, sim) = setup_tx(OLD_TX);
        let caps = c.identify().unwrap().caps;
        let mut o = opts("a");
        o.leds = Some(Duration::from_millis(5));
        let e = main(&mut c, &caps, &o).unwrap_err().to_string();
        assert!(e.contains("drives no LED chain"), "{e}");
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
        assert_stopped(&mut c, &caps);
        assert!(sim.outputs().ever_enabled.iter().all(|e| !*e));
        assert!(sim.outputs().steps.iter().any(|s| *s != 0));
        drop(c);
        sim.stop().unwrap();
    }

    /// Profile c at `--steps` below the limit, and the sweep: every step
    /// count from `--from` to the device's limit passes on the simulated
    /// bench (no tick costs there), each bit-exact, and the last line names
    /// the device's limit.
    #[test]
    fn profile_c_steps_and_sweep_on_the_simulated_bench() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let mut o = opts("c");
        o.steps = Some(3);
        let r = main(&mut c, &caps, &o).unwrap();
        assert!(r[0].contains("at 3 steps/tick"), "{}", r[0]);
        assert!(
            r[0].contains("fault: none; final positions bit-exact"),
            "{}",
            r[0]
        );
        // `--repeat 2` (hardware tests #188, #189): profile c twice, two
        // reports, each clean.
        let mut o2 = o.clone();
        o2.repeat = 2;
        let r2 = main(&mut c, &caps, &o2).unwrap();
        assert_eq!(r2.len(), 2, "{r2:?}");
        assert!(
            r2.iter()
                .all(|r| r.contains("fault: none; final positions bit-exact"))
        );
        let mut args: Vec<String> = ["--profile", "a", "--repeat", "3"]
            .map(String::from)
            .to_vec();
        assert_eq!(Opts::parse(&args).unwrap().repeat, 3);
        args[3] = "0".into();
        assert!(Opts::parse(&args).is_err());
        let lim = caps.max_steps_per_tick;
        o.steps = Some(lim + 1);
        let e = main(&mut c, &caps, &o).unwrap_err().to_string();
        assert!(e.contains("above the device's limit"), "{e}");
        let mut o = opts("s");
        o.seconds = 0.2;
        o.from = lim - 1;
        let r = main(&mut c, &caps, &o).unwrap();
        let all = series(usable(&caps).len());
        let passes = r.iter().filter(|l| l.contains(": PASS")).count();
        assert_eq!(passes, 2 * all.len(), "{r:?}");
        // Steady runs are named so and do not reverse.
        assert!(
            r.iter()
                .any(|l| l.starts_with("profile steady: motors [0, 1]")),
            "{r:?}"
        );
        // The table: header plus one row per run.
        let h = r.iter().position(|l| l.starts_with("sweep table")).unwrap();
        assert_eq!(
            r[h + 1..].iter().filter(|l| l.contains(" PASS ")).count(),
            2 * all.len()
        );
        for (s, kind) in [
            (1, "steady"),
            (2, "steady"),
            (3, "steady"),
            (4, "steady"),
            (4, "reversing"),
        ] {
            let want =
                format!("sweep result: {kind} {s} motors: highest clean pass {lim} steps/tick");
            assert!(r.iter().any(|l| l.starts_with(&want)), "{want}: {r:?}");
        }
        // Nothing to sweep above the limit (finding 4).
        o.from = lim + 1;
        let r = main(&mut c, &caps, &o).unwrap();
        assert_eq!(r.len(), 1);
        assert!(r[0].contains("nothing to sweep"), "{r:?}");
        assert_stopped(&mut c, &caps);
        drop(c);
        sim.stop().unwrap();
    }

    /// `--series` selects series by name (repeatable, deduplicated,
    /// unknown names refused) and a name the device has no series for is
    /// refused when the sweep starts (hardware test #73 finding: a guard
    /// trip in series 1 left no way to run series 2-5).
    #[test]
    fn sweep_series_selector() {
        let o = Opts::parse(&[
            "--profile".into(),
            "s".into(),
            "--series".into(),
            "rev4".into(),
            "--series".into(),
            "steady2".into(),
            "--series".into(),
            "steady2".into(),
        ])
        .unwrap();
        assert_eq!(o.series, ["rev4", "steady2"]);
        let e = Opts::parse(&[
            "--profile".into(),
            "s".into(),
            "--series".into(),
            "steady9".into(),
        ])
        .unwrap_err();
        assert!(e.contains("unknown series `steady9`"), "{e}");
        let names = |v: Vec<Series>| v.iter().map(Series::name).collect::<Vec<_>>();
        // In the sweep's order, whatever the order given.
        assert_eq!(
            names(select_series(&series(4), &o.series).unwrap()),
            ["steady2", "rev4"]
        );
        // No selector: all of them.
        assert_eq!(select_series(&series(4), &[]).unwrap(), series(4));
        // The steady counts are capped at the usable motors, no repeats.
        assert_eq!(
            names(select_series(&series(3), &[]).unwrap()),
            ["steady1", "steady2", "steady3", "rev3"]
        );
        let e = select_series(&series(3), &o.series).unwrap_err();
        assert!(
            e.contains("--series rev4: not a series of this device"),
            "{e}"
        );
        // The continue command keeps seconds, --from and --leds.
        let mut o = o;
        o.seconds = 10.0;
        o.from = 3;
        o.leds = Some(Duration::from_millis(50));
        let rest: Vec<Series> = series(4).into_iter().skip(3).collect();
        assert_eq!(
            resume_command(&o, &rest),
            "ks-device --serial <PATH> tick-bench --profile s --seconds 10 --from 3 --leds 50 --series steady4 --series rev4"
        );
    }

    /// A guard trip during a series ends the sweep with the series not run
    /// and the exact command that continues with them; only the series
    /// run appear in the results (simulated bench, the trip injected by
    /// the simulator's hook while the first selected series streams).
    #[test]
    fn sweep_guard_trip_names_the_rest_and_the_command() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let mut o = opts("s");
        o.seconds = 0.2;
        o.from = caps.max_steps_per_tick;
        o.series = vec!["steady2".into(), "steady3".into(), "rev4".into()];
        let tripped = std::sync::atomic::AtomicBool::new(false);
        let stop = || {
            if !tripped.swap(true, Ordering::SeqCst) {
                sim.inject_tick_overrun();
            }
            false
        };
        require_bench(&mut c).unwrap();
        let r = run_profiles(&mut c, &caps, &o, &stop).unwrap();
        assert!(
            r.iter()
                .any(|l| l.contains("tripped (TickOverrun, Shutdown) in steady 2 motors")),
            "{r:?}"
        );
        assert!(
            r.iter()
                .any(|l| l == "sweep: series not run: steady3, rev4"),
            "{r:?}"
        );
        let want = format!(
            "then continue with: ks-device --serial <PATH> tick-bench --profile s --seconds 0.2 --from {} --series steady3 --series rev4",
            caps.max_steps_per_tick
        );
        assert!(r.iter().any(|l| l.ends_with(&want)), "{want}: {r:?}");
        assert!(
            r.iter()
                .any(|l| l.starts_with("sweep result: steady 2 motors"))
        );
        assert!(!r.iter().any(|l| l.starts_with("sweep result: steady 3")));
        assert!(!r.iter().any(|l| l.starts_with("sweep steady 3")));
        drop(c);
        sim.stop().unwrap();
    }

    /// Run the sweep over steady2 and steady3 (then rev4 not run on a stop)
    /// with `f` injected while the first run streams.
    fn sweep_with_injected(f: kiseki_proto::Fault, lock_out: bool) -> (Vec<String>, u8) {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let mut o = opts("s");
        o.seconds = 0.2;
        o.from = caps.max_steps_per_tick;
        o.series = vec!["steady2".into(), "steady3".into(), "rev4".into()];
        let injected = std::sync::atomic::AtomicBool::new(false);
        let stop = || {
            if !injected.swap(true, Ordering::SeqCst) {
                sim.inject_fault(f, lock_out);
            }
            false
        };
        require_bench(&mut c).unwrap();
        let r = run_profiles(&mut c, &caps, &o, &stop).unwrap();
        drop(c);
        sim.stop().unwrap();
        (r, caps.max_steps_per_tick)
    }

    fn shutdown(code: kiseki_proto::FaultCode, detail: u32) -> kiseki_proto::Fault {
        kiseki_proto::Fault {
            source: kiseki_proto::FaultSource::System,
            code,
            severity: kiseki_proto::Severity::Shutdown,
            tick: 0,
            detail,
        }
    }

    /// A lock-out Shutdown other than the guard's (`StepRingOverflow`)
    /// ends the sweep: it is named with source, code and detail, the series
    /// not run and the resume command follow, and the fault is not cleared
    /// (the device stays locked out, the later series do not run).
    #[test]
    fn sweep_lock_out_shutdown_stops_with_the_reset_instruction() {
        let (r, max) =
            sweep_with_injected(shutdown(kiseki_proto::FaultCode::StepRingOverflow, 9), true);
        assert!(
            r.iter().any(|l| l.contains(
                "locked out by a Shutdown fault (System/StepRingOverflow detail 9) in steady 2 motors"
            )),
            "{r:?}"
        );
        assert!(
            r.iter()
                .any(|l| l == "sweep: series not run: steady3, rev4"),
            "{r:?}"
        );
        let want = format!(
            "then continue with: ks-device --serial <PATH> tick-bench --profile s --seconds 0.2 --from {max} --series steady3 --series rev4"
        );
        assert!(r.iter().any(|l| l.ends_with(&want)), "{want}: {r:?}");
        assert!(!r.iter().any(|l| l.starts_with("sweep steady 3")), "{r:?}");
        assert!(!r.iter().any(|l| l.starts_with("sweep result: steady 3")));
    }

    /// Profile c ended by a lock-out keeps its report and ends the run with
    /// the reset instruction (no error, nothing dropped).
    #[test]
    fn profile_lock_out_keeps_the_reports_and_says_reset() {
        let (mut c, sim) = setup(true);
        let caps = c.identify().unwrap().caps;
        let mut o = opts("c");
        o.seconds = 0.2;
        let injected = std::sync::atomic::AtomicBool::new(false);
        let stop = || {
            if !injected.swap(true, Ordering::SeqCst) {
                sim.inject_fault(shutdown(kiseki_proto::FaultCode::StepRingOverflow, 4), true);
            }
            false
        };
        require_bench(&mut c).unwrap();
        let r = run_profiles(&mut c, &caps, &o, &stop).unwrap();
        drop(c);
        sim.stop().unwrap();
        assert_eq!(r.len(), 2, "{r:?}");
        assert!(
            r[1].contains("locked out") && r[1].contains("reset the device"),
            "{r:?}"
        );
    }

    /// A clearable Shutdown (`HostLost`) is cleared and the sweep goes on
    /// with the next series: no reset instruction, no series left out.
    #[test]
    fn sweep_clearable_shutdown_is_cleared_and_the_sweep_goes_on() {
        let (r, _) = sweep_with_injected(shutdown(kiseki_proto::FaultCode::HostLost, 1000), false);
        assert!(
            r.iter()
                .any(|l| l.contains("FAIL") && l.contains("HostLost")),
            "{r:?}"
        );
        assert!(!r.iter().any(|l| l.contains("needs a reset")), "{r:?}");
        assert!(!r.iter().any(|l| l.contains("series not run")), "{r:?}");
        for s in ["steady 3", "reversing 4"] {
            assert!(
                r.iter()
                    .any(|l| l.starts_with(&format!("sweep result: {s} motors"))),
                "{s}: {r:?}"
            );
        }
    }

    #[test]
    fn sweep_series_per_motor_count() {
        let f = |u| {
            series(u)
                .iter()
                .map(|s| (s.motors, s.reverse))
                .collect::<Vec<_>>()
        };
        let five = [(1, false), (2, false), (3, false), (4, false), (4, true)];
        assert_eq!(f(4), five);
        assert_eq!(f(8), five);
        assert_eq!(f(1), [(1, false), (1, true)]);
        assert_eq!(f(3), [(1, false), (2, false), (3, false), (3, true)]);
        assert!(f(0).is_empty());
    }

    /// The sweep's rules (review 2, finding 4; round 2 item 3): a first
    /// failure is repeated, a second ends the series only after two step
    /// counts, and a count that failed once and passed on retry is never
    /// the highest clean pass.
    #[test]
    fn sweep_retry_and_slope_rules() {
        assert_eq!(next_step(false, 0, 1), Next::Step);
        assert_eq!(next_step(true, 1, 1), Next::Repeat);
        // Second failure at the first count: go on (a slope needs two).
        assert_eq!(next_step(true, 2, 1), Next::Step);
        assert_eq!(next_step(true, 2, 2), Next::End);
        let s = Series {
            motors: 2,
            reverse: false,
        };
        let row = |steps: u8, ok: bool, retry: bool| SweepRow {
            series: s,
            steps,
            pass: if ok { Ok(()) } else { Err("x".into()) },
            retry,
            typ_max: 0,
            typ_med: 0,
            fast_typ: 0,
            tick_max: 0,
            over: 0,
            entry_late: 0,
            late_steps: 0,
        };
        // 1 and 2 clean, 3 failed then passed on retry, 4 clean again, 5
        // fails twice: the clean pass is 2; 3 passed on retry only.
        let rows = [
            row(1, true, false),
            row(2, true, false),
            row(3, false, false),
            row(3, true, true),
            row(4, true, false),
            row(5, false, false),
            row(5, false, true),
        ];
        assert_eq!(series_result(&rows, &s), (Some(2), vec![3]));
        assert!(rows[3].line().contains("PASS-RETRY"), "{}", rows[3].line());
        assert!(rows[2].line().contains("FAIL "), "{}", rows[2].line());
        // Nothing clean at all.
        let rows = [row(1, false, false), row(1, true, true)];
        assert_eq!(series_result(&rows, &s), (None, vec![1]));
        // A different series' rows do not count.
        let other = Series {
            motors: 3,
            reverse: false,
        };
        assert_eq!(series_result(&rows, &other), (None, vec![]));
    }

    /// Review finding 3: the verdict fails on what the firmware treats as
    /// a failure (fault, lost tick, guard, typical over budget, positions)
    /// and not on single ticks over the period, which are data.
    #[test]
    fn sweep_verdict_fails_on_fault_loss_guard_or_budget_not_single_overruns() {
        let t = TickTiming::default();
        let ok = TickTiming {
            tick_typical: 344,
            tick_max: 519,
            ..TickTiming::default()
        };
        let mut v = HostView {
            exact: true,
            samples: vec![ok],
            ..HostView::default()
        };
        assert_eq!(verdict(400, &t, &t, &v), Ok(344));
        // 610 single overrunning ticks (profile b on 2026-11-30): a pass.
        let over = TickTiming {
            overruns: 610,
            ..TickTiming::default()
        };
        assert_eq!(verdict(400, &t, &over, &v), Ok(344));
        let row = SweepRow::of(
            Series {
                motors: 4,
                reverse: false,
            },
            3,
            false,
            400,
            &t,
            &over,
            &v,
        );
        assert_eq!((row.over, row.tick_max, row.typ_max), (610, 519, 344));
        assert!(row.line().contains("PASS"), "{}", row.line());
        v.samples[0].tick_typical = 351;
        assert!(
            verdict(400, &t, &t, &v)
                .unwrap_err()
                .contains("above the budget 350")
        );
        v.samples[0].tick_typical = 300;
        let t1 = TickTiming {
            lost: 1,
            tripped: true,
            ..TickTiming::default()
        };
        let e = verdict(400, &t, &t1, &v).unwrap_err();
        assert!(
            e.contains("guard tripped") && e.contains("1 motion ticks lost"),
            "{e}"
        );
        v.exact = false;
        assert!(verdict(400, &t, &t, &v).unwrap_err().contains("bit-exact"));
        v.exact = true;
        v.fault = Some(Fault {
            source: FaultSource::System,
            code: FaultCode::Late,
            severity: Severity::StopMotion,
            tick: 0,
            detail: 1832,
        });
        assert!(verdict(400, &t, &t, &v).unwrap_err().contains("Late"));
    }

    /// K-702: late, unplaced, dropped, desynced or gate-tripped steps on a
    /// precise-dma image, and burst catch-up, fail the run; `moved` and
    /// since-boot values that do not change do not.
    #[test]
    fn sweep_verdict_fails_on_step_output_counters() {
        let dma = |f: &dyn Fn(&mut DmaTiming)| {
            let mut t = TickTiming::default();
            t.dma.on = true;
            t.dma.late = 7; // since boot, unchanged
            f(&mut t.dma);
            t
        };
        let t0 = dma(&|_| {});
        let v = HostView {
            exact: true,
            samples: vec![TickTiming {
                tick_typical: 100,
                ..TickTiming::default()
            }],
            ..HostView::default()
        };
        assert!(verdict(400, &t0, &t0, &v).is_ok());
        let moved = dma(&|d| d.moved = 495);
        assert!(verdict(400, &t0, &moved, &v).is_ok());
        type Case<'a> = (&'a dyn Fn(&mut DmaTiming), &'a str);
        let cases: [Case; 5] = [
            (&|d| d.late += 50, "50 steps placed after their window"),
            (&|d| d.lost += 3, "3 steps not placed"),
            (&|d| d.dropped += 132, "132 steps dropped"),
            (&|d| d.desyncs += 1, "1 ring desyncs"),
            (&|d| d.gate_trips += 2, "2 gate trips"),
        ];
        for (f, want) in cases {
            let e = verdict(400, &t0, &dma(f), &v).unwrap_err();
            assert!(e.contains(want), "{e}");
        }
        let late = dma(&|d| d.late += 50);
        let row = SweepRow::of(
            Series {
                motors: 3,
                reverse: true,
            },
            22,
            false,
            400,
            &t0,
            &late,
            &v,
        );
        assert_eq!(row.late_steps, 50);
        assert!(row.line().contains("FAIL"), "{}", row.line());
        assert!(SWEEP_HEADER.contains("late-steps") && !SWEEP_HEADER.contains("late-max"));
        // Burst: the catch-up counter.
        let (b0, b1) = (
            TickTiming::default(),
            TickTiming {
                catch_up: 4,
                ..TickTiming::default()
            },
        );
        let e = verdict(400, &b0, &b1, &v).unwrap_err();
        assert!(e.contains("4 motor ticks still behind"), "{e}");
        assert!(verdict(400, &b1, &b1, &v).is_ok());
        // Timed output (precise-interrupt): lost steps fail (the device's
        // window value, no delta); late steps are shown, not judged.
        let pi = |late, lost| TickTiming {
            precise_interrupt: true,
            step_late_steps: late,
            step_lost: lost,
            catch_up: 9, // since boot, unchanged: not this image's measure
            ..TickTiming::default()
        };
        let (p0, p1) = (pi(0, 0), pi(12, 0));
        assert!(verdict(400, &p1, &p1, &v).is_ok());
        let row = SweepRow::of(
            Series {
                motors: 2,
                reverse: false,
            },
            5,
            false,
            400,
            &p0,
            &p1,
            &v,
        );
        assert_eq!(row.late_steps, 12);
        assert!(row.pass.is_ok());
        let e = verdict(400, &p0, &pi(0, 3), &v).unwrap_err();
        assert!(e.contains("3 steps lost"), "{e}");
    }

    /// Profile b over a simulated USB-like transmit path (`tx`), 10 s:
    /// the report and the device's tx_dropped count since boot.
    fn profile_b_over(tx: kiseki_sim::SimTx) -> (String, u32) {
        let (mut c, sim) = setup_tx(tx);
        let caps = c.identify().unwrap().caps;
        let mut o = opts("b");
        o.seconds = 10.0;
        let r = main(&mut c, &caps, &o).unwrap();
        let dropped = timing(&mut c, false).unwrap().tx_dropped;
        assert_stopped(&mut c, &caps);
        drop(c);
        sim.stop().unwrap();
        assert_eq!(r.len(), 1);
        (r[0].clone(), dropped)
    }

    /// Hardware bug (2026-11-29, SKR over USB): profile b (four motors)
    /// failed within seconds, motor 0 `SequenceGap` expected 77 got 78.
    /// Cause: the device dropped enqueue replies (8 transmit slots, a
    /// 250-request burst at the start) and the bench matched replies by
    /// seq alone, so a stale entry took a reply 256 requests later and
    /// credited another motor's completions: the host overfilled motor
    /// 0's queue. Before the fix this test failed with exactly that fault
    /// (detail 0x4D004E). On the old transmit path replies are still lost;
    /// the host now matches them in order and the profile runs bit-exact.
    #[test]
    fn profile_b_survives_lost_replies_on_the_old_transmit_path() {
        let (r, dropped) = profile_b_over(OLD_TX);
        assert!(r.contains("fault: none; final positions bit-exact"), "{r}");
        assert!(dropped > 0, "the old path drops: {dropped}");
        assert!(!r.contains("enqueue replies lost (host count): 0\n"), "{r}");
    }

    /// The firmware's transmit path (reply reserve, the receive loop
    /// waiting for room): no reply is lost.
    #[test]
    fn profile_b_loses_no_reply_on_the_firmware_transmit_path() {
        let (r, _) = profile_b_over(kiseki_sim::SimTx::FIRMWARE);
        assert!(r.contains("fault: none; final positions bit-exact"), "{r}");
        assert!(r.contains("enqueue replies lost (host count): 0\n"), "{r}");
    }

    /// The print-mix recording runs at the device's motion tick rate: the
    /// same G-code recorded for a 20 kHz and a 5 kHz device (the G0 timed
    /// firmware) is the same motion in steps per second. Before the fix
    /// the recording always ran at 20 kHz, so a 5 kHz device replayed it
    /// at a quarter of the speed (a 10 kHz one at half).
    #[test]
    fn recording_runs_at_the_device_tick_rate() {
        let (mut c, sim) = setup(true);
        let fast = c.identify().unwrap().caps;
        drop(c);
        sim.stop().unwrap();
        let mut slow = fast;
        slow.motion_tick_ticks = fast.motion_tick_ticks * (hz(&fast) / 5000.0).round() as u32;
        assert_eq!(hz(&slow), 5000.0);
        let o = opts("b");
        let (a, b) = (record(&o, &fast).unwrap(), record(&o, &slow).unwrap());
        let at = |segs: &[WireSegment], ticks: u64| {
            let mut m = Mirror::new(0);
            for s in segs {
                m.push(s).unwrap();
            }
            m.position_at(ticks.min(m.total_ticks())).unwrap() as f64 / ONE
        };
        let mut moved = 0.0;
        for ((ma, sa), (mb, sb)) in a.motors.iter().zip(&b.motors) {
            assert_eq!(ma, mb);
            let secs = 0.4;
            let pa = at(sa, (secs * hz(&fast)) as u64);
            let pb = at(sb, (secs * hz(&slow)) as u64);
            assert!(
                (pa - pb).abs() <= 2.0 + 0.02 * pa.abs(),
                "motor {ma}: {pa} steps at 20 kHz, {pb} at 5 kHz"
            );
            moved += pa.abs();
        }
        assert!(moved > 100.0, "{moved}");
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
