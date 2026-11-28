---
# ksk-7dhw
title: Queued-time guarantee missed on the Trident example at 32 microsteps
status: todo
type: bug
created_at: 2026-11-28T07:00:46Z
updated_at: 2026-11-28T07:00:46Z
parent: ksk-ppoi
---

printers/trident-octopus-ebb36.kdl with belt-a/belt-b at microsteps 32 (Voron's usual setting, 160 usteps/mm) fails kiseki-gcode tests/print.rs heated_print: device 0 (Octopus H723 sim, 16 steps/tick limit) least queued ~0.076 s below min_queue_time 0.1 s. At 16 microsteps it passes. Find whether segment count / wire bandwidth / the step cap in queue.rs makes the streamer fall behind, and fix; then raise the example to 32. Found by ksk-ximf.

## Reviewer's hypothesis (UNVERIFIED, not investigated)

At 32 microsteps the A/B motors need 160 usteps/mm x 300 mm/s = 48k
steps/s each. The H723's worst-case step cap is 16 steps per tick
(docs/decisions.md, ksk-kv0j), so the step cap or planning budget, not a
streamer bug, may be the cause. Note that 32 microsteps is a common
real-world setting (Voron defaults), so this blocks real use at default
Voron settings, not only the example.
