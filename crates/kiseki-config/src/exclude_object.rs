// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `exclude-object` node: how a skipped stretch of a print file is
//! left (`docs/exclude-object-proposal.md` section 14, items 7 and 11).

use crate::Origin;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const CHILDREN: &str = "retraction-correction";

/// Exclude-object settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ExcludeObjectConfig {
    /// Replay, at the rejoin after a skipped stretch, the change in the
    /// file's retraction depth as an E-only move (default `true`).
    pub retraction_correction: bool,
    /// Where it is defined (`None`: defaults).
    pub origin: Option<Origin>,
}

impl Default for ExcludeObjectConfig {
    fn default() -> Self {
        Self {
            retraction_correction: true,
            origin: None,
        }
    }
}

/// Parse `exclude-object { ... }`.
pub(crate) fn exclude_object(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<ExcludeObjectConfig> {
    let mut g = ExcludeObjectConfig {
        origin: Some(ctx.origin(node.span().offset())),
        ..ExcludeObjectConfig::default()
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let r: Option<()> = (|| {
            match c.name().value() {
                "retraction-correction" => {
                    shape(ctx, c, 1, &[], false);
                    let e = arg(ctx, c, 0, "#true or #false")?;
                    g.retraction_correction = v_bool(ctx, e)?;
                }
                _ => {
                    unknown_child(ctx, "exclude-object", c, CHILDREN);
                    return None;
                }
            }
            Some(())
        })();
        ok &= r.is_some();
    }
    ok.then_some(g)
}
