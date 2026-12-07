---
# ksk-pmoc
title: 'hwtest 137: Sensorless homing: DIAG jumpers and the DIAG input at rest'
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-07T05:43:51Z
parent: ksk-2l99
blocked_by:
    - ksk-5bzs
---

Hardware test 137 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 137" or "#137" mean this bean).

Implementation: blt-mupm, ksk-mted

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the DIAG route of `endstop stall=` (blt-mupm, ksk-mted):
  the board files' `diag` pins and jumpers (Octopus J16/J17, SKR X-DIAG),
  the polarity (DIAG active high, idle low through the 10K pull-up).
- **Equipment:** the Trident (`configs/printers/trident-manta-ebb36.kdl`, jumpers
  MOTOR0-DIAG and MOTOR1-DIAG fitted, no switches on DIAG0/DIAG1), motor
  supply on; optionally a scope on DIAG0.
- **Do:** the daemon `kiseki-printer --config
  configs/printers/trident-manta-ebb36.kdl` running, then `kiseki-cli
  enable` and `kiseki-cli endstops` with the motors enabled and still;
  then pull one jumper and `kiseki-cli endstops` again; then stop the
  daemon (Ctrl-C) and `kiseki-device --serial <octopus> driver status
  0` (motor 0 = MOTOR0; driver status is a device command, not a daemon
  one).
- **Expected:** both DIAG inputs read not triggered at rest with the
  jumpers fitted (the module drives DIAG low; idle high would mean the
  jumper is missing and the board pull-up wins, or the module's DIAG is
  not push-pull: then homing refuses with "reads active at standstill");
  with a jumper pulled the input reads high (pull-up). Record what was
  seen.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.



## Result 2026-12-06 (bench agent, main 1cba015b, deployed images Manta a01fda16e08d4444 / EBB36 1c5d dff0651322b01d1d, no reflash): NOT RUN, blocked

`kiseki-cli enable` was refused twice, before any motor was energised: `device main: clock model too poor (1.04 ms / 1.11 ms after 3 re-syncs, limit 350µs)`. Bug ksk-23tv. No motion, no homing, no driver reading with the motors enabled. Raw data: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-138.md.
With the motors released (not the tested condition) both DIAG inputs read low -> open: X (main:M1-STOP), Y (main:M2-STOP). The user dropped the jumper-pull step for this session (reduced scope: no jumper pulling, no scope).

## Result 2026-12-06 (coordinator, main 81afe167): passed, reduced scope

With the motors enabled and still, X (M1 DIAG) and Y (M2 DIAG) read low -> open, twice. The jumper pull and the scope were left out by the user's choice. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).
