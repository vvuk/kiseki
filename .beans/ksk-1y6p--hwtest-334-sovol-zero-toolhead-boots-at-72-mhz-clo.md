---
# ksk-1y6p
title: 'hwtest 334: Sovol Zero toolhead boots at 72 MHz: clocks, crystal check, device tick, priorities'
status: todo
type: task
priority: normal
created_at: 2026-12-08T21:15:15Z
updated_at: 2026-12-08T21:16:35Z
parent: ksk-klkn
blocked_by:
    - ksk-1r0z
    - ksk-fxtx
---

Closes: the STM32F103 bring-up of ksk-ve3r (chip/f1.rs): 72 MHz from the 8 MHz crystal, the cascaded TIM2/TIM3 device tick, the boot checks and the interrupt priorities, none of which has run.

Equipment: the toolhead on CAN with a debug probe on SWD (for RTT), a host with can0 at 1 Mbit/s.

Blocked by: hwtest 333 (part number) and the toolhead's board file with its LED pin.

Do:
1. Build a logging image (cargo build-fw ... --config-node 'firmware { log #true; }'), flash it with Katapult over CAN.
2. Read the boot log over RTT: clock 'HSE -> 72 MHz', 'device tick 8000000 Hz on TIM2 (timer clock 72000000 Hz)', FLASH_ACR latency 2 and prefetch on, no 'boot check failed', interrupt priorities as the scheme (SysTick 0x00, every line 0x20).
3. kiseki-device identify and clock sync over CAN for 20 minutes: the tick rate against the host stays within the crystal's tolerance (tens of ppm), and the device tick never runs backwards (TIM2 wraps every 8.2 ms, so 20 minutes is about 146 000 wraps through the cascade's read guard).
4. Crystal check, only if the user agrees (otherwise skip): with the crystal disabled the device comes up locked out (BootCheck, HSE_START) on the fallback 64 MHz tree and still answers on CAN.

Expected: as described.

Implementation: ksk-ve3r
