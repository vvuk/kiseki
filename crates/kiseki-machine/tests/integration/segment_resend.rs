// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A segment request lost on the way to a device while a run streams
//! (`docs/protocol.md` "Streams (per motor)"), on the simulator in virtual
//! time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use kiseki_proto::{EndpointId, Enqueue, EnqueueSegment, WireKey};
use kiseki_sim::RequestFate;

const CONFIG: &str = "ender3-skr-mini-test-fixture.kdl";

/// Homed at 5 mm.
fn ready() -> (Machine, SimPrinter) {
    let (m, sim) = bring_up(&config(CONFIG), &sim_opts([100.0, 100.0, 20.0]));
    m.home(&[]).unwrap();
    m.move_to([None, None, Some(5.0)], 5.0).unwrap();
    m.take_warnings();
    (m, sim)
}

/// Queue a zigzag in which X, Y and E move.
fn queue(m: &Machine) -> Result<(), MachineError> {
    let mut e = m.queued_pose().unwrap()[3];
    for i in 0..60 {
        let x = 30.0 + 150.0 * f64::from(i % 2);
        e += 2.0;
        m.queue_move(
            [Some(x), Some(30.0 + 2.0 * f64::from(i)), None],
            Some(e),
            150.0,
        )?;
    }
    m.wait_idle()
}

#[test]
fn a_lost_segment_is_logged_with_the_link_counters() {
    let (m, sim) = ready();
    m.set_extrusion_guard(std::sync::Arc::new(AllowExtrusion));
    let mut n = 0;
    sim.device(0)
        .hook_requests(Some(Box::new(move |key: WireKey, body: &[u8]| {
            if key == Enqueue::REQ_ID {
                let s: EnqueueSegment = kiseki_proto::decode(body).unwrap();
                n += usize::from(s.motor == 0);
                if n == 20 {
                    n += 1;
                    return RequestFate::Lose;
                }
            }
            RequestFate::Pass
        })));
    queue(&m).unwrap_err();
    let w = m.take_warnings().join("\n");
    assert!(w.contains("lost on the link"), "{w}");
    assert!(w.contains("device line errors: overrun 0"), "{w}");
}
