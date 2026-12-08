---
# ksk-0x03
title: 'hwtest 322: CAN bridge: FDCAN1 on PD0/PD1 through the Manta''s transceiver'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:43:07Z
updated_at: 2026-12-08T22:11:29Z
parent: ksk-r7oy
---

First hardware test of the bridge firmware (ksk-dkgu). Manta M8P V2.0 with the bridge image, EBB36 on J11, termination checked (exactly two terminators), logic analyser on the CAN bus or on PD0/PD1. Set can0 to 1 Mbit/s with ip link: the bit time on the analyser is 1 us with the sample point the kernel chose (75 %), the EBB36 acknowledges the bridge's frames; again at 500 kbit/s (EBB36 rebuilt for it), then back. Confirms: FDCAN kernel clock = HSE 25 MHz, PD0/PD1 at AF9 (DS13313 Rev 5 Table 8), the transceiver active (STBY to GND), the clock calibration unit bypassed (CCU CCFG.BCC reads 1 after the firmware's write; RM0468 Rev 3 gives two reset states for it, pp. 2533 and 2628). Design: docs/can-bridge-proposal.md "Testing".


Implementation: ksk-dkgu.


As built (ksk-dkgu, 2026-12-08): the boot log prints `CAN bridge on FDCAN1 (can, RX PD0 TX PD1, AF 9/9): FDCAN clock 25000000 Hz, controller off the bus until MODE start` (the AF numbers come from embassy's typed pin traits; expect 9/9) and warns `CCU_CCFG.BCC reads 0 after the bypass write` if the bypass did not take. Read FDCAN_CCU_CCFG at 0x4000A804 with the probe (`probe-rs read b32 0x4000A804 1`): 0x00000044 or 0x00000040 (BCC bit 6 set, CDIV bits 19:16 zero). After `ip link set can0 up` the log says `CAN bridge: started (prescaler, tseg1, tseg2, sjw ...)`: check those against `ip -details link show can0`. Also confirms the Tx FIFO put index reads 2..13 once INIT clears (RM0468 Rev 3 p. 2596 note): any `no free Tx FIFO element: frame echoed unsent` warning means it does not.
