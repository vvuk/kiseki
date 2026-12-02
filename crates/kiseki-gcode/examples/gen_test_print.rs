// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Writes `configs/printers/test-print.gcode`: the generated slicer-like test
//! print ([`kiseki_gcode::testprint`]), heated (bed 60 °C, hotend 205 °C,
//! part-fan changes, cool-down); `--cold` leaves out heating and fans.
//!
//! `cargo run -p kiseki-gcode --example gen_test_print > configs/printers/test-print.gcode`
#![allow(clippy::print_stdout)]

use kiseki_gcode::testprint::{TestPrint, generate};

fn main() {
    let mut p = TestPrint::default();
    if std::env::args().any(|a| a == "--cold") {
        p.heat = None;
    }
    print!("{}", generate(&p));
}
