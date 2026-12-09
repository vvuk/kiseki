---
# ksk-3rb3
title: 'hwtest 108: H723: boot log, crystal check, clocks'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-8oub
---

Hardware test 108 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 108" or "#108" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** the 400 MHz clock tree, both crystal checks (before the
  PLL and after init), I-cache on, the clock reset from Katapult's tree
  (`kiseki_fw_support::rcc_reset`).
- **Do:** with a debug probe (SWD on the J72 header; the status LED is on
  SWDIO, so build with `--config-node 'firmware { status-pin "<free pin>" }'` for this test),
  `cargo build-fw btt-octopus-v1.1-h723 --board --config-node 'firmware { status-pin "<free pin>" }' --run --port <its tty>`
  (a board-mode image has no device id; `--dead-board` instead when it does not answer: state unknown, asked on the terminal); read the defmt log.
  Boot it once from Katapult too (flash, then reset) and read the log.
  Then build twice with a deliberately wrong crystal (copies of the board
  file with `hse-hz 8_000_000` and with `hse-hz 16_000_000`) and flash
  each.
- **Expected:** `crystal check before the PLL: ~64000 HSI cycles per
  12000 HSE cycles` (57600..70400) and `crystal check: ~4000 device
  ticks per 32000 HSI cycles` (3600..4400), clock `400 MHz (PLL1, VOS1,
  LDO ...)`, timer clock 200000000 Hz, no panic. Booted from Katapult:
  the same two lines (the clock reset runs first; a `boot check failed:
  clock reset: ...` line instead names the step that did not complete:
  record it, bean ksk-rm47). Both wrong-crystal images booted from
  Katapult too: the same lock-out. Both wrong-crystal images (declared 8 MHz: measured
  ~42700; declared 16 MHz: ~85300; 64000 expected) log `boot check failed:
  crystal check failed` before the PLL is set up, then run the 400 MHz
  tree from the HSI locked out (`BootCheck`, detail `0x04` in the top
  byte and the measured count below; LED five flashes then 1 s dark), enumerate
  on USB, `$DEVICE --serial $DEV identify` prints `fault reported: ...
  BootCheck ...` and the cause, and `$DEVICE --serial $DEV bootloader`
  reaches Katapult; nothing is driven (test 111 measures it). Test 156
  covers the same states with a faked failure on the real crystal.


## Observation 2026-12-05 (hwtest 268)
Not reached: the H723 image could not be flashed (ksk-b7tb).
