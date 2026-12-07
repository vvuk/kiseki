---
# ksk-k5sd
title: 'Sensorless homing: gantry jumps 1-2 mm at the X stall; avoid releasing motors around the current/SpreadCycle restore'
status: todo
type: bug
created_at: 2026-12-07T05:43:51Z
updated_at: 2026-12-07T05:43:51Z
---

Trident 2026-12-06: when X stalls the gantry often jumps back about 1 mm, sometimes 2 mm. Candidates: belt wind-up during the ~0.8 mm (4 full step) rotor lag before DIAG fires, and the brief disable/re-enable of each motor around the homing current and SpreadCycle restore (ksk-9dz8): released, the stored belt tension moves the gantry, and re-enable snaps the rotor. Check the datasheet for changing IHOLD_IRUN and en_SpreadCycle at standstill without disabling the driver; observe whether the jump happens at the knock or at the restore. Also: the host prints no stop data for a homing (stop latency, trigger position), which hwtests 133/138 expect. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).
