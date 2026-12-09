---
# ksk-87ae
title: 'hwtest 347: H750 CAN bridge: Sovol Zero toolhead session, flow control, bus faults, timestamps, tick'
status: todo
type: task
created_at: 2026-12-09T05:19:16Z
updated_at: 2026-12-09T05:19:16Z
parent: ksk-r7oy
blocked_by:
    - ksk-be59
    - ksk-z2yb
---

The H750 bridge (ksk-px0s) carrying the Sovol Zero's toolhead (STM32F103, bxCAN) to the host, with the main board's own motion running; the H723's hwtests 317, 318 and 319 are the model. Blocked by hwtest 346 (the bridge up) and hwtest 335 (the toolhead's CAN on its own, with a candleLight or through this bridge once 346 passed).

Equipment: the Zero (main board with the bridge image, toolhead on the board's CAN connector, termination checked), its host, candump/cangen, a logic analyser on the bus.

1. Session: bring-up, discovery and a short print in air with the toolhead through the bridge (a Zero printer config with `bridge "can" interface="can0"` on the main device: none exists yet, it must still be written; the toolhead board file now has its pins (ksk-fxtx), the extruder left unused until ksk-hyb4), or use board mode with `--config-node` for the main board and a hand-written toolhead device); echo and RX timestamps present; frame and overflow counters in the 10 s log line; tx events lost 0.
2. Timestamps (TIM3 is the FDCAN timestamp source and embassy's time driver on the H750 too: RM0433 Rev 9 p. 2527, TSCC.TSS = 10): `candump -t a -H can0` over at least 1 s of the toolhead's keepalives (more than 15 wraps of the 65.536 ms counter): monotonic, deltas equal the keepalive period within a few us, no jump at the wraps.
3. Flow control and faults: toolhead unpowered (no ACK): Tx FIFO full, ENOBUFS on the host; interface down empties it (MODE reset by INIT then CCE, RM0433 Rev 9 p. 2462): on the next up nothing of the old session on the bus and no stale echo ('Unexpected unused echo id' absent from the kernel log). Bus shorted: bus off, recovery, frames pending at bus off sent and echoed after it (no leaked slot: ENOBUFS clears); error frames in `ip -details`. Under a back-to-back burst (`cangen -g 0`) the log never shows `no free Tx FIFO element: frame echoed unsent` and the counters keep `unsent 0`.
4. MODE reset with an IN transfer armed on OTG_FS: `CAN bridge: MODE reset aborted the transfer armed on IN endpoint 1` (the per-endpoint abort `chip::usb_in_abort` on the H750's OTG_FS registers, RM0433 Rev 9 57.14.55/57.14.56, pp. 2684, 2686; GRSTCTL 57.14.5, p. 2627), and the next session delivers frames normally (the endpoint is not left stuck).
5. Tick: the supervisor's tick-lateness line on the main board under a saturated bus, with and without the bridge active (the interrupt's bound is reasoned, UNMEASURED: about 1.5 us per element, about 70 us for a full 48-element entry at the same 100 MHz APB1 as the H723).
6. Main board reset and faults with the toolhead live: reset the main board (power or watchdog) while the toolhead link is up: can0 vanishes, the host faults the toolhead's link, and after re-enumeration the interface comes back and the link with it (the H723's hwtest 319 steps). Safety part: command the toolhead's heater on before the reset; when can0 vanishes the toolhead's own host-loss timer must switch the heater off within its timeout (observed on the toolhead: log or heater output). This is the F103 toolhead's host-loss path through this bridge; it is not covered elsewhere for this pair.

Implementation: ksk-px0s (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "As built: the H750 bridge (ksk-px0s)".
