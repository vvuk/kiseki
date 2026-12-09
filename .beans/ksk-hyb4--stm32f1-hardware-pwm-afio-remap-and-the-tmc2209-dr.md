---
# ksk-hyb4
title: 'STM32F1: hardware PWM (AFIO remap) and the TMC2209 driver UART'
status: todo
type: feature
priority: normal
created_at: 2026-12-08T21:16:16Z
updated_at: 2026-12-09T05:36:12Z
blocked_by:
    - ksk-fxtx
---

The F1 family of ksk-ve3r builds software PWM only (build.rs forces it: the F1 routes timer outputs through AFIO remaps, not per-pin AF numbers, and chip::pin_alternate ignores the number) and refuses a driver bus (build.rs: G0 only). The Sovol Zero toolhead's extruder needs its TMC driver's UART (USART, half duplex or a resistor wiring, per the board), and its fans may want hardware PWM.

Do: USART interrupt names for the F103 (kiseki_fw_support::tables, like stm32g0_usart_irq), the half-duplex configuration on the F1's USART (RM0008 Rev 21), the AFIO remap of a PWM timer channel when the pin needs one, and the size (the assumed F103xE has 512 KiB; hwtest 333, ksk-1r0z).

Blocked by: the board file's pins (Sovol Zero toolhead board file bean).


## Follow-ups from ksk-fxtx
The Sovol Zero toolhead's extruder (stepper E: step PA8, dir PA9, enable PA11) has a soldered TMC2209 on its own line PA12 (address 3, 0.150 ohm), a socket line in the board file. Until the F1 runs it, the build refuses the motor (kiseki_fw_support::tables::socket_lines, from build.rs and cargo build-fw) and the check lines build the toolhead with `KISEKI_UNUSED_MOTORS=E` / `unused-motors "E"`. When this lands: drop that from the check lines (AGENTS.md, fw/README.md, docs/dev/12-status.md, the fwbuild tests), add the motion functions to check-tick-code.sh's F1 list, and update hwtests 334, 336, 338 and 345.
