---
# ksk-gicx
title: "hwtest 247: Renamed board objects and config names after ksk-xnrj (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 247 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 247" or "#247" mean this bean).

Implementation: ksk-xnrj

- **Energised:** nothing moves beyond what the tests that follow it ask.
- [ ] **Closes:** ksk-xnrj (one namespace per board and per config): the
  board hashes of the SKR Mini E3 V3.0 (`0x583d05fa6f9f6104`), the EBB36
  (`0x6ab66634a7f1c94d`) and the Eddy USB changed with the renames
  (`spi-bus "SPI1-BUS"`, `input "ENDSTOP-PB6"`.., `i2c-bus "LDC-I2C"`),
  so every image built before it is refused at connect.
- **Do:** reflash the SKR with `cargo build-fw
  configs/printers/ender3-skr-mini-eddy.kdl --device main` (Katapult; the
  recovery as in Common setup), then `kiseki-printer --config
  configs/printers/ender3-skr-mini-eddy.kdl exec M114` (a one-shot bring-up; or
  the daemon session the next test needs). Repeat for the Eddy USB with
  the 245 command.
- **Expected:** the host connects and reports the new build hash
  (`cargo build-fw ... --print` shows the expected one); an old image is
  refused at connect with the build-hash message. The steppers now report
  as `stepper-x`, `stepper-y`, `stepper-z` in the summary and logs.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
