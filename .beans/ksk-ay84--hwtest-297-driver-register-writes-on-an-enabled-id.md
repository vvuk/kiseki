---
# ksk-ay84
title: 'hwtest 297: Driver register writes on an enabled idle motor (retune set) accepted, refused while moving (SKR board bus, Manta socket line)'
status: todo
type: task
created_at: 2026-12-07T06:14:04Z
updated_at: 2026-12-07T06:14:04Z
parent: ksk-2l99
---

Implementation: ksk-k5sd

**Image:** the normal image of each board: `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` (SKR Mini E3 V3.0, board-bus UART) and `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` (Manta M8P V2.0, socket lines).

- [ ] **Closes:** the device's driver gate on real firmware (G0 board bus and H723 socket line): a write to a retune register on an enabled motor at standstill is accepted, counted by the chip and leaves the motor enabled and configured; a write outside the retune set (VACTUAL) is refused on an enabled motor; every write is refused while the motor moves (simulator only, step 4).
- **Equipment:** each board with its motors connected, motor supply on, the daemon stopped (kiseki-device owns the link). Motors free to hold (nothing pushed against an end).
- **Do (per board, motor 0):**
    1. `kiseki-device driver setup 0 ...` as in the board's driver setup test, `kiseki-device motor enable 0`.
    2. `kiseki-device driver read 0 ifcnt` (n), `kiseki-device driver write 0 0x10 <the IHOLD_IRUN of the setup with IRUN one lower>`: accepted, IFCNT n + 1 printed; `driver status 0`: CS_ACTUAL follows (at standstill the hold scale, so lower IHOLD by one too to see it); the motor stays energised (shaft held by hand); `driver info 0` still configured.
    3. `kiseki-device driver write 0 0x22 0` (VACTUAL): refused, "motor 0 is enabled"-type `MotorActive` error; nothing turns.
    4. The refusal while moving: `kiseki-device move` blocks its process and owns the link, so no second process can write during it; this step is covered by the simulator (fw-core `tests_driver`, `kiseki-host` `tests/tmc.rs`) and is skipped on hardware unless a tool can write during a move.
    5. `motor disable 0`: `driver write 0 0x22 0` now accepted (released motor, every register), `driver info 0` unconfigured; `driver setup 0 ...` again.
- **Expected:** as listed; no release in steps 2-3 (ENABLE stays active), the step 2 write counted by IFCNT on both boards.
