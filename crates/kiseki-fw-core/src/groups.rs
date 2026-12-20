// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stop-group and trigger state (see `docs/triggered-stops.md`). The logic
//! lives in [`MotionCore`] (M); this module holds the fixed-size per-slot
//! state.

use kiseki_proto::{GroupRef, StopCause, Tick};

/// Stop-group slots per device (a local group with motors and a trigger
/// uses one slot). PROVISIONAL.
pub const MAX_GROUPS: usize = 2;

/// What an armed trigger watches.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Watch {
    /// A digital input at `level` for `min_ticks`.
    Digital {
        input: u8,
        level: bool,
        min_ticks: u32,
    },
    /// EddyProbe samples past `threshold`, `count` in a row; `run` = samples
    /// of the current run, `seen` = eddy probe sample counter last evaluated.
    EddyProbe {
        eddy_probe: u8,
        above: bool,
        threshold: u32,
        count: u8,
        run: u8,
        seen: u32,
    },
    /// Load-cell samples past the threshold, `count` in a row; `run` and
    /// `seen` as for the eddy probe.
    LoadCell {
        load_cell: u8,
        trigger: crate::load_cell::LoadCellTrigger,
        count: u8,
        run: u8,
        seen: u32,
    },
}

/// An armed trigger.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Trigger {
    pub watch: Watch,
    /// First tick of the current run (input at `level`, or eddy probe samples
    /// past the threshold: that run's first sample tick).
    pub since: Option<Tick>,
    /// Step lag of the member motors on this device when `since` was set
    /// (ticks, 0 when on time): the trigger tick is `since` minus this,
    /// the tick of the position they had stepped out. `since` itself stays
    /// the observation tick, so the `min_ticks` filter runs on the input's
    /// own time line.
    pub since_lag: u32,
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
    /// Keepalives taken (saturating) and the arrival tick of the newest,
    /// for the stop report (`GroupStopped`).
    pub alives: u16,
    pub last_alive: Tick,
    pub stopped: Option<(Tick, StopCause)>,
    pub trigger: Option<Trigger>,
    pub report_triggered: bool,
    pub report_stopped: bool,
    pub alive_due: bool,
    /// Largest step lag of the member motors on this device while the
    /// group was armed, ticks (0: they were never behind the clock;
    /// `docs/triggered-stops.md` "Late motion ticks").
    pub max_lag: u32,
}

impl Group {
    pub(crate) const fn new(id: GroupRef) -> Self {
        Self {
            id,
            motors: 0,
            keepalive_ticks: 0,
            alive_seen: false,
            deadline: 0,
            alives: 0,
            last_alive: 0,
            stopped: None,
            trigger: None,
            report_triggered: false,
            report_stopped: false,
            alive_due: false,
            max_lag: 0,
        }
    }
}
