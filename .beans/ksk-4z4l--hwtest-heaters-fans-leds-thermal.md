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
generic example (`$M = kiseki-cli --config configs/printers/ender3-heat-hwtest.kdl machine`
or with the example). Design:
`docs/thermal.md`. Keep one hand on the power switch for every test that
heats; never leave a heating printer alone. Bean ksk-ps5w closes when all
pass.
