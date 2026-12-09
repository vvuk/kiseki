---
# ksk-h6by
title: 'hwtest 354: SKR and EBB36 TMC2209 UART bus through the one driver task (ksk-0dnm): setup, reads during motion, UART failure path unchanged'
status: todo
type: task
created_at: 2026-12-09T06:45:59Z
updated_at: 2026-12-09T06:45:59Z
parent: ksk-2l99
---

Closes: the claim of ksk-0dnm that the G0's UART driver bus behaves as before now that its jobs run in the one driver task (fw/kiseki-fw-stm32/src/drivers.rs, dispatch by board::DRIVER_ROUTE) instead of driver_bus::run: the transaction code (driver_bus::transact) is unchanged; the loop now waits for outbox room before taking a job, as the socket task did.

Equipment: deadender (Ender 3, SKR Mini E3 V3.0) and an EBB36 on USB or CAN; motor supply on.

Setup: cargo build-fw configs/machines/deadender.kdl --device main --flash; for the EBB36 cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --flash (or board mode btt-ebb36-v1.2 --board).

Do:

1. kiseki-device driver info 0..3 (SKR): TMC2209 at addresses 0, 2, 1, 3 as before; driver read <m> ioin on each: VERSION 0x21.
2. kiseki-printer --config configs/machines/deadender.kdl: bring-up (driver setup on every motor), home, a short print or a few moves; kiseki-device driver read 0 ioin 100 times while X moves (reads during motion).
3. EBB36: driver info 0, driver setup 0 --current 0.4, driver read 0 ioin.
4. With the motor supply off: driver read 0 ioin answers NoReply (not Busy, no hang); supply on again, setup succeeds.

Expected: as before the change; no Busy that never clears; the boot log (if read) shows 'driver task: routes [1, 1, 1, 1]' and the bus line.

Implementation: ksk-0dnm
