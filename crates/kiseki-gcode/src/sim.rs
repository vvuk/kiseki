// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Run G-code through the whole stack on a simulated printer, in virtual
//! time (feature `sim`): parser -> machine -> planner -> streams ->
//! simulated devices. A long print takes the CPU time it needs, not its
//! duration.

use crate::{Interpreter, RunStats};
use kiseki_config::PrinterConfig;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions};
use std::io::BufRead;

/// Result of [`run`].
#[derive(Debug, Clone)]
pub struct SimRun {
    /// Times, lines, first error.
    pub stats: RunStats,
    /// Toolhead at the end (`None` per axis not homed).
    pub position: [Option<f64>; 3],
    /// Physical (simulated) toolhead at the end.
    pub physical: [f64; 3],
    /// Machine state at the end.
    pub state: String,
    /// Output lines (`M114`).
    pub output: Vec<String>,
    /// Planner statistics of the run.
    pub motion: kiseki_machine::MotionStats,
}

/// Bring up `cfg` on a simulated printer in a new virtual-time world
/// (seeded by `opts.seed`; `opts.clock` is replaced), enable it, run
/// `input`, shut down. Errors only when bring-up fails; a failing line is
/// reported in [`RunStats::error`].
pub fn run(cfg: &PrinterConfig, opts: &SimOptions, input: impl BufRead) -> Result<SimRun, String> {
    let mut so = opts.clone();
    so.clock = Some(kiseki_time::World::new(so.seed));
    let (sim, links) = SimPrinter::spawn(cfg, &so)?;
    let m =
        Machine::start(cfg.clone(), links, MachineOptions::default()).map_err(|e| e.to_string())?;
    m.enable().map_err(|e| e.to_string())?;
    let mut output = Vec::new();
    let stats = Interpreter::default().run_timed(&m, input, |s| output.push(s.to_string()));
    let r = SimRun {
        stats,
        position: m.position().toolhead,
        physical: sim.toolhead(),
        state: m.state().to_string(),
        output,
        motion: m.motion_stats(),
    };
    let _ = m.shutdown();
    drop(m);
    sim.stop();
    Ok(r)
}
