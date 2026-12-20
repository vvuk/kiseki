// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A hotend on the device that streams its accelerometer, over a CAN link
//! that drains slower than the stream's share (delta review D1 of
//! ksk-qrcv): the CoreXY
//! with the EBB36 toolhead (`configs/sim/corexy-accel-ebb36.kdl`), the
//! toolhead's transmit queue drained as the firmware's CAN path
//! (`kiseki_sim::SimTx::firmware_can`), the sensor 10 % fast.
//!
//! * The host holds the hotend at 200 °C through a whole 120 s stream,
//!   its readings never more than [`READING_GAP`] apart; every sample is
//!   taken or counted lost. At the rate that fits the link, extruder moves
//!   (motors on the streaming device) run through it without an underrun
//!   (where the stream outruns the link, `kiseki-host/tests/accel_can_share.rs`
//!   shows the motor queue's Credits are not starved; the machine's queue
//!   refuses moves then, its clock model of the device being too poor,
//!   13.1).
//! * The host's and the device's supervision of that hotend react to a
//!   fault injected during a stream by the same rule as without one, at
//!   most [`STREAM_DELAY`] later.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_host::accel::{AccelEnd, AccelStream};
use kiseki_machine::sim::{HeaterReportTrace, SimPrinter};
use kiseki_machine::{Machine, State, TempWait};
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate, AccelStatus};
use kiseki_sim::{ChannelFault, SimAccelSpec, SimTx};
use kiseki_thermal::monitor::MonitorParams;
use std::time::{Duration, Instant};

/// The thermal report period (250 ms) plus the bound
/// `kiseki-host/tests/accel_can_share.rs` holds a report's delay to behind
/// a stream (50 ms), plus this test's 50 ms polling step.
const READING_GAP: Duration = Duration::from_millis(350);

/// The extra delay a stream may add to a supervision rule's reaction: the
/// reports' 50 ms bound.
const STREAM_DELAY: Duration = Duration::from_millis(50);

struct Rig {
    m: Machine,
    sim: SimPrinter,
    /// The toolhead device (accelerometer and hotend).
    dev: usize,
    rate: AccelRate,
}

/// `bit_rate`: the toolhead's CAN bus; `drain`: the bit rate its transmit
/// path is drained at.
fn rig(bit_rate: u32, drain: u32, rate: AccelRate) -> Rig {
    let mut cfg = config("corexy-accel-ebb36.kdl");
    let dev = cfg.accelerometers[0].device;
    cfg.devices[dev].can_bitrate = Some(bit_rate);
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.accel_spec = Some(SimAccelSpec {
        rate_error: 0.10,
        ..SimAccelSpec::default()
    });
    so.tx_can = Some(SimTx::firmware_can(drain));
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    assert_eq!(
        cfg.heaters
            .iter()
            .find(|h| h.name == "hotend")
            .unwrap()
            .output
            .device,
        dev
    );
    Rig { m, sim, dev, rate }
}

impl Rig {
    fn clock(&self) -> kiseki_time::Clock {
        self.sim.clock().clone()
    }

    fn heat(&self, target: f64) {
        self.m.set_temperature("hotend", target).unwrap();
        self.m
            .wait_temperature("hotend", TempWait::for_heater(false))
            .unwrap();
    }

    /// Configure and start a stream of `secs`; a fresh assembler for it.
    fn start(&self, secs: u16) -> AccelStream {
        let (dev, rate) = (self.dev, self.rate);
        let now = self.clock().now();
        self.m.with_devices(|d, _| {
            let dv = &mut d[dev];
            dv.client
                .configure_accel(&AccelConfig {
                    accel: 0,
                    kind: AccelKind::Adxl345,
                    rate,
                    range: AccelRange::G16,
                })
                .unwrap();
            let near = dv.clock.tick_at(now);
            let id = dv.client.accel_start(0, secs).unwrap();
            AccelStream::new(0, near).with_stream(id)
        })
    }

    fn take(&self, s: &mut AccelStream) {
        let dev = self.dev;
        self.m.with_devices(|d, _| {
            let _ = d[dev].client.pump(Duration::ZERO);
            for b in d[dev].client.take_accel() {
                s.push(&b).unwrap();
            }
            assert_eq!(d[dev].client.accel_batches_dropped(), 0);
        });
    }

    fn hotend(&self) -> kiseki_machine::HeaterStatus {
        self.m
            .temperatures()
            .into_iter()
            .find(|h| h.name == "hotend")
            .unwrap()
    }

    fn faulted(&self) -> Option<String> {
        match self.m.state() {
            State::Faulted(r) => Some(r),
            _ => None,
        }
    }
}

/// What a held stream measured.
#[derive(Debug)]
struct Held {
    min: f64,
    max: f64,
    reading_gap: Duration,
    readings: u64,
    extruded: f64,
    taken: u64,
    lost: u64,
    device_dropped: u64,
    pushed: u64,
}

fn hold_through_a_stream(bit_rate: u32, drain: u32, rate: AccelRate, extrude: bool) -> Held {
    let r = rig(bit_rate, drain, rate);
    let clock = r.clock();
    r.heat(200.0);
    clock.sleep(Duration::from_secs(5));
    let mut s = r.start(120);
    let t0 = clock.now();
    let (mut min, mut max) = (f64::MAX, f64::MIN);
    let samples = |r: &Rig| r.hotend().hold.map_or(0, |h| h.samples);
    let first = samples(&r);
    let (mut last_n, mut last_at, mut gap) = (first, clock.now(), Duration::ZERO);
    let mut e = 0.0;
    let mut next_move = t0 + Duration::from_secs(2);
    while clock.elapsed(t0) < Duration::from_secs(121) {
        clock.sleep(Duration::from_millis(50));
        r.take(&mut s);
        let h = r.hotend();
        let n = h.hold.map_or(0, |h| h.samples);
        let now = clock.now();
        if n != last_n {
            gap = gap.max(now - last_at);
            last_n = n;
            last_at = now;
        }
        let t = h.temp.unwrap();
        min = min.min(t);
        max = max.max(t);
        assert_eq!(r.faulted(), None, "after {:?}", clock.elapsed(t0));
        // Extruder moves on the streaming device every 10 s: 10 mm at
        // 5 mm/s (2 s of streamed segments, Credits from the toolhead).
        if extrude && now >= next_move && clock.elapsed(t0) < Duration::from_secs(110) {
            e += 10.0;
            r.m.queue_move([None, None, None], Some(e), 5.0).unwrap();
            next_move += Duration::from_secs(10);
        }
    }
    r.m.wait_idle().unwrap();
    gap = gap.max(clock.now() - last_at);
    r.take(&mut s);
    assert_eq!(s.ended(), Some(AccelEnd::Device(AccelStatus::TimeLimit)));
    assert_eq!(r.faulted(), None);
    let pushed = r.sim.accel().unwrap().lock().unwrap().pushed().len() as u64;
    Held {
        min,
        max,
        reading_gap: gap,
        readings: samples(&r) - first,
        extruded: e,
        taken: s.samples().len() as u64,
        lost: s.lost(),
        device_dropped: s.gaps().iter().map(|g| g.device_dropped).sum(),
        pushed,
    }
}

/// The stream outruns the toolhead's CAN path, the sensor 10 % fast:
/// 3200 Hz on 1 Mbit/s and 1600 Hz on 500 kbit/s drained by the firmware's
/// path (about 3700 and 1850 frames/s against 4000 and 2000), and 1600 Hz
/// on a 1 Mbit/s bus of which the toolhead gets 500 kbit/s (others'
/// traffic). No moves: while the stream fills its link, every reply waits
/// behind up to three batches, the host's clock model of the device
/// exceeds its limit and the queue refuses any move, on any board (13.1).
/// On the slow list.
#[test]
fn the_hotend_holds_through_a_120_s_stream_that_outruns_the_can_path() {
    for (bit_rate, drain, rate) in [
        (1_000_000, 1_000_000, AccelRate::Hz3200),
        (500_000, 500_000, AccelRate::Hz1600),
        (1_000_000, 500_000, AccelRate::Hz1600),
    ] {
        let h = hold_through_a_stream(bit_rate, drain, rate, false);
        println!(
            "{} Hz, {bit_rate} bit/s drained at {drain}: {h:?}",
            rate.hz()
        );
        check(&h);
        assert!(h.lost > 0, "the path cannot carry it: {h:?}");
    }
}

/// 1600 Hz on 1 Mbit/s, the CAN rate known to fit (13.1): the hotend held
/// and 110 mm extruded on the toolhead's own motor through the 120 s
/// stream, the sensor 10 % fast, no sample lost.
#[test]
fn extruder_moves_on_the_streaming_toolhead_run_through_a_stream_that_fits() {
    let h = hold_through_a_stream(1_000_000, 1_000_000, AccelRate::Hz1600, true);
    println!("1600 Hz, 1 Mbit/s, extruding: {h:?}");
    check(&h);
    assert!(h.extruded >= 100.0, "{h:?}");
    assert_eq!(h.lost, 0, "{h:?}");
}

fn check(h: &Held) {
    assert!(h.min > 196.0 && h.max < 204.0, "{h:?}");
    assert!(h.reading_gap <= READING_GAP, "{h:?}");
    // About 480 reports in 120 s.
    assert!(h.readings >= 470, "{h:?}");
    assert_eq!(h.taken + h.lost, h.pushed, "{h:?}");
    assert_eq!(h.lost, h.device_dropped, "{h:?}");
}

/// One fault injection: the time to the machine fault and its reason,
/// and every hotend report as the host's supervision processed it.
struct Injected {
    dt: Duration,
    why: String,
    /// Hotend reports from bring-up to the fault.
    reports: Vec<HeaterReportTrace>,
    /// Host instants of the stream's start (or where it would start) and
    /// of the injection.
    started: Instant,
    injected: Instant,
    /// Host instant the machine fault was seen.
    faulted: Instant,
    /// The device's report-tick jitter bound, s: a report's tick is late
    /// on its schedule by less than this.
    jitter: f64,
}

/// `b - a` in seconds, signed.
fn since(a: Instant, b: Instant) -> f64 {
    if b >= a {
        (b - a).as_secs_f64()
    } else {
        -(a - b).as_secs_f64()
    }
}

/// Heat to 200 °C, start a 60 s stream at 3200 Hz on 1 Mbit/s if
/// `stream`, inject `f` 2 s later; the heater is off afterwards.
fn inject(stream: bool, f: impl Fn(&mut kiseki_sim::SimThermal)) -> Injected {
    let r = rig(1_000_000, 1_000_000, AccelRate::Hz3200);
    let clock = r.clock();
    // The device runs its thermal chore every `chore_spacing(Thermal)`
    // motion ticks, and a report carries the tick of the chore that sent
    // it (`kiseki_fw_core::thermal`): late on its schedule by less than
    // that many motion ticks.
    let jitter = r.m.with_devices(|d, _| {
        let c = &d[r.dev].info.caps;
        f64::from(kiseki_fw_core::chore_spacing(
            kiseki_fw_core::Chore::Thermal,
        )) * f64::from(c.motion_tick_ticks)
            / f64::from(c.tick_rate_hz)
    });
    let _ = r.m.sim_heater_report_trace(true);
    r.heat(200.0);
    let started = clock.now();
    let mut s = stream.then(|| r.start(60));
    clock.sleep(Duration::from_secs(2));
    if let Some(s) = &mut s {
        r.take(s);
        assert!(!s.samples().is_empty() && s.ended().is_none());
    }
    f(&mut r.sim.device(r.dev).thermal().lock().unwrap());
    let injected = clock.now();
    let why = loop {
        if let Some(w) = r.faulted() {
            break w;
        }
        assert!(
            clock.elapsed(injected) < Duration::from_secs(120),
            "no fault within 120 s"
        );
        clock.sleep(Duration::from_millis(10));
    };
    let faulted = clock.now();
    let dt = clock.elapsed(injected);
    let reports =
        r.m.sim_heater_report_trace(false)
            .into_iter()
            .filter(|t| t.heater == "hotend" && t.at <= faulted)
            .collect();
    clock.sleep(Duration::from_millis(2100));
    let th = r.sim.device(r.dev).thermal();
    assert!(!th.lock().unwrap().heater_on[0], "heater still driven");
    Injected {
        dt,
        why,
        reports,
        started,
        injected,
        faulted,
        jitter,
    }
}

impl Injected {
    /// Each report's delay, s: its host instant less its device time, less
    /// the least such difference before the stream (the link's own
    /// latency).
    fn delays(&self) -> Vec<f64> {
        let lag = |t: &HeaterReportTrace| since(self.injected, t.at) - t.device_time;
        let base = self
            .reports
            .iter()
            .filter(|t| t.at < self.started)
            .map(lag)
            .fold(f64::INFINITY, f64::min);
        assert!(base.is_finite(), "no report before the stream");
        self.reports.iter().map(|t| lag(t) - base).collect()
    }

    /// Index of the first report from the injection on.
    fn window_start(&self) -> usize {
        self.reports
            .iter()
            .position(|t| t.at >= self.injected)
            .unwrap_or(self.reports.len())
    }

    /// Index of the report that raised the alarm, if one did.
    fn alarm_report(&self) -> Option<usize> {
        self.reports.iter().position(|t| t.alarm.is_some())
    }

    /// "Falling while heating" on the report that raised the alarm: the
    /// grace window (device time since hard heating began, as the host's
    /// monitor counts it) at the report before it and at it, the device
    /// times of those two reports, and the device time hard heating began.
    fn fall_windows(&self, max_power: f64) -> [f64; 5] {
        let hard = MonitorParams::hotend().heating_duty * max_power;
        // The trace keeps a `process` call's first alarm only; another
        // alarm first in the same call leaves none here and this fails.
        let k = self.alarm_report().expect("no report raised the alarm");
        let t0 = (0..=k)
            .rev()
            .take_while(|&i| self.reports[i].applied >= hard)
            .last()
            .map(|i| self.reports[i].device_time)
            .expect("the alarm report was not heating hard");
        let dev = |i: usize| self.reports[i].device_time;
        [dev(k - 1) - t0, dev(k) - t0, dev(k - 1), dev(k), t0]
    }
}

/// The fault's text without its numbers (the rule and its subject).
fn rule_text(why: &str) -> String {
    why.chars()
        .filter(|c| !c.is_ascii_digit() && *c != '.' && *c != '-')
        .collect()
}

/// Each fault is injected on the same rig without and with a stream, and
/// the stream must change nothing the supervision relies on:
///
/// 1. every hotend report from the injection to the fault reaches the
///    host's supervision at most [`STREAM_DELAY`] later with the stream
///    than the same report (matched by its device time, so a dropped or
///    reordered report fails) without it, starting at the first report
///    the run without the stream processed after the injection;
/// 2. the same rule raises the same fault, and its alarm report becomes
///    the machine fault at most [`STREAM_DELAY`] later with the stream;
/// 3. the reaction differs by at most [`STREAM_DELAY`], or by exactly one
///    report period (within [`STREAM_DELAY`]) where a grace window decides:
///    "falling while heating" fires on the first report whose window
///    (device time since hard heating began) reaches `fall_grace`, a whole
///    number of report periods. A report tick is late on its schedule by
///    up to the device's jitter bound, so the report that ends the window
///    can fall short of `fall_grace` by less than that and the rule fires
///    one report later, with or without a stream: which run that hits is
///    phase, not delay (K-855). That case is accepted only when the
///    recorded windows show it: hard heating began at the same report in
///    both runs, the later run's report before its detection fell short
///    by less than the jitter, and the earlier run detected at that same
///    report.
///
/// The generic bounds of `thermal.rs::fault_injection_ends_with_heaters_off`
/// would not do: a stream that starved the reports stays inside them
/// (review N1 of ksk-dq4h). On the slow list.
#[test]
fn supervision_of_the_streaming_toolheads_hotend_reacts_in_its_normal_time() {
    type Fault = fn(&mut kiseki_sim::SimThermal);
    // A shorted sensor reads as a very hot one: the report that catches it
    // first decides between the sensor rules and `OverTemp`, which depends
    // on the phase of the reports against the injection (so on how long the
    // homing before took).
    let sensor: &[&str] = &["SensorRange", "SensorJump", "OverTemp"];
    let falling: &[&str] = &["while the heater ran at full power"];
    let cases: [(&str, Fault, &[&str]); 5] = [
        (
            "sensor open",
            |t| t.channel_fault[0] = Some(ChannelFault::Open),
            sensor,
        ),
        (
            "sensor short",
            |t| t.channel_fault[0] = Some(ChannelFault::Short),
            sensor,
        ),
        ("sensor detached", |t| t.plants[0].detached = true, falling),
        ("heater disconnected", |t| t.disconnected[0] = true, falling),
        ("heater stuck on", |t| t.stuck_on[0] = true, &["stuck on"]),
    ];
    let max_power = config("corexy-accel-ebb36.kdl")
        .heaters
        .iter()
        .find(|h| h.name == "hotend")
        .unwrap()
        .max_power;
    for (name, f, expected) in cases {
        let base = inject(false, f);
        let with = inject(true, f);
        println!(
            "{name}: {:?} without a stream, {:?} with: {}",
            base.dt, with.dt, with.why
        );
        compare(name, expected, &base, &with, max_power);
    }
}

/// The three checks of the test above for one fault.
fn compare(name: &str, expected: &[&str], base: &Injected, with: &Injected, max_power: f64) {
    let period = 1.0 / f64::from(kiseki_fw_core::thermal::REPORT_HZ);
    let bound = STREAM_DELAY.as_secs_f64();
    // 2. The same rule, the same fault.
    let rule = |w: &str| {
        expected
            .iter()
            .position(|e| w.contains(e))
            .unwrap_or_else(|| panic!("{name}: {w}"))
    };
    assert_eq!(
        rule(&base.why),
        rule(&with.why),
        "{name}: {} / {}",
        base.why,
        with.why
    );
    assert_eq!(
        rule_text(&base.why),
        rule_text(&with.why),
        "{name}: not the same fault"
    );
    // 1. Report by report, by device time, up to the earlier fault.
    let (bd, wd) = (base.delays(), with.delays());
    let end = |r: &Injected| {
        r.reports
            .last()
            .map_or(f64::NEG_INFINITY, |t| t.device_time)
    };
    let last = end(base).min(end(with));
    let (mut compared, mut worst) = (0, f64::NEG_INFINITY);
    // The stream run's comparison starts at the base run's first report
    // after the injection, found by device time: the stream may push that
    // report (or the one before) across the injection instant.
    let first = base.window_start();
    let in_window = |b: &&HeaterReportTrace| b.device_time <= last + with.jitter;
    let with_first = base
        .reports
        .get(first)
        .filter(in_window)
        .map_or(with.reports.len(), |b| {
            with.reports
                .iter()
                .position(|w| (w.device_time - b.device_time).abs() < period / 2.0)
                .unwrap_or_else(|| {
                    panic!(
                        "{name}: the report at {:.4} s is missing with the stream",
                        b.device_time
                    )
                })
        });
    for (i, j) in (first..base.reports.len()).zip(with_first..) {
        let b = &base.reports[i];
        if !in_window(&b) {
            break;
        }
        // The stream run's next report must be this one: no report
        // missing, none out of order.
        let w = with.reports.get(j).unwrap_or_else(|| {
            panic!(
                "{name}: the report at {:.4} s is missing with the stream",
                b.device_time
            )
        });
        assert!(
            (w.device_time - b.device_time).abs() < period / 2.0,
            "{name}: report at {:.4} s without the stream, next with it at {:.4} s",
            b.device_time,
            w.device_time
        );
        if j > 0 {
            let p = &with.reports[j - 1];
            assert!(
                p.device_time < w.device_time && p.at <= w.at,
                "{name}: reordered"
            );
        }
        assert!(
            wd[j] <= bd[i] + bound,
            "{name}: the report at {:.4} s reached supervision {:.1} ms late with the stream, {:.1} ms without",
            b.device_time,
            wd[j] * 1e3,
            bd[i] * 1e3
        );
        worst = worst.max(wd[j] - bd[i]);
        compared += 1;
    }
    println!(
        "{name}: {compared} reports compared, the stream's worst extra delay {:.1} ms",
        worst * 1e3
    );
    // The fault came within the window compared (or with no report in it,
    // a device fault).
    assert!(
        compared > 0 || since(base.injected, base.faulted) < period + bound,
        "{name}: no report compared"
    );
    // The alarm report to the machine fault: the stream adds at most
    // STREAM_DELAY there too (whichever report raised it).
    let alarm_to_fault = |r: &Injected| r.alarm_report().map(|k| since(r.reports[k].at, r.faulted));
    match (alarm_to_fault(base), alarm_to_fault(with)) {
        (Some(b), Some(w)) => assert!(
            w <= b + bound,
            "{name}: the alarm became a machine fault {:.1} ms after its report with the stream, {:.1} ms without",
            w * 1e3,
            b * 1e3
        ),
        (b, w) => assert!(
            b.is_none() && w.is_none(),
            "{name}: a hotend report raised the alarm in one run only"
        ),
    }
    // 3. The reaction.
    let diff = with.dt.as_secs_f64() - base.dt.as_secs_f64();
    if diff.abs() <= bound {
        return;
    }
    assert!(
        (diff.abs() - period).abs() <= bound && falling_rule(&base.why),
        "{name}: {:?} with a stream, {:?} without: {}",
        with.dt,
        base.dt,
        with.why
    );
    let (later, earlier) = if diff > 0.0 {
        (with, base)
    } else {
        (base, with)
    };
    let grace = MonitorParams::hotend().fall_grace;
    let [short, fired, missed_at, _, t0] = later.fall_windows(max_power);
    let [_, e_fired, _, e_at, e_t0] = earlier.fall_windows(max_power);
    // The same inputs: hard heating began at the same report in both runs.
    assert!(
        (t0 - e_t0).abs() < later.jitter + earlier.jitter,
        "{name}: hard heating began at {t0:.4} s in the later run, at {e_t0:.4} s in the earlier one"
    );
    assert!(
        fired >= grace && short < grace && grace - short < later.jitter,
        "{name}: one report period {} with the stream, but the later run's window at the report before its fault was {short:.4} s (grace {grace} s, jitter {:.4} s)",
        if diff > 0.0 { "later" } else { "earlier" },
        later.jitter
    );
    assert!(
        (e_at - missed_at).abs() < later.jitter.max(earlier.jitter) && e_fired >= grace,
        "{name}: the earlier run fired at the report at {e_at:.4} s, not at the one the later run missed ({missed_at:.4} s)"
    );
}

fn falling_rule(why: &str) -> bool {
    why.contains("while the heater ran at full power")
}

/// Report loss: the toolhead goes silent during a stream; its heater
/// command deadline turns the hotend off (2 s after the last report the
/// host answered, `docs/thermal.md`: within 2.25 s), as without a stream.
#[test]
fn a_silent_streaming_toolhead_turns_its_hotend_off_by_its_deadline() {
    let r = rig(1_000_000, 1_000_000, AccelRate::Hz3200);
    let clock = r.clock();
    r.heat(200.0);
    let mut s = r.start(60);
    clock.sleep(Duration::from_secs(2));
    r.take(&mut s);
    let th = r.sim.device(r.dev).thermal();
    // The hotend is being driven (its hold duty switches the output on in
    // every PWM period).
    let mut on_before = 0;
    for _ in 0..200 {
        on_before += usize::from(th.lock().unwrap().heater_on[0]);
        clock.sleep(Duration::from_millis(5));
    }
    assert!(on_before > 0, "the hotend was never on before");
    r.sim.device(r.dev).mute(true);
    let t0 = clock.now();
    let (mut last_on, mut on_after) = (None, 0);
    while clock.elapsed(t0) < Duration::from_secs(4) {
        if th.lock().unwrap().heater_on[0] {
            last_on = Some(clock.now() - t0);
            on_after += 1;
        }
        clock.sleep(Duration::from_millis(5));
    }
    println!(
        "silent toolhead during a stream: on in {on_before} of 200 polls before, {on_after} after, last on {last_on:?} after"
    );
    let off = last_on.unwrap_or_default();
    assert!(off <= Duration::from_millis(2250) + STREAM_DELAY, "{off:?}");
}

/// `compare` on synthetic traces (K-855 review): what it must accept and
/// what it must reject.
mod compare_synthetic {
    use super::*;

    const WHY: &str = "heater `hotend`: temperature fell 3.1 °C while the heater ran at full power";
    const FALLING: &[&str] = &["while the heater ran at full power"];

    /// Reports at device times `dev(n)`, processed `lag(n)` s later on the
    /// host; hard heating from report `hard_from`; the alarm at report
    /// `alarm_at`, a machine fault `fault_lag` s after it. Stream start at
    /// 1 s, injection at 2 s (host time = device time + lag).
    fn run(
        dev: impl Fn(usize) -> f64,
        lag: impl Fn(usize) -> f64,
        hard_from: usize,
        alarm_at: usize,
        fault_lag: f64,
    ) -> Injected {
        // Any instant: the origin of these synthetic host times.
        let z = kiseki_time::World::new(1).now();
        let h = |s: f64| z + Duration::from_secs_f64(s);
        let reports: Vec<HeaterReportTrace> = (0..=alarm_at)
            .map(|i| HeaterReportTrace {
                heater: "hotend".into(),
                at: h(dev(i) + lag(i)),
                tick: 0,
                device_time: dev(i),
                applied: if i >= hard_from { 1.0 } else { 0.5 },
                alarm: (i == alarm_at).then(|| WHY.to_string()),
            })
            .collect();
        let faulted = reports.last().unwrap().at + Duration::from_secs_f64(fault_lag);
        let injected = h(2.0);
        Injected {
            dt: faulted - injected,
            why: WHY.into(),
            reports,
            started: h(1.0),
            injected,
            faulted,
            jitter: 0.0004,
        }
    }

    fn even(i: usize) -> f64 {
        i as f64 * 0.25
    }

    /// The boundary case of K-855: hard heating at the same report, the
    /// stream run's 20th report 0.3 ms short of the grace, so it fires
    /// one report later.
    #[test]
    fn a_grace_window_missed_by_tick_jitter_passes() {
        let base = run(
            |i| even(i) + if i >= 30 { 0.0001 } else { 0.0 },
            |_| 0.06,
            10,
            30,
            0.01,
        );
        let with = run(
            |i| even(i) + if i == 10 { 0.0003 } else { 0.0 },
            |_| 0.06,
            10,
            31,
            0.01,
        );
        compare("boundary", FALLING, &base, &with, 1.0);
    }

    /// Finding 1: the stream run starts hard heating a whole report later
    /// (a duty command a period late, which check 1 cannot see) and the
    /// base run fired one report past its first eligible one.
    #[test]
    #[should_panic(expected = "hard heating began at 2.7503 s in the later run, at 2.5000 s")]
    fn hard_heating_a_report_later_with_the_stream_fails() {
        let base = run(even, |_| 0.06, 10, 31, 0.01);
        let dev = |i: usize| {
            even(i)
                + match i {
                    0..=10 => 0.0,
                    11 => 0.0003,
                    _ => 0.0001,
                }
        };
        let with = run(dev, |_| 0.06, 11, 32, 0.01);
        compare("t0 shifted one period", FALLING, &base, &with, 1.0);
    }

    /// Finding 2: a report processed 5 ms before the injection without the
    /// stream and 5 ms after it with the stream (10 ms later, inside
    /// STREAM_DELAY).
    #[test]
    fn a_report_pushed_across_the_injection_passes() {
        let dev = |i: usize| even(i) + 0.185;
        let base = run(dev, |_| 0.06, 10, 31, 0.01);
        let with = run(dev, |i| if i == 7 { 0.07 } else { 0.06 }, 10, 31, 0.01);
        compare("straddle", FALLING, &base, &with, 1.0);
    }

    /// Review note 3: the stream run fires a report earlier (phase), but its
    /// alarm takes 260 ms longer to become a machine fault.
    #[test]
    #[should_panic(
        expected = "the alarm became a machine fault 270.0 ms after its report with the stream, 10.0 ms without"
    )]
    fn a_late_fault_after_the_alarm_fails() {
        let base = run(
            |i| even(i) + if i == 10 { 0.0003 } else { 0.0 },
            |_| 0.06,
            10,
            31,
            0.01,
        );
        let with = run(
            |i| even(i) + if i >= 30 { 0.0001 } else { 0.0 },
            |_| 0.06,
            10,
            30,
            0.27,
        );
        compare("late fault", FALLING, &base, &with, 1.0);
    }
}
