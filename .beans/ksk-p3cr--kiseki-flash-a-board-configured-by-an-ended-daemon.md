---
# ksk-p3cr
title: 'kiseki-flash: a board configured by an ended daemon session sends no thermal report, so its state is ''unknown'' and flashing is refused'
status: todo
type: bug
priority: high
created_at: 2026-12-07T22:35:09Z
updated_at: 2026-12-07T22:35:09Z
---

2026-12-07, Trident, main 56f5e696 tools: after a daemon session (tune-trident config, `disable`, daemon stopped), the Manta and toolhead 0 both gave 'state unknown (no thermal report arrived: the heaters' state is unknown)'. The Manta needed --accept-unknown-state. On CAN that is refused outright ('the Katapult node is addressed by the chip id, so an unknown state is not accepted'), so toolhead 0 could not be flashed at all, in config or board mode. Toolhead 1 (never configured since boot) flashed normally. After a power cycle all three flashed without overrides. The old tools (8ad30bfc) behave the same, so this is device-side or long-standing. Find why the device stops thermal reports when the host session ends (or why the flash tool expects them from an unconfigured-again board), and make an idle board's state readable: heaters off after session end is a known state. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/70-flash-k5sd-main.txt.
