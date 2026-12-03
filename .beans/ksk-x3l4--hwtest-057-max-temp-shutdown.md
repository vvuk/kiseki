---
# ksk-x3l4
title: "hwtest 057: Max-temp shutdown"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 57 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 57" or "#57" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (hot limit).
- **Do:** in a copy of the config set the hotend `max-temp 100` and run
  `$M "heat hotend 94"`; then raise the block temperature past 100 °C
  with a hot-air tool (target 0) or set `max-temp 60` and recover while it
  is at 94 °C (the configuration is applied at bring-up; a lower limit is
  always accepted).
- **Expected:** `OverTemp` on `Heater(1)` at 100 °C ± 1, heaters off. The
  power cut-off hook does nothing yet (no PS-ON binding: bean ksk-jlm3).
