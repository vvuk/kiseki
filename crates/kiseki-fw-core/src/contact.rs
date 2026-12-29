// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The contact trigger of the eddy probe
//! (`TriggerCondition::EddyContact`, `docs/eddy-probe.md` "Contact
//! trigger"): a band-pass filter over the raw readings, in integers.
//!
//! While the coil sinks towards the bed at a constant speed its reading
//! rises, and the filter's output stays near zero. When the nozzle meets the
//! bed the rise stops and the output falls. The trigger is that fall, from
//! the output's last peak.
//!
//! Nothing here can overflow or panic, whatever the host sends: a product is
//! of an `i32` and an `i16`, in an `i64`, and the values kept saturate.
//! Coefficients that make no sense fire early or never, as a wrong threshold
//! does, and the move is bounded either way.
//!
//! Public because the host replays recorded descents through it
//! (`kiseki_host::sensitivity`).

use kiseki_proto::{EDDY_CONTACT_COEF_BITS, EDDY_CONTACT_DROP_SHIFT, eddy_contact_unpack};

/// What [`TriggerCondition::EddyContact`] says of the filter.
///
/// [`TriggerCondition::EddyContact`]: kiseki_proto::TriggerCondition::EddyContact
#[derive(Debug, Clone, Copy)]
pub struct ContactParams {
    /// The fall that fires.
    pub drop: u16,
    /// Coefficients of the first section.
    pub first: u32,
    /// Of the second.
    pub second: u32,
}

/// The filter and the peak its output is compared with.
#[derive(Debug, Clone, Copy)]
pub struct ContactFilter {
    c: ContactParams,
    /// The last two readings, and the last two outputs of each section, the
    /// newest first.
    x: [i32; 2],
    u: [i32; 2],
    y: [i32; 2],
    peak: i32,
}

impl ContactFilter {
    /// Not started.
    pub const IDLE: Self = Self {
        c: ContactParams {
            drop: 0,
            first: 0,
            second: 0,
        },
        x: [0; 2],
        u: [0; 2],
        y: [0; 2],
        peak: 0,
    };

    /// Start over with `c`, at rest at the reading `v`.
    pub fn start(&mut self, c: ContactParams, v: u32) {
        *self = Self {
            c,
            x: [v as i32; 2],
            ..Self::IDLE
        };
    }

    /// Take in the next reading (28 bits); `true` when it shows the contact,
    /// which only a reading of at least `from` can.
    #[inline(never)]
    pub fn step(&mut self, v: u32, from: u32) -> bool {
        let x = v as i32;
        let [x1, x2] = self.x;
        let [u1, u2] = self.u;
        let [y1, _] = self.y;
        self.x = [x, x1];
        let u = section(x, x2, self.c.first, self.u);
        self.u = [u, u1];
        let y = section(u, u2, self.c.second, self.y);
        self.y = [y, y1];
        // The peak is the highest output since it last rose through zero,
        // looked for from `from` on.
        if v < from || (y1 <= 0 && y > 0) {
            self.peak = y;
        }
        self.peak = self.peak.max(y);
        self.peak.saturating_sub(y) >= i32::from(self.c.drop) << EDDY_CONTACT_DROP_SHIFT
    }
}

/// One section's output for the input `x`, which was `x2` two readings ago.
/// Out of line: two of them inline cost more flash than the calls.
#[inline(never)]
fn section(x: i32, x2: i32, coefs: u32, [y1, y2]: [i32; 2]) -> i32 {
    let (a1, a2) = eddy_contact_unpack(coefs);
    let mul = |a: i16, y: i32| i64::from(a).wrapping_mul(i64::from(y));
    let fed_back = mul(a1, y1).wrapping_add(mul(a2, y2)) >> EDDY_CONTACT_COEF_BITS;
    i64::from(x)
        .wrapping_sub(i64::from(x2))
        .wrapping_sub(fed_back)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}
