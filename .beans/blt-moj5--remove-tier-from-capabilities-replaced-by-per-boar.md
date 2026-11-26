---
# blt-moj5
title: Remove Tier from Capabilities (replaced by per-board constrained flag)
status: todo
type: task
created_at: 2026-11-26T07:35:02Z
updated_at: 2026-11-26T07:35:02Z
parent: blt-dxq9
---

bullet_proto::Tier and Capabilities::tier remain on the wire (also fw-core Config, bullet-sim) although the tier concept was dropped for an optional per-board 'constrained' flag. Remove or replace; schema hash changes. Also: bullet-fw-core crate docs mention 'fw/<board>' crates (now one crate per chip family) and bullet-host lib.rs says 'see README' for the own-client rationale, which README no longer contains. Bean blt-6qce title still says 'sensor tier'.
