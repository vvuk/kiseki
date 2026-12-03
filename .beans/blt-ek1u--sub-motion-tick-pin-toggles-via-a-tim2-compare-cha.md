---
# blt-ek1u
title: Sub-motion-tick pin toggles via a TIM2 compare channel
status: scrapped
type: task
priority: low
created_at: 2026-11-26T19:09:17Z
updated_at: 2026-12-03T06:59:23Z
parent: blt-ekw6
---

Scheduled toggles run from the motion interrupt (fw-core run_pins in Device::poll), so an edge lands 0..1 motion tick (0..50 us at 20 kHz) plus interrupt latency after its scheduled tick, which misses the 25 us placeholder target. A TIM2 output-compare (or compare interrupt) per next-due toggle would give ~125 ns resolution. Needs fw-core to expose the next due toggle (e.g. a Pins hook receiving (pin, tick) at schedule time, or a next_toggle() query). Decide after the logic-analyser measurement (docs/hardware-test-queue.md).


## Reasons for Scrapping
User decision 2026-12-02: TIM2 now drives the timed step output; sub-tick pin toggles are not wanted.
