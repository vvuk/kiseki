---
# ksk-nvr8
title: 'Host watchdog: device-side progress cross-check and pause semantics'
status: todo
type: task
created_at: 2026-11-27T20:03:17Z
updated_at: 2026-11-27T20:03:17Z
---

Follow-up of the no-progress watchdog (queue.rs Inner::watchdog, 10 s). Not covered yet: (1) a started run whose devices stop completing segments while print time advances (cross-check stream completions against print time beyond the existing 2 s end check), (2) a future pause/resume feature must count as a legitimate wait, (3) the command thread itself stalled with a job active (needs a job notion in the API layer), (4) a stall of the motion thread while it holds the machine lock is covered only by the device deadline (no host fault).
