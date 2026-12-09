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

Blocked by: hwtest 333 (part number). The board file has no status LED (none in the user's stock setup, ksk-fxtx): the build needs a `status-pin` known to be free on the toolhead (PC13 is the check lines' choice, not a known-free pin), and `unused-motors "E"` until ksk-hyb4.

Do:
1. Build the image (logging is on by default on the F103xE's 504 KiB window), flash it with Katapult over CAN.
2. Read the boot log over RTT: clock 'HSE -> 72 MHz', 'device tick 8000000 Hz on TIM2 (timer clock 72000000 Hz)', FLASH_ACR latency 2 and prefetch on, no 'boot check failed' (in particular no RCC_RESET: Katapult hands over with its 72 MHz PLL running and chip/f1.rs stop_pll turns it off before the clock setup), interrupt priorities as the scheme (SysTick 0x00, every line 0x20).
2b. Same clock either way: boot once through Katapult and once directly (SWD reset with the probe, no Katapult wait): the same FLASH_ACR line and the same tick rate against the host in step 3 (a PLL left running would otherwise keep Katapult's settings).
3. kiseki-device identify and clock sync over CAN for 20 minutes: the tick rate against the host stays within the crystal's tolerance (tens of ppm), and the device tick never runs backwards (TIM2 wraps every 8.2 ms, so 20 minutes is about 146 000 wraps through the cascade's read guard).
4. Crystal check, only if the user agrees (otherwise skip; or build with --features boot-crystal-test, which runs the same fallback tree with the crystal present): the device comes up locked out (BootCheck, HSE_START) on the fallback 64 MHz tree and still answers on CAN; no other fault besides BootCheck (no motion-tick late or overrun diagnostics: the SysTick reload and the grid check take the 64 MHz clock, chip::sysclk_hz), and the motion tick count from system info grows at 10 kHz.
5. Stack below the Katapult slot (ksk-151w): from the image's ELF, the initial SP in the vector table is 0x2000_4FF8 and `_stack_end` 0x2000_0000; while running, the SP read by the probe (probe-rs attach, no reset) is between 0x2000_0000 and 0x2000_4FF8, and kiseki/bootloader/enter still lands in Katapult (the request slot at 0x2000_4FF8 is still read: the stack grows down from the slot's address, so no push writes the slot).
6. Stack overflow, with a heater disconnected or on a resistor load; the outputs are timed on a scope or logic analyser on the heater and fan pins, not through the probe. The image sets DBGMCU_CR.DBG_IWDG_STOP (`chip::start_watchdog`), so the IWDG is frozen while the core is in debug halt, and a probe with HardFault vector catch (DEMCR.VC_HARDERR) turns the fault into a halt instead of a lockup: the probe must not be in the way. Halt the running image, set SP to 0x2000_0010, clear vector catch (DEMCR = 0) and resume, then detach the probe right away (probe-rs: resume and detach; no reset). Expected: the core faults at the bottom of the SRAM, the HardFault's own stacking faults too and the core locks up (not a halt), and the IWDG resets the chip within 0.33 to 0.67 s (LSI 30..60 kHz, RELOAD 2499 at /8); record on the analyser how long the outputs keep their levels until the reset. Afterwards, re-attach without a reset: DHCSR.S_LOCKUP shows the lockup (if the chip has already reset, that is the IWDG's reset); the reset cause reads IWDG. If the outputs never change and the chip never resets, the core was halted, not locked up (vector catch or probe still attached): repeat with the probe detached.

Expected: as described.

Implementation: ksk-ve3r; steps 5 and 6: ksk-151w
