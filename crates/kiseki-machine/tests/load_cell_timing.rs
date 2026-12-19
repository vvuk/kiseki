// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The config loader's stop delay (which refuses a probe speed) and the
//! host's (from the device configuration it sends) are the same time, and
//! the loader's relay allowance is the host's keepalive timeout.

#![allow(clippy::unwrap_used)]

use kiseki_proto::LoadCellGain;

#[test]
fn the_config_and_host_stop_delays_agree() {
    for rate in [10.0, 80.0] {
        for count in [1, 2, 5, 16] {
            for delay in [
                kiseki_config::load_cell::assumed_sample_delay_s(rate),
                0.0,
                0.05,
                0.2,
            ] {
                let c = kiseki_host::load_cell::config(0, LoadCellGain::A128, rate, 8e6, delay);
                let host = kiseki_host::load_cell::stop_delay_s(&c, rate, 8e6, count);
                let cfg = kiseki_config::load_cell::stop_delay_s(rate, count, delay);
                assert!(
                    (host - cfg).abs() < 1e-6,
                    "{rate} SPS count {count} delay {delay}: host {host} config {cfg}"
                );
            }
        }
    }
    assert_eq!(
        kiseki_config::load_cell::assumed_sample_delay_s(80.0),
        kiseki_host::load_cell::assumed_sample_delay_s(80.0)
    );
    // The check's relay allowance is the keepalive timeout a motor device
    // enforces on a group spanning devices.
    assert_eq!(
        std::time::Duration::from_secs_f64(kiseki_config::load_cell::RELAY_ALLOWANCE_S),
        kiseki_host::trigger::Keepalive::default().timeout
    );
}
