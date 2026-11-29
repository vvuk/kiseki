---
# ksk-9l68
title: 'Bench stream image: real STEP/DIR with enables held off, host bench command'
status: completed
type: task
priority: high
created_at: 2026-11-29T06:55:22Z
updated_at: 2026-11-29T08:06:18Z
---

Firmware feature bench-stream, kiseki-cli bench stream, timing stats request, sim bench device, docs.

- [x] Firmware feature `bench-stream` (enables never written, no driver bus, no heaters/fans, `-bench` version, `SystemInfo::bench`, boot log, LED)
- [x] `kiseki/system/timing` (two pages) from the firmware's own window
- [x] `kiseki-cli bench stream` profiles a-d, refusal on a normal image, tables
- [x] Simulated bench device (`SimConfig::bench`, `--sim-bench`), segment recording, tests
- [x] Docs: fw/README.md, protocol.md, hardware-test-queue.md #163, decisions.md
- [x] Review fix round: thermal chore kept (pin writes skipped, heater/fan requests refused), window-sampled statistics, normal image tick unchanged (fw-core `bench` feature), halt on every exit, second guard (driver info / position), minors
- [ ] Hardware run (#163, coordinator)

## Summary of Changes

See commit; hardware results pending in docs/hardware-test-queue.md #163.



# Bench stream results, SKR Mini E3 V3.0 (STM32G0B1, 64 MHz), 2026-11-28/29

Bench image (`bench-stream`), 24 V on, enables held inactive, user present: nothing moved.
Device ticks (125 ns); motion tick period 400 (50 us, 20 kHz). "typical" = running mean, min/median/max over the streaming window.

| profile | level | tick max | tick typical | fast path max | fast path typical | thermal max/typ | credits max/typ | overrunning ticks | result |
|---|---|---|---|---|---|---|---|---|---|
| idle (normal image) | 2 | 203 | 53 | 26 | 24-25 | 164 / 14 | 13 / 12 | 0 | - |
| a: one motor, 1000 steps/s, 30 s, 31 segments | 2 | 1557 | 134/138/143 | 1524 | 102/106/110 | 211 / 17 | 96 / 15 | 31 | no fault, positions bit-exact |
| b: four motors, test-print segments | 2 | - | - | - | - | - | - | 3 | fault System/Late StopMotion detail 546 (tick cost) within 3 ticks |
| d: extruder only, 60 s, 864 segments | 2 | 1421 | 133/134/160 | 1365 | 102/102/129 | 211 / 17 | 97 / 15 | 987 | no fault, bit-exact |
| a | s | 1593 | 136/142/152 | 1557 | 104/110/115 | 276 / 21 | 112 / 16 | 81 | no fault, bit-exact |
| d, 30 s, 435 segments | s | 1470 | 135/138/194 | 1436 | 103/104/163 | 276 / 18 | 113 / 16 | 520 | no fault, bit-exact |

Other observations: lock holds max usb-handle 832 (a) / 4517 (d) at level 2, 998 / 4515 at s; link-work 355 (2) / 464 (s); supervisor 231 / 384; entry lateness max saturated at 65535 in every streaming profile; longest credit gap 15 s (a: all 31 one-second segments queued before the start) and 2.1-2.8 s (d); queue low-water 47/64 (d). Profile c (four motors at the step limit) not run (b already faults).

Reading: one moving motor adds about 80 device ticks (640 CPU cycles) to every tick; four moving motors give 546 (> period). One tick per segment start costs about 1400-1550 (segment load). Enqueue handling holds the device lock up to 4517 ticks. Level s costs about 3 % on the moving path.
