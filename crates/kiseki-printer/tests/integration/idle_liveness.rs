// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-ah7s through the daemon (replaces the standalone path's
//! `kiseki-cli/tests/interactive_liveness.rs`, removed in slice 6 of
//! `docs/binaries-proposal.md`): a daemon whose client has enabled the
//! motors and then sends nothing keeps them enabled past many host-loss
//! timeouts. On a bare config (no heater, sensor, fan, LED or neopixel,
//! whose periodic `heater/set`/`pwm/set` would count as host traffic on
//! their own) with the shortest timeout (1 s), only the machine's
//! `kiseki/host/alive` lifeline can keep the device's timer from expiring.
//! The device-side gap measurements are in
//! `kiseki-machine/tests/integration/liveness.rs`; this test proves the daemon's
//! session does not stop that lifeline while it waits for a client.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{Call, StateDoc, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions};
use std::path::Path;
use std::time::Duration;

fn bare_config() -> PrinterConfig {
    let mut cfg = PrinterConfig::load(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../configs/printers/ender3-skr-mini-test-fixture.kdl"),
        &LoadOptions::default(),
    )
    .unwrap();
    cfg.heaters.clear();
    cfg.sensors.clear();
    cfg.fans.clear();
    cfg.leds.clear();
    cfg.neopixels.clear();
    for d in &mut cfg.devices {
        d.host_loss_timeout = kiseki_config::HostLossTimeout::Millis(1_000);
    }
    cfg
}

fn machine_state(d: &StateDoc) -> String {
    d.machine
        .as_ref()
        .map_or_else(String::new, |m| m.state.clone())
}

#[test]
fn an_idle_daemon_holds_the_enabled_drivers_past_the_host_loss_timeout() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("printer-idle-liveness-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = kiseki_time::World::new(3);
    let (source, _sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed: 3,
        ..SimOptions::default()
    });
    let opts = DaemonOptions::new("ender3-bare", Ok(bare_config()), source, &dir);
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let c = daemon.handle().client();
    let d = c
        .wait_state(Duration::from_secs(30), |d| {
            d.summary != Summary::Connecting
        })
        .expect("bring-up");
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    c.call(Call::MachineEnable).unwrap();
    assert_eq!(machine_state(&c.state().unwrap()), "ready");
    // Nothing is sent for 30 host-loss timeouts.
    for s in 0..30 {
        clock.sleep(Duration::from_secs(1));
        let d = c.state().unwrap();
        assert_eq!(machine_state(&d), "ready", "after {} s: {d:?}", s + 1);
        assert_eq!(d.last_error, None, "after {} s", s + 1);
    }
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
