---
# ksk-x2t5
title: 'Own printer configs: bigfoot (Trident) and deadender (Ender 3)'
status: completed
type: task
priority: normal
created_at: 2026-12-08T22:20:04Z
updated_at: 2026-12-08T22:30:41Z
---

The configs in configs/printers/ serve both as representative, tested printer configs and as the configs of the user's own printers, so tuning a value on a real printer (probe z offset, ids) breaks tests. Add configs/machines/bigfoot.kdl and configs/machines/deadender.kdl that include the tested configs and override the per-machine nodes; tests never read them except to check they load.

- [x] configs/machines/deadender.kdl (includes ender3-skr-mini-eddy.kdl)
- [x] configs/machines/bigfoot.kdl (includes trident-manta-ebb36.kdl)
- [x] a load-only test
- [x] docs: config.md examples, user guide, AGENTS repo map; agent files (bench, implementer)

## Summary of Changes

- configs/machines/deadender.kdl and bigfoot.kdl: include the representative config and replace the per-machine nodes (deadender: devices, axis z, eddy-probe; bigfoot: devices, axis z with the homing position, probing). Values identical to the included configs today; same firmware build hashes, so no reflash.
- crates/kiseki-config/tests/machines.rs: load check only.
- docs/decisions.md (user decision 2026-12-08), docs/hardware-test-queue.md Common setup (hwtests run with the machine configs; what goes where), docs/config.md, docs/user/03, AGENTS.md repo map and build-fw resolve lines.
- .claude/agents/bench.md: machine configs for hwtests; may edit them only for per-instance values; never configs/printers. implementer.md: feature config goes in the representative config; carry an edit to a replaced node over to the machine config.
- The eddy calibration is now looked for as configs/machines/deadender.eddy-probe.kdl.
