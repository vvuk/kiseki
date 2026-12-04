// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `gcode-offset` node: limits of the live G-code offset
//! (`SET_GCODE_OFFSET`, `docs/gcode-offset-proposal.md` section 5).

use crate::Origin;
use crate::ztilt::ranged;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const CHILDREN: &str = "max-change";

/// Default largest change of one offset command, per axis, mm (user
/// decision 2026-12-03).
pub const DEFAULT_MAX_CHANGE: f64 = 0.5;

/// Live G-code offset settings.
#[derive(Clone, Debug, PartialEq)]
pub struct GcodeOffsetConfig {
    /// Largest change one command may make to one axis, mm (an adjust's
    /// value; for a set, the difference to the current value).
    pub max_change: f64,
    /// Where it is defined (`None`: defaults).
    pub origin: Option<Origin>,
}

impl Default for GcodeOffsetConfig {
    fn default() -> Self {
        Self {
            max_change: DEFAULT_MAX_CHANGE,
            origin: None,
        }
    }
}

/// Parse `gcode-offset { ... }`.
pub(crate) fn gcode_offset(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<GcodeOffsetConfig> {
    let mut g = GcodeOffsetConfig {
        origin: Some(ctx.origin(node.span().offset())),
        ..GcodeOffsetConfig::default()
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let r: Option<()> = (|| {
            match c.name().value() {
                "max-change" => g.max_change = ranged(ctx, c, 0.0, 1000.0)?,
                _ => {
                    unknown_child(ctx, "gcode-offset", c, CHILDREN);
                    return None;
                }
            }
            Some(())
        })();
        ok &= r.is_some();
    }
    ok.then_some(g)
}
