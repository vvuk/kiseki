// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Load-cell probing end to end against a simulated device in virtual
//! time: the simulated HX711 sees motor 0's travel past a contact point as
//! nozzle penetration. The host tares from streamed samples at rest, arms
//! the `LoadCell` trigger, runs the approach, and fits the contact from the
//! streamed force against the stepped-out position, which must match the
//! simulator's true contact once the host's sample delay matches the
//! simulated chip's; a mismatched delay moves the fitted contact by the
//! delay error times the probe speed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::load_cell::{
    FitLimits, assumed_sample_delay_s, config, delay_error_from_two_speeds, fit_contact,
    read_before_stop, tare,
};
use kiseki_host::motion::{decel_to_rest, segment_from_poly};
use kiseki_host::trigger::{Device, MotorMove, Outcome, TriggerSource, TriggeredMove, run};
use kiseki_host::{Client, World};
use kiseki_link::vlink::link_pair;
use kiseki_proto::*;
use kiseki_sim::{SimConfig, SimHandle, SimLoadCellFault, SimLoadCellSpec, spawn_virtual};
use std::sync::Arc;
use std::time::Duration;

/// Microsteps per mm of the simulated axis.
const STEPS_PER_MM: f64 = 800.0;
/// Contact after this many microsteps of travel (3 mm).
const CONTACT: f64 = 2400.0;
/// Motion ticks per second.
const MOTION_HZ: f64 = 20_000.0;
const THRESHOLD: u32 = 34_000;

struct Rig {
    dev: Device<kiseki_link::vlink::VirtualLink>,
    sim: SimHandle,
    clock: kiseki_host::Clock,
    /// The configured sample offset, device ticks.
    offset: u32,
}

/// A rig whose host assumes the sample delay `sample_delay_s` (`None`:
/// [`assumed_sample_delay_s`]).
fn rig(spec: SimLoadCellSpec, sample_delay_s: Option<f64>) -> Rig {
    let clock = World::new(7);
    let (h, d) = link_pair(&clock, 255, 0);
    let sim = spawn_virtual(
        d,
        SimConfig {
            load_cell: Some(spec),
            record_steps: true,
            initial_tick: 0xFFF0_0000,
            ..SimConfig::default()
        },
    );
    let outputs = sim.outputs_handle();
    let gap: kiseki_sim::GapFn = Arc::new(move || {
        let s = outputs
            .lock()
            .map_or(0, |o| o.steps.first().copied().unwrap_or(0));
        (CONTACT - s as f64) / STEPS_PER_MM
    });
    sim.load_cell().unwrap().lock().unwrap().gap = Some(gap);
    let mut dev = Device::connect(Client::new(h), 24).unwrap();
    kiseki_host::tmc2209::setup_all(
        &mut dev.client,
        &kiseki_host::tmc2209::Settings::new(0.11, 0.5),
    )
    .unwrap();
    dev.client.enable_motor(0, true).unwrap();
    let delay = sample_delay_s.unwrap_or_else(|| assumed_sample_delay_s(spec.rate_sps));
    let c = config(0, LoadCellGain::A128, spec.rate_sps, dev.clock.rate, delay);
    dev.client.configure_load_cell(&c).unwrap();
    dev.client.load_cell_stream(0, 1).unwrap();
    Rig {
        dev,
        sim,
        clock,
        offset: c.sample_offset_ticks,
    }
}

/// Samples streamed over the next `d` of virtual time.
fn collect(r: &mut Rig, d: Duration) -> Vec<LoadCellSample> {
    r.clock.sleep(d);
    r.dev.client.pump(Duration::from_millis(1)).unwrap();
    r.dev
        .client
        .take_load_cell()
        .into_iter()
        .flat_map(|b| b.samples.into_iter().take(usize::from(b.count)))
        .collect()
}

/// An approach of `travel` microsteps at `mm_s`.
fn approach(travel: u32, mm_s: f64) -> Vec<WireSegment> {
    let v = mm_s * STEPS_PER_MM / MOTION_HZ;
    let ramp = 100;
    let ticks = (f64::from(travel) / v) as u32;
    vec![
        segment_from_poly(0.0, v / f64::from(ramp), 0.0, ramp),
        segment_from_poly(v, 0.0, 0.0, ticks),
        decel_to_rest(v, ramp),
    ]
}

fn try_probe(
    r: &mut Rig,
    tare_v: i32,
    count: u8,
    mm_s: f64,
) -> Result<kiseki_host::trigger::TriggeredReport, kiseki_host::HostError> {
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 1 },
        vec![MotorMove {
            device: 0,
            motor: 0,
            segments: approach(4000, mm_s),
        }],
        TriggerSource {
            device: 0,
            condition: TriggerCondition::LoadCell {
                load_cell: 0,
                tare: tare_v,
                direction: LoadCellDirection::Positive,
                threshold: THRESHOLD,
                limit: 10 * THRESHOLD,
                count,
            },
        },
    );
    run(&mv, std::slice::from_mut(&mut r.dev), None)
}

fn probe(r: &mut Rig, tare_v: i32, count: u8, mm_s: f64) -> kiseki_host::trigger::TriggeredReport {
    try_probe(r, tare_v, count, mm_s).unwrap()
}

/// Position (µsteps) of motor 0 at device tick `t`, from the step log.
fn position_at(log: &[(Tick, u8, i32)], t: Tick) -> f64 {
    let base = log.first().map_or(t, |e| e.0);
    let at = t.wrapping_sub(base) as i32;
    log.iter()
        .filter(|e| e.1 == 0 && (e.0.wrapping_sub(base) as i32) <= at)
        .map(|e| f64::from(e.2))
        .sum()
}

/// One probe: tare, approach at `mm_s`, fit. The fitted contact's error,
/// µm; the deepest penetration, mm; the trigger position past the contact,
/// mm.
struct Probed {
    err_um: f64,
    pen: f64,
    past_mm: f64,
}

fn probe_and_fit(spec: SimLoadCellSpec, host_delay: Option<f64>, mm_s: f64) -> Probed {
    let mut r = rig(spec, host_delay);
    let rest = collect(&mut r, Duration::from_millis(300));
    let t = tare(&rest, 8, 4 * spec.noise as i64 + 1000).unwrap();
    let rep = probe(&mut r, t, 2, mm_s);
    assert_eq!(rep.outcome, Outcome::Triggered, "{rep:#?}");
    let after = collect(&mut r, Duration::from_millis(100));
    let pen = r.sim.load_cell().unwrap().lock().unwrap().max_penetration;
    let at = rep.motors[0].at_trigger.unwrap();
    let trig_mm = (at >> kiseki_motion_eval::FRAC_BITS) as f64 / STEPS_PER_MM;
    // The fit over the samples read before the stop, windowed from the
    // trigger position (what the machine layer knows), not the contact.
    let log = r.sim.outputs().step_log;
    let samples: Vec<LoadCellSample> = collect_all(rest, after);
    let stop = rep.stops[0].tick;
    let pts: Vec<(f64, f64)> = read_before_stop(&samples, r.offset, stop)
        .into_iter()
        .map(|(tick, v)| (position_at(&log, tick) / STEPS_PER_MM, f64::from(v - t)))
        .filter(|p| p.0 > trig_mm - 1.0)
        .collect();
    let f = fit_contact(&pts, &FitLimits::for_threshold(f64::from(THRESHOLD))).unwrap();
    let err_um = (f.position - CONTACT / STEPS_PER_MM) * 1000.0;
    println!(
        "{mm_s} mm/s: {f:?}, error {err_um:+.1} µm, penetration {pen:.3} mm, trigger {trig_mm:.3} mm"
    );
    Probed {
        err_um,
        pen,
        past_mm: trig_mm - CONTACT / STEPS_PER_MM,
    }
}

#[test]
fn probing_stops_past_the_contact_and_the_fit_finds_it() {
    // The simulated chip averages over one period and the host assumes
    // half a period: the delays agree (by construction: this checks the
    // plumbing, not the chip).
    let p = probe_and_fit(SimLoadCellSpec::default(), None, 3.0);
    // Threshold 0.1 mm, plus median and count: a few samples of 37.5 µm.
    assert!(p.pen > 0.1 && p.pen < 0.3, "penetration {} mm", p.pen);
    assert!(p.err_um.abs() < 10.0, "contact error {} µm", p.err_um);
    // The trigger-point reference alone is far worse: the nozzle travelled
    // past the contact before it fired.
    assert!(p.past_mm > 0.05, "trigger {} mm past", p.past_mm);
}

#[test]
fn drift_and_noise_leave_the_fit_close() {
    let p = probe_and_fit(
        SimLoadCellSpec {
            noise: 1500.0,
            drift_per_s: 3000.0,
            ..SimLoadCellSpec::default()
        },
        None,
        3.0,
    );
    assert!(p.err_um.abs() < 15.0, "contact error {} µm", p.err_um);
}

#[test]
fn a_wrong_sample_delay_is_an_offset_proportional_to_speed() {
    // The simulated chip averages over four periods (it stands for the
    // force two periods before the conversion ends, and rounds the knee
    // over four periods of travel); the host assumes half a period. The
    // fitted contact lies too deep by an amount proportional to the probe
    // speed: an effective delay error.
    let spec = SimLoadCellSpec {
        filter_periods: 4,
        ..SimLoadCellSpec::default()
    };
    let period = 1.0 / spec.rate_sps;
    let slow = probe_and_fit(spec, None, 3.0);
    let fast = probe_and_fit(spec, None, 6.0);
    assert!(slow.err_um > 20.0, "3 mm/s: {} µm", slow.err_um);
    assert!(
        (fast.err_um - 2.0 * slow.err_um).abs() < 10.0,
        "not proportional to speed: {} and {} µm",
        slow.err_um,
        fast.err_um
    );
    // Two speeds measure the delay error (the hardware test does this):
    // between half a period and the 1.5 periods of the pure delay.
    let e = delay_error_from_two_speeds(slow.err_um * 1e-3, 3.0, fast.err_um * 1e-3, 6.0).unwrap();
    assert!(e > 0.5 * period && e < 1.6 * period, "delay error {e} s");
    // With the measured delay the fit is right at both speeds.
    let delay = assumed_sample_delay_s(spec.rate_sps) + e;
    for v in [3.0, 6.0] {
        let fixed = probe_and_fit(spec, Some(delay), v);
        assert!(
            fixed.err_um.abs() < 10.0,
            "corrected, {v} mm/s: {} µm",
            fixed.err_um
        );
    }
}

fn collect_all(a: Vec<LoadCellSample>, b: Vec<LoadCellSample>) -> Vec<LoadCellSample> {
    // `a` was taken before the move; the move's samples were drained by
    // `run` into the client's batch queue and come with `b`.
    let mut v = a;
    v.extend(b);
    v
}

#[test]
fn a_missing_chip_refuses_to_arm() {
    let mut r = rig(SimLoadCellSpec::default(), None);
    let rest = collect(&mut r, Duration::from_millis(300));
    let t = tare(&rest, 8, 3000).unwrap();
    r.sim.load_cell().unwrap().lock().unwrap().fault = SimLoadCellFault::Missing;
    collect(&mut r, Duration::from_millis(100));
    let res = try_probe(&mut r, t, 2, 3.0);
    println!("{res:?}");
    assert!(
        matches!(
            res,
            Err(kiseki_host::HostError::Group(GroupError::LoadCellNotReady))
        ),
        "{res:?}"
    );
    assert_eq!(r.sim.outputs().steps[0], 0, "nothing moved");
}

#[test]
fn the_wrong_sign_is_caught_by_the_force_limit() {
    let mut r = rig(
        SimLoadCellSpec {
            sign: -1.0,
            ..SimLoadCellSpec::default()
        },
        None,
    );
    let rest = collect(&mut r, Duration::from_millis(300));
    let t = tare(&rest, 8, 3000).unwrap();
    let rep = probe(&mut r, t, 2, 3.0);
    let Outcome::Fault(f) = rep.outcome else {
        panic!("{rep:#?}");
    };
    assert_eq!(f.code, FaultCode::LoadCellForceLimit);
    assert_eq!(f.source, FaultSource::LoadCell(0));
    let pen = r.sim.load_cell().unwrap().lock().unwrap().max_penetration;
    // Limit 340 000 counts = 1 mm of this spring, plus the filter's lag.
    assert!(pen < 1.2, "penetration {pen} mm");
}

#[test]
fn a_batch_count_past_its_samples_is_clamped() {
    use kiseki_link::Link;
    let clock = World::new(3);
    let (h, mut d) = link_pair(&clock, 255, 0);
    let mut c = Client::new(h);
    let s = LoadCellSample {
        tick: 0,
        reading: LoadCellReading::Raw(1),
    };
    let b = LoadCellBatch {
        load_cell: 0,
        dropped: 0,
        count: 200,
        samples: [s; LOAD_CELL_BATCH_LEN],
    };
    let mut buf = [0u8; 64];
    let n = encode(&mut buf, LoadCellTopic::TOPIC_ID, 0, &b).unwrap();
    d.send(&buf[..n]).unwrap();
    c.pump(Duration::from_millis(1)).unwrap();
    let got = c.take_load_cell();
    assert_eq!(got.len(), 1);
    assert_eq!(usize::from(got[0].count), LOAD_CELL_BATCH_LEN);
}

/// Batches not taken in time are dropped past
/// [`kiseki_host::MAX_LOAD_CELL_BATCHES`]; the count is of their readings,
/// not of the batches.
#[test]
fn dropped_batches_count_their_readings() {
    use kiseki_link::Link;
    let clock = World::new(3);
    let (h, mut d) = link_pair(&clock, 255, 0);
    let mut c = Client::new(h);
    let s = LoadCellSample {
        tick: 0,
        reading: LoadCellReading::Raw(1),
    };
    let extra = 5;
    for i in 0..kiseki_host::MAX_LOAD_CELL_BATCHES + extra {
        // The oldest `extra` batches (dropped) hold 1, 2, 3, 4, 1 readings.
        let b = LoadCellBatch {
            load_cell: 0,
            dropped: 0,
            count: (i % LOAD_CELL_BATCH_LEN + 1) as u8,
            samples: [s; LOAD_CELL_BATCH_LEN],
        };
        let mut buf = [0u8; 64];
        let n = encode(&mut buf, LoadCellTopic::TOPIC_ID, 0, &b).unwrap();
        d.send(&buf[..n]).unwrap();
        c.pump(Duration::from_millis(1)).unwrap();
    }
    assert_eq!(c.take_load_cell().len(), kiseki_host::MAX_LOAD_CELL_BATCHES);
    assert_eq!(c.load_cell_readings_dropped(), 1 + 2 + 3 + 4 + 1);
}
