---
# ksk-rych
title: 'Eddy travel guard: name the device fault when a coil fault latches between arming and queuing'
status: todo
type: task
priority: normal
created_at: 2026-12-07T04:44:44Z
updated_at: 2026-12-07T10:25:40Z
parent: ksk-ppoi
---

Found building ksk-3mdo (slice 1). A coil already erroring (bus error) when the guarded travel is armed can latch the device's EddyProbeError fault after the arm is accepted and before the segments are queued; trigger::run then fails with 'enqueue rejected: Faulted' and the machine fault reads 'guarded travel failed: enqueue rejected: Faulted' (seen in the simulator: probe.rs eddy_probe_point_failures_at_the_point before its fix to inject at the reading). The machine is rightly Faulted, but the message does not say why. Read the device's latched fault (code, source) after such an error and name it, as Outcome::Fault does ('device fault EddyProbeError on EddyProbe(0) during the guarded travel'). Eddy Z homing has the same path.

From ksk-qu3e (eddy travel guard; slices 1-3 built, completed 2026-12-07): moved here so completing that bean does not hide it.
