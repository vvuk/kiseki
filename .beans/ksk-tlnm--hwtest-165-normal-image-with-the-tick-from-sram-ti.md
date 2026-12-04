---
# ksk-tlnm
title: "hwtest 165: Normal image with the tick from SRAM (tick-in-ram default, ksk-t9n3)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 165 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 165" or "#165" mean this bean).

Implementation: ksk-t9n3

- [ ] **Closes:** the `tick-in-ram` board option (DECIDED 2026-11-29;
  `fw/README.md` "Tick from SRAM") on hardware.
- **Equipment:** SKR Mini E3 V3.0 (USB, debug probe for the log); later
  the EBB36 (CAN) with its normal image.
- **Build:** `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main`
  (tick from SRAM by default; the config's image, which the config session
  below needs; `cargo build-fw btt-skr-mini-e3-v3.0 --board` is the same code
  and takes `--allow-firmware-mismatch` there); the fault path: `CARGO_TARGET_DIR=target-ramfail
  cargo build-fw btt-skr-mini-e3-v3.0 --board --features boot-ramtext-test`.
- **Do:** flash the normal image; boot log; `kiseki-device --serial $DEV
  identify`; a short daemon session (`kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl`, then `kiseki-cli enable`,
  `kiseki-cli home`, a few `kiseki-cli gcode 'G1 X.. Y..'` moves) with the
  motors as usual. Then the
  `boot-ramtext-test` image: boot log, `identify`, `kiseki-cli fault`.
- **Expected:** normal image: boot log `tick-in-ram: 12924 bytes of tick
  code run from SRAM` (the count of this build), identify answers, the
  machine moves as with a flash image, no `TickOverrun`. Fault image: log
  `boot check failed: motion tick code in SRAM does not match its flash
  image`, `BootCheck` latched with detail cause 9, the board enumerates
  on USB and answers identify, LED shows the boot-check pattern, the
  motion interrupt never starts (no motion; `MotionStalled` may follow),
  the board does not reset by itself. Results 2026-11-29 on `e52ca555`:
  the normal SKR image (tick from SRAM) flashed, enumerates on USB,
  `identify` answers. Not yet: the boot log line, the `machine` session,
  the `boot-ramtext-test` image.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
