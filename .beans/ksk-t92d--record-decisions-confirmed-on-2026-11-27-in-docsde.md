---
# ksk-t92d
title: Record decisions confirmed on 2026-11-27 in docs/decisions.md
status: todo
type: task
created_at: 2026-11-27T18:35:39Z
updated_at: 2026-11-27T18:35:39Z
---

User confirmed (2026-11-27). Move from PROPOSED to DECIDED once the branches land:
- Firmware: one narrowly scoped unsafe HardFault/default handler allowed, only to force heater/fan/motor pins safe and halt.
- No hardware watchdog -> device refuses heater configuration; overridable at firmware build time (KISEKI_HEAT_WITHOUT_WATCHDOG) with the override reported to the host.
- CAN capacity: (1) exact merging of extruder/Z segments across moves, (2) tolerance merging on CAN links, (6) slow down or refuse cleanly when a link cannot keep up. CAN FD on the roadmap only.
- Input shaping and pressure advance on the host (see blt-8pad).
- Heater command deadline 2 s after the report, device cap 3 s.
- Thermal fault: heaters off and stop motion (halt everything, as any fault); fans keep running.
- Hardware over-temperature protection: docs strongly recommend / state a thermal fuse or hardware cut-off is required for unattended printing; software does not enforce it.
- Host runaway rules accepted as defaults, tunable per heater (not heating 20 s / 2 C; temperature lost 15 C for 30 s; stuck on +10 C after 20 s; device copy 30 s).
- Device id: 12-char id derived from the chip id, build-time override up to 20 chars; derivation frozen once firmware ships.
- Default CAN bit rate 1 Mbit/s.
- Cold extrusion guard default minimum 170 C, configurable per extruder.
- Unknown G-code on a real machine: error unless listed - ship a built-in list of harmless commands (progress, display text, object labels) that are skipped with a note; anything else unknown stops the job.
