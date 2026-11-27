// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Real-time relay priority is never requested for a simulated world, even
//! when the options ask for it (the CLI asks for it on real devices).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_host::relay::{DEFAULT_RT_PRIORITY, HubConfig};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;

#[test]
fn simulated_links_never_request_realtime() {
    let _s = serial();
    let cfg = config("ender3-skr-mini.kdl");
    // The config default is "requested" (for real devices).
    assert!(cfg.machine.realtime_priority);
    assert_eq!(HubConfig::realtime().rt_priority, Some(DEFAULT_RT_PRIORITY));
    assert_eq!(MachineOptions::default().hub.rt_priority, None);
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([20.0, 20.0, 3.0])).unwrap();
    let opts = MachineOptions {
        hub: HubConfig::realtime(),
        ..MachineOptions::default()
    };
    let m = Machine::start(cfg, links, opts).unwrap();
    assert!(m.rt_status().is_empty(), "{:?}", m.rt_status());
    drop(m);
    sim.stop();
}
