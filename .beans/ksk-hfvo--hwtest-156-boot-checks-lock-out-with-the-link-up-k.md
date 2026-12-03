---
# ksk-hfvo
title: "hwtest 156: Boot checks lock out with the link up (ksk-naox)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 156 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 156" or "#156" mean this bean).

Implementation: ksk-naox

- [ ] **Closes:** ksk-naox hardware check (each failed boot check runs
  locked out, reachable, no watchdog reset loop).
- **Equipment:** SKR Mini E3 V3.0 and, when on hand, the Octopus V1.1
  H723, USB to the host; VM off, nothing configured.
- **Build:** one image per fake, each with the IWDG on, from the top directory:
  `cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'firmware { watchdog #true }' --features boot-crystal-test`
  (a), `--features boot-tick-clock-test` (b), `--features
  boot-after-test` (c); on the H723 also `--features
  boot-usb-supply-test` (d; H723 only: on the SKR it would never
  enumerate and need a double-tap of reset to recover; H723 builds:
  `cargo build-fw btt-octopus-v1.1-h723 --board --config-node 'firmware { watchdog #true }'
  --features ...`). Flash each through Katapult as usual. On the SKR
  (a) is the G0 crystal-start fallback (64 MHz PLL from HSI16).
- **Do:** per image: wait 10 s after power-up, then `$DEVICE --serial $DEV
  identify`, `$DEVICE --serial $DEV driver setup 0 --current 0.5`, then
  `$DEVICE --serial $DEV bootloader`; read the defmt log where a probe is
  attached. For (d) only watch the LED and `lsusb` for 10 s, then
  double-tap reset.
- **Expected:** (a)-(c): the log has `boot check failed: boot-...-test:
  ... faked as failed (BootCheck detail 0x0N......)` (N = 4, 5, 7) and
  `BootCheck latched: ... link up`; the board enumerates and stays up
  (no reset loop: identify's `reset_cause` after the run shows no
  `independent_watchdog`); the status LED shows five 100 ms flashes then
  100 ms off; identify prints `fault reported: Fault { ... code:
  BootCheck ... }` and `locked out until reset: <cause>` (only on the
  first identify after power-up: the boot-time report is sent once, and
  is re-sent only on a `ClearFault`, which machine bring-up sends;
  a later identify shows no fault line); driver setup is
  refused (`Faulted`); `bootloader` reaches Katapult. (a) on the H723
  also logs clock `HSI -> 400 MHz` and timer clock 200000000 Hz (the
  crystal-free fallback tree). (d): never enumerates, LED five flashes
  steadily for the whole 10 s (no reset loop: the pattern never
  restarts).
- **Notes:** a real failure of the same check gives the same states with
  the real cause (test 108 for the crystal).
