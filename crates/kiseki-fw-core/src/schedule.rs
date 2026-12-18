// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The three cores driven one at a time, in any order (feature
//! `schedule`; the simulator and the adversarial tests).
//!
//! [`Device::tick`], [`Device::handle`] and [`Device::link_work`] run the
//! cores in the firmware's fixed order and settle in between. The calls
//! here run exactly one core and let it take in only what it would take
//! in on its own in step 3 (its own intake, bounded as on the firmware),
//! with no settle: a caller can interleave M ticks, H chores, L requests
//! and L's transmit work arbitrarily. Every interleaving is one a
//! preemptive build can produce (M above H above L, each run whole).
//!
//! Mixing these with the settling wrappers is allowed: a wrapper settles
//! whatever is pending first.

use crate::*;

impl<H: Hal, const M: usize, const Q: usize, const P: usize> Device<H, M, Q, P> {
    /// M alone: its intake (at most `CMDS_PER_TICK` commands), pins,
    /// motion, triggers and its own reports. Faults go to L's ring, not
    /// out. Returns `now`.
    pub fn run_m(&mut self, out: &mut impl Outbox) -> Tick {
        let mut mp = self.sh.motion();
        self.m.fast_path(&mut self.hal, &mut mp, out, true)
    }

    /// H alone: its intake (everything M and L published), then chore `c`
    /// (not [`Chore::EddyProbeFlush`], which is L's: see [`Device::run_l_eddy_probe`];
    /// [`Chore::Board`] does nothing). H's messages stay queued for L.
    pub fn run_h(&mut self, c: Chore, now: Tick, out: &mut impl Outbox) {
        let mut hp = self.sh.house();
        self.h.absorb(&mut self.hal, &mut hp, out, usize::MAX);
        if !matches!(c, Chore::EddyProbeFlush | Chore::Board) {
            self.h.housekeeping(c, now, &mut self.hal, &mut hp);
        }
    }

    /// L alone: one request (decode, its action, the reply or the
    /// forward). Nothing else is taken in or sent.
    pub fn run_l_handle(&mut self, msg: &[u8], out: &mut impl Outbox) {
        let now = self.hal.now();
        let mut lp = self.sh.link();
        self.l.handle(msg, now, &mut self.hal, &mut lp, out);
    }

    /// L's transmit work alone: collect the fault records, serialise at
    /// most `max` of H's messages, publish the faults. Returns whether
    /// more of H's messages wait.
    pub fn run_l_work(&mut self, out: &mut impl Outbox, max: usize) -> bool {
        {
            let mut lp = self.sh.link();
            self.l.collect_faults(&mut lp);
            self.l.flush_house(&mut lp, out, max);
        }
        self.l.flush_faults(self.sh.topic_seq(), out);
        self.sh.house_msgs_pending()
    }

    /// L's eddy probe batch flush (the [`Chore::EddyProbeFlush`] slot).
    pub fn run_l_eddy_probe(&mut self, now: Tick, out: &mut impl Outbox) {
        self.l
            .flush_eddy_probe_batches(self.sh.topic_seq(), now, out);
        if H::LOAD_CELL {
            self.l
                .flush_load_cell_batches(self.sh.topic_seq(), now, out);
        }
    }

    /// Settle every core (the wrappers' step-2 order), sending H's
    /// messages: what a quiet schedule converges to.
    pub fn run_settle(&mut self, out: &mut impl Outbox) {
        self.settle(out);
        self.l.flush_faults(self.sh.topic_seq(), out);
    }

    /// The shared state (read-only: ring fill, published words).
    pub fn shared(&self) -> &Shared<M, Q> {
        &self.sh
    }
}
