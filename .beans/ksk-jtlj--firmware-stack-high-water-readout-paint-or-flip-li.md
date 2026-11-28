---
# ksk-jtlj
title: Firmware stack high-water readout (paint) or flip-link
status: todo
type: task
created_at: 2026-11-29T00:01:23Z
updated_at: 2026-11-29T00:01:23Z
---

Fat LTO at opt-level 2 inlines Device::poll into SysTick: its own frame is 2960 B on the G0 (was 392 B at "s") and 2864 B on the H723, on the main stack on top of thread mode. No stack guard today. Add a painted-stack high-water mark in the 10 s log (or link with flip-link so an overflow hard-faults into the safe-pin handler instead of corrupting statics). Measurement method now: fw/README.md "Stack"; hardware test 148 records it. From ksk-2823 review item 6.
