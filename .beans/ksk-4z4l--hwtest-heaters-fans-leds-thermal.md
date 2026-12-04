---
# ksk-4z4l
title: "hwtest: heaters, fans, LEDs, thermal"
status: todo
type: epic
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware tests of this area, one hwtest bean each (`beans list -S hwtest`). Common setup: `docs/hardware-test-queue.md`.

## From the queue section "Thermal (51-61)"

**#52 (and #61's first half) gate every other thermal test: run them with
the heaters DISCONNECTED; connect a heater only after both pass.**

All on the SKR Mini E3 V3.0. On the user's Ender 3 tests 51-61 and 63 use
`configs/printers/ender3-heat-hwtest.kdl` (the wired machine of
`ender3-hwtest.kdl` plus the two heaters, FAN0 bound to the hotend,
first-run targets at most 220 / 70; its header lists what must pass before
the first heat-up); `configs/printers/ender3-skr-mini.kdl` is the
generic example. Commands in these tests run against a running daemon:
terminal 1 `kiseki-printer --config configs/printers/ender3-heat-hwtest.kdl`
(or the example), terminal 2 `kiseki-cli ...` (`temps`, `status`,
`gcode 'M104 S120'`, `heater calibrate H T [FAN]`) or `kiseki-cli
console`. The old prompt words are G-code now: `heat hotend T` ->
`M104 S<T>`, `heat bed T` -> `M140 S<T>`, `wait hotend` -> `M109 S<T>`
(`M190` for the bed), `fan F D` -> `SET_FAN FAN=F SPEED=D`, `temps` ->
`kiseki-cli temps` (or `M105`), `calibrate` -> `kiseki-cli heater
calibrate`. Stopping the daemon (Ctrl-C) turns every heater off, as the
end of a `machine` run did. A heater that is neither the tool heater
(`hotend`/`extruder`) nor `bed` has no G-code to set it yet (no
replacement yet: `docs/binaries-proposal.md` section 5, OPEN). Design:
`docs/thermal.md`. Keep one hand on the power switch for every test that
heats; never leave a heating printer alone. Bean ksk-ps5w closes when all
pass.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
