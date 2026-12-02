---
# ksk-twit
title: Extra lifeline at the start and end of the trigger wait
status: todo
type: task
priority: low
created_at: 2026-12-02T06:54:13Z
updated_at: 2026-12-02T06:54:13Z
---

An extra kiseki/host/alive at the start and at the end of the homing trigger wait would bring the 296 ms device-side gap on a device outside a homing move (ksk-ah7s) down to 250 ms. It changes recorded stream digests in crates/kiseki-machine/tests/shaping.rs; reviewer and coordinator judged it not worth doing now (delta review of ksk-ah7s).
