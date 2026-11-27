// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stop-group and trigger state (see `docs/triggered-stops.md`). The logic
//! lives in `Device`; this module holds the fixed-size per-slot state.

use kiseki_proto::{GroupRef, StopCause, Tick};

/// Stop-group slots per device (a local group with motors and a trigger
/// uses one slot). PROVISIONAL.
pub const MAX_GROUPS: usize = 2;

/// An armed trigger watching a digital input.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Trigger {
    pub input: u8,
    pub level: bool,
    pub min_ticks: u32,
    /// First tick of the current run at `level`.
    pub since: Option<Tick>,
    pub alive_ticks: u32,
    pub next_alive: Tick,
    /// Trigger tick once fired.
    pub fired: Option<Tick>,
}

/// One arming of a stop group on this device.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Group {
    pub id: GroupRef,
    /// Member motors (bit mask).
    pub motors: u8,
    /// Keepalive timeout in ticks, 0 = none.
    pub keepalive_ticks: u32,
    /// The first keepalive arrived; the deadline runs from then.
    pub alive_seen: bool,
    pub deadline: Tick,
    pub stopped: Option<(Tick, StopCause)>,
    pub trigger: Option<Trigger>,
    pub report_triggered: bool,
    pub report_stopped: bool,
    pub alive_due: bool,
}

impl Group {
    pub(crate) const fn new(id: GroupRef) -> Self {
        Self {
            id,
            motors: 0,
            keepalive_ticks: 0,
            alive_seen: false,
            deadline: 0,
            stopped: None,
            trigger: None,
            report_triggered: false,
            report_stopped: false,
            alive_due: false,
        }
    }
}
