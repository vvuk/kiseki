---
# ksk-ck9n
title: 'hwtest 266: opt-level z on the EBB36: tick cost, thermal slot max, host-loss action, SysTick entry lateness'
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:24:45Z
updated_at: 2026-12-06T01:25:02Z
parent: ksk-r7oy
---

Hardware test 266.

Implementation: ksk-npum

Body / Closes: ksk-npum (the opt-level `z` idea it records); needs the
tick-cost, thermal-slot and host-loss tests first (blocked_by 073, the
thermal slot max and host-loss action tests).

- **Equipment / Setup:** an EBB36 with a USB-CAN adapter and a debug
  probe; `cargo build-fw` with `--set opt-level=z` (and the matching
  profile override) to build the `z` image, and the bench image for
  measurements.
- **Do:** measure on the `z` image the motion tick cost, the thermal
  slot maximum, the host-loss action and the SysTick entry lateness,
  against the `s` image (the current default profile).
- **Expected:** adopt `z` only if every tick stays inside its period
  (the trial build is 84 052 bytes with `z` on top of the other size
  work; the cost/lateness must clear the same guards as `s`). Record the
  numbers; if any tick does not fit, keep `s` and leave this bean
  `todo` with the finding.
