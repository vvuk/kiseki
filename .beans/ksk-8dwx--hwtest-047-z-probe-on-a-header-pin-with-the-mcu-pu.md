---
# ksk-8dwx
title: "hwtest 047: Z probe on a header pin with the MCU pull"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
blocked_by:
    - ksk-hbzd
    - ksk-ieln
    - ksk-u7ed
    - ksk-hs6h
---

Hardware test 47 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 47" or "#47" mean this bean).

Implementation: blt-hrs4

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** blt-hrs4 (header-pin trigger inputs, pull configuration).
- **Needs:** tests 36-39. An NPN (open-collector) inductive probe or a
  plain switch to GND on the SKR `Z-PROBE` header, pin 2 (PC14).
- **Do:** in `configs/printers/ender3-skr-mini-test-fixture.kdl` set axis Z's endstop to
  `endstop "main:Z-PROBE.2" trigger="low"` (the board default MCU pull
  for PC14 is up). Start the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl`; from a second terminal
  `kiseki-cli endstops` with the probe open and triggered; then
  `kiseki-cli enable` and `kiseki-cli home z`. Stop the daemon (Ctrl-C),
  set `pull="none"` and repeat (the loader's warning is in the daemon's
  output and `kiseki-cli log`).
- **Expected:** with the default pull: open reads `high -> open`,
  triggered `low -> TRIGGERED`, and Z homes. With `pull="none"` the
  config loader warns that the open input floats, and the reading is
  unreliable (often stuck low = TRIGGERED, and homing refuses with "stays
  triggered"). On the EBB36: the same with `endstop "tool:Probe.1"` (4.7K
  pull-up on the board; works with `pull="none"` too).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
