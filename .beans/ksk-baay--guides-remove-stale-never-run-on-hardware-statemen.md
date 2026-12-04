---
# ksk-baay
title: 'Guides: remove stale never-run-on-hardware statements'
status: completed
type: task
priority: normal
created_at: 2026-12-04T06:34:43Z
updated_at: 2026-12-04T06:35:43Z
---

Bring docs/user and docs/dev up to date with what has run on the Ender 3 (user's account, 2026-12-03): daemon print jobs, kiseki-cli console and tui, one-shot commands, live G-code offset, force-move, fans during a print, LEDs.

## Summary of Changes

Per the user's account (2026-12-03): daemon print jobs, kiseki-cli console and tui, one-shot run/exec/check, live G-code offset, force-move, fans during a print and LEDs have run on the Ender 3. Updated docs/user (README, 10-hardware-status) and docs/dev (02, 07, 08, 09, 12-status). Left as not run: sensorless homing, Z tilt, bed mesh, shaping, pressure advance, the continuous eddy approach, thermal faults, the model controller, EBB36/CAN, Octopus H723, probe-rs flash. No hwtest bean results were recorded.
