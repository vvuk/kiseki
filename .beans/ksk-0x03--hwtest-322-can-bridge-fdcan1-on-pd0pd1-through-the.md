---
# ksk-0x03
title: 'hwtest 322: CAN bridge: FDCAN1 on PD0/PD1 through the Manta''s transceiver'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:43:07Z
updated_at: 2026-12-08T19:59:53Z
parent: ksk-r7oy
---

First hardware test of the bridge firmware (ksk-dkgu). Manta M8P V2.0 with the bridge image, EBB36 on J11, termination checked (exactly two terminators), logic analyser on the CAN bus or on PD0/PD1. Set can0 to 1 Mbit/s with ip link: the bit time on the analyser is 1 us with the sample point the kernel chose (75 %), the EBB36 acknowledges the bridge's frames; again at 500 kbit/s (EBB36 rebuilt for it), then back. Confirms: FDCAN kernel clock = HSE 25 MHz, PD0/PD1 at AF9 (DS13313 Rev 5 Table 8), the transceiver active (STBY to GND), the clock calibration unit bypassed (CCU CCFG.BCC reads 1 after the firmware's write; RM0468 Rev 3 gives two reset states for it, pp. 2533 and 2628). Design: docs/can-bridge-proposal.md "Testing".


Implementation: ksk-dkgu.
