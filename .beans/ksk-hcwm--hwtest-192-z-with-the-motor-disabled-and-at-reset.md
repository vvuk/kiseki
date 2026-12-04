---
# ksk-hcwm
title: "hwtest 192: Z with the motor disabled and at reset (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 192 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 192" or "#192" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** what the belted, geared Z does when not energised (the
  user states it drops), and how far `enable` holds a hand-lifted
  carriage (the start of every session, Z session rule).
- **Equipment:** as 191; a block or a hand under the carriage; the bed
  clear under the nozzle.
- **Do:** carriage lifted by hand to 20 mm (ruler), `enable` in one
  daemon session (`kiseki-printer --config ...` running, `kiseki-cli
  console` or `kiseki-cli enable`): does Z hold? Then, hand under the
  carriage, `disable`; then (re-enabled and raised again) reset the board
  (`reboot` or the reset button) and power-cycle it (the daemon faults
  on the lost link; `kiseki-cli reconnect` brings it up again); finally,
  re-enabled and with the hand under it, stop the daemon with Ctrl-C in
  its terminal (its shutdown releases).
- **Expected:** `enable` holds the carriage where the hand left it.
  Record for each release: does the carriage drop, how far, how fast,
  does it stop on its own (gear friction) or on the bed. Every release
  in the list of the Z session rule is expected to drop it.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
