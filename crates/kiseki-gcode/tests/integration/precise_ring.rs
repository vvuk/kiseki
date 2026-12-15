// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise-ring step output end to end (`docs/g0-precise-ring-proposal.md`,
//! K-736): the Ender 3 example on a simulated device at 5 kHz with the
//! precise-ring back end (the firmware's merger, event ring and player
//! on a simulated counter), the scenarios of `timed.rs`: homing, a
//! constant speed move and a real print fragment, in virtual time.
//! Checked as for precise-interrupt: positions bit-exact (motors = host
//! mirror = targets), every step in its own sample's window, within the
//! chord bound of the ideal trajectory, uniform cruise intervals; nothing
//! lost; an ordinary halt plays out, a lock-out drops and counts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use super::timed::{check_timed, halt_plays_out, lock_out_drops, scenario, scenario_with};
use kiseki_sim::{SimStepOutput, SimTimedSpec};

const RING: SimStepOutput = SimStepOutput::PreciseRing(SimTimedSpec::G0);

/// The merger's statistics, after the checks every scenario shares:
/// nothing lost, every pushed step played.
fn ring_stats(t: &super::timed::Outcome) -> kiseki_sim::MergeStats {
    let st = t.out.timed_stats.unwrap();
    let r = st.ring.expect("precise-ring statistics");
    println!("ring merge {r:?}\nring play {:?}", st.play);
    assert_eq!(r.lost, 0, "{r:?}");
    assert_eq!(st.play.steps, r.steps, "every pushed step played");
    r
}

#[test]
fn ring_steps_end_to_end_at_5_khz() {
    let t = scenario(RING);
    let _ = check_timed(&t, 0);
    let s = ring_stats(&t);
    // Within the advertised limit the event budget is never reached.
    assert_eq!(s.coarse, 0);
    assert!(s.events_max > 0);
}

/// Dense cubic segments (0.1 mm chords) on the ring: bit-exact, in the
/// windows, within the chord bound, none lost.
#[test]
fn ring_steps_of_cubic_segments_are_bit_exact() {
    let t = scenario_with(RING, 0.1);
    assert!(t.cubics > 50, "{} cubic segments", t.cubics);
    let _ = check_timed(&t, 0);
    let _ = ring_stats(&t);
}

/// Every player entry 20 us late: the pins carry every step, in its
/// window shifted by the lateness, within the bound, nothing lost.
#[test]
fn ring_steps_with_a_late_player() {
    let t = scenario(SimStepOutput::PreciseRing(SimTimedSpec {
        handler_late: Some(200),
        ..SimTimedSpec::G0
    }));
    let _ = check_timed(&t, 200);
    let _ = ring_stats(&t);
}

/// An ordinary halt mid-move: the events already in the ring play out,
/// nothing dropped, the pins end where the device reports the motors.
#[test]
fn ring_halt_lets_pending_steps_play_out() {
    halt_plays_out(RING, 19);
}

/// A lock-out mid-move: the ring's events and the staged entries are
/// dropped and counted; pins + dropped = every step counted.
#[test]
fn ring_lock_out_drops_pending_steps() {
    lock_out_drops(
        SimStepOutput::PreciseRing(SimTimedSpec {
            handler_late: Some(100),
            ..SimTimedSpec::G0
        }),
        21,
    );
}
