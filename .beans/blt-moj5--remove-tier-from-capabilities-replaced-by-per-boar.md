---
# blt-moj5
title: Remove Tier from Capabilities (replaced by per-board constrained flag)
status: completed
type: task
priority: normal
created_at: 2026-11-26T07:35:02Z
updated_at: 2026-11-26T07:48:52Z
parent: blt-dxq9
---

bullet_proto::Tier and Capabilities::tier remain on the wire (also fw-core Config, bullet-sim) although the tier concept was dropped for an optional per-board 'constrained' flag. Remove or replace; schema hash changes. Also: bullet-fw-core crate docs mention 'fw/<board>' crates (now one crate per chip family) and bullet-host lib.rs says 'see README' for the own-client rationale, which README no longer contains. Bean blt-6qce title still says 'sensor tier'.

## Summary of Changes

- Removed `bullet_proto::Tier` and `Capabilities::tier` from the wire, `bullet_fw_core::Config::tier`, bullet-sim, host tests; nothing replaces it (no consumer needs a `constrained` bool yet). Schema hash changed; `PROTOCOL_VERSION` bumped to 2.
- docs/protocol.md and docs/decisions.md updated; fixed the fw-core crate doc (chip-family firmware crate) and the bullet-host 'see README' reference (reason now stated inline and in protocol.md).
- Retitled blt-6qce to 'Prove a sensor-only STM32F042 build fits in 32 KB'.
