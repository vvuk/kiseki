---
# ksk-sde3
title: Boot-loop guard after repeated watchdog resets
status: todo
type: task
priority: low
created_at: 2026-11-27T08:06:40Z
updated_at: 2026-11-27T08:06:40Z
---

Note from the ksk-898b review. A firmware that hangs early resets every ~0.5 s; heater/fan pins float (hi-Z) during each reset-to-init window, up to about half the time if Katapult's ~0.5 s double-reset wait is enabled. Idea: count consecutive IWDG resets (noinit RAM word or backup register) and after N stay in a safe idle (outputs held, no motion, watchdog fed only by a minimal loop, LED pattern) until power cycle or host command. Caveat: with Katapult in front the app always sees software (+pin) reset flags after a Katapult hand-off, so it cannot tell a hand-off from its own reboot request; only independent_watchdog and power stay meaningful (docs/katapult-interface.md). Not built: needs a decision.
